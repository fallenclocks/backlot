use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use backlot_bridge::{
    bones::{
        solve_fk_world_bones_layered, PH_L_HAND, PH_R_HAND, SKEL_HEAD, SKEL_L_CALF,
        SKEL_L_FINGER13, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND, SKEL_L_THIGH, SKEL_L_UPPER_ARM,
        SKEL_NECK_1, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_FINGER13, SKEL_R_FOOT, SKEL_R_FOREARM,
        SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2,
        SKEL_SPINE3,
    },
    perception::{ObstacleKind, WorldObstacle},
    hash_canonical_str, is_closed_loop_procedural_clip_hash, is_pre_expr_ik_clip_hash, joaat,
    limb_chain_bone_ids, resolve_bone_id, ActorSnapshot, ActorStateFlags, AnatomyIdentityKey,
    AttachedPropSnapshot, BonePoseOverride, EntityHandle, GarmentActionKind, GraspArchetype,
    InternedId, LimbSlot, SceneCommand, SceneInstanceId, SkeletonMetrics, TransformPod,
    WearableFlags, WorldProbeHit, WorldSnapshot, PRE_EXPR_IK_CLIP_HASH, PRE_EXPR_IK_MASK_HASH,
};
use glam::{EulerRot, Quat, Vec2, Vec3};

use crate::{
    affordance::resolve_perceived_affordance_staging,
    auto_transition::{
        partition_transition_contacts, ActiveAutoTransition, TransitionPinEndpoint,
    },
    bclip::{
        compute_clip_blend_weight, filter_pose_overrides_by_mask, resolve_bone_mask,
        scale_pelvis_translation_for_metrics, smootherstep01, BclipFlags, BclipLibrary,
    },
    body_mesh::{
        solve_body_morph_weights, BodyMorphViscoelasticFilter, BodyMorphWeights, MorphOrificeRegion,
    },
    body_profile::{
        BodyProfileRegistry, DirectionalBodyMetricsMm, GarmentRefitMode, ResolvedBodyProfile,
        SoftTissueRegionPreset, AUX_ROLE_BELLY, AUX_ROLE_CHEST_L, AUX_ROLE_CHEST_R,
        AUX_ROLE_GENITAL_CHAIN, AUX_ROLE_GLUTE_L, AUX_ROLE_GLUTE_R,
    },
    body_proxy::{
        apply_contact_rules_to_expected, build_actor_torso_ellipsoids,
        build_actor_torso_ellipsoids_with_directional, check_actor_pair_penetrations,
        compute_bidirectional_yield_pushout, effective_contact_rule_for_pair, limb_part_names,
        push_limb_pole_out_of_torso, refine_contact_with_local_sdf, resolve_body_volume_for_actor,
        resolve_node_contact_rules, target_bone_to_proxy_parts, ActorBodyVolume, OrientedEllipsoid,
        VolumePairContact,
    },
    body_swap::{ActorBodySwapRecord, BodySwapPlanner, BodySwapSlot},
    contact_driver::{warp_phase, ContactDriverRuntime, PhaseWarpProfile},
    contact_synth::{synthesize_body_contact_into, ContactSynthInput, ContactSynthOutput},
    corridor::{
        resolve_semantic_landmark_pre_ik_with_profile, select_best_corridor,
        solve_corridor_contact_tapered, ChainProbeGeometry,
        CorridorCandidate, CorridorConeHysteresisConfig, CorridorContactTelemetry,
        CorridorExtendedOptions, CorridorFunnelConfig, CorridorGeometry, CorridorHysteresisState,
        CorridorSelectionConfig, CorridorSolveInput, HandGripConformingConfig, TaperedProbeSpec,
    },
    deform_field::{
        deform_region_mask_for_corridor_region, deform_region_mask_for_part,
        emit_corridor_deform_fields, ActorDeformBuffer, DeformTierCoverage,
        DEFORM_FLAG_MICRO_SURFACE_ONLY, DEFORM_REGION_BELLY, DEFORM_REGION_HEAD_FACE,
        DEFORM_REGION_PELVIS_LOWER, DEFORM_REGION_TORSO_CHEST,
    },
    direct_clip::{
        fire_crossed_bclip_markers, integrate_root_motion_delta, FiredBclipMarker,
    },
    direct_touch::{
        compute_bidirectional_momentum_impulse, solve_xpbd_tethers, DirectTouchAdmittanceSolver,
        MomentumTransferInput, TetherEndpoint, TetherSolveTelemetry, XpbdTetherConstraint,
    },
    facial::is_facial_bone_name,
    first_person::{
        FirstPersonCameraOutput, FirstPersonStabilizer, FirstPersonStabilizerConfig,
    },
    garment::{
        standard_garment_socket, GarmentRegistry, GarmentSlot, GarmentState, GarmentVariantSpec,
    },
    grasp::{
        build_prop_geometry_for_socket, clamp_authored_fingers_to_prop_sdf, finger_bone_hand_side,
        has_authored_finger_tracks, plan_grasp_for_insertion, synthesize_grasp_with_station,
        synthesize_relaxed_hand_overrides, GraspRequest, InsertionGripPlan,
    },
    grip_clearance::{
        corridor_parent_scale, corridor_probe_length_m, insertion_demand_for_contact, measured_entry_surface_relief_m, probe_grip_fingerprint,
        CorridorDepthContext, ProbeGripClearance, ProbeGripKey,
    },
    grounding::{
        compute_obstacle_avoidance_pole_bias, compute_posture_surface_support,
        horizontal_clearance_filtered_m, paired_placement_max_penetration_m,
        root_snap_needs_cloth_reset, should_disable_native_leg_ik,
        solve_kneeling_terrain_adaptation, solve_obstacle_free_paired_staging_on_ground,
        solve_paired_slope_placement, ActorGroundingState, FootLockCache,
        PAIRED_SLOPE_CONTOUR_THRESHOLD_DEG,
    },
    ik::{
        compute_pair_torso_separation_delta_m, compute_pole_pushout_offset_for_pair_m,
        compute_region_surface_clearance_with_context_m, solve_prioritized_whole_body_ik_with_balance,
        split_delta_by_yield, BalanceCollisionContext, EffectorAlignMode, PostureKind,
        PrioritizedWholeBodyIkConfig,
    },
    inertialize::ActorInertializer,
    interaction_mesh::refine_limb_pin_with_interaction_mesh,
    island_solver::{
        eval_open_loop_bone_world_cached, solve_scene_island_with_leg_frame, IslandActorInput,
        IslandLimbGoal, IslandTemporalCache,
    },
    lease::EntityLeaseRegistry,
    local_sdf::LocalSdfLibrary,
    material_feedback::{
        ActorMaterialFeedbackSample, ActorMaterialFeedbackState, MaterialFeedbackSpec,
    },
    manifest::{
        ActionWindowKind, BoneMaskMode, ClipSpec, ConditionKind, ConditionSpec, ContactAnchorKind,
        ContactAnchorSpec, ContactRuleMode, ContactRuleSpec, EdgeSpec, EdgeTrigger, IkLimb,
        IkPinSpec, IkTargetKind, KeyframeKind, KeyframeSpec, NodeSpec, PartialOverrideSpec,
        PostureState, RoleSpec, SceneSpec, SocketKind, SocketSpec, WantedEscalation,
        DEFAULT_INTENSITY_RATE_RANGE,
    },
    micro_life::{
        AffectState, AntiLoopLifeModulator, FullChainBreathingState, GazeArbiter,
        PartnerAffectSignals, SocialGazeLandmarks,
    },
    nudge::{AlignmentNudgeStore, NudgeKey},
    pose_eval::{ActorRigPose, PoseEvalScratch},
    pose_match::{BclipPoseFeatures, EntryMatchMode, PoseFeatureCache, PoseMatchWeights},
    snapshot::{ManifestManager, ManifestSnapshot},
    soft_tissue::{
        solve_anatomical_soft_tissue, AnatomicalSoftTissueInput, AnatomicalSoftTissueState,
    },
    spatial_graph::{
        solve_multi_actor_spatial_graph, OrificeCorridorKind, SpatialActorInput,
        SpatialCorridorEdge, SpatialEdgePrediction, SpatialGraphConfig, SpatialGraphSceneState,
    },
    spring_bones::{ActorSpringBoneRuntime, BreathingPhaseState, SpringBoneSpec},
    staging::{
        plan_open_world_staging_at, OpenWorldStagingConfig, OpenWorldStagingDecision,
        OPEN_ISLAND_MIN_CLEARANCE_M, STRAIGHT_LINE_MAX_DIST_M,
    },
    subtle_contact::{HandSide, LuGreFrictionState, SurfaceWrapTarget},
    ActorContextView, CoreMeter, RelMetric,
};

const ADDITIVE_LAYER_KEY_SALT: u64 = 0x9E37_79B9_7F4A_7C15;

/// Continuous playback rate scale for normalized scene intensity (`0.0..=1.0`) bounded by
/// `range = [lo, hi]` (sanitized into `[0.1, 4.0]`).
///
/// - When `lo == hi` (e.g., `[1.0, 1.0]` for BPM-locked dances/emotes/cutscenes), returns `lo`
///   regardless of intensity.
/// - When `lo <= 1.0 <= hi`, maps piecewise-linearly through `(0.0 -> lo, 0.5 -> 1.0, 1.0 -> hi)`
///   so neutral `intensity = 0.5` always plays at exact `1.00×` authored speed.
/// - Otherwise, interpolates linearly from `lo` to `hi`.
pub fn intensity_rate_scale_for_range(intensity: f32, range: [f32; 2]) -> f32 {
    if !range[0].is_finite() || !range[1].is_finite() {
        return 1.0;
    }
    let lo = range[0].clamp(0.1, 4.0);
    let hi = range[1].clamp(lo, 4.0);
    if (hi - lo).abs() <= 1e-6 {
        return lo;
    }
    let c = if intensity.is_finite() {
        intensity.clamp(0.0, 1.0)
    } else {
        0.5
    };
    if lo <= 1.0 && hi >= 1.0 {
        if c <= 0.5 {
            lo + (1.0 - lo) * (c * 2.0)
        } else {
            1.0 + (hi - 1.0) * ((c - 0.5) * 2.0)
        }
    } else {
        lo + (hi - lo) * c
    }
}

/// Continuous piecewise-linear playback rate scale for normalized scene intensity (`0.0..=1.0`)
/// using [`DEFAULT_INTENSITY_RATE_RANGE`] (`0.0 -> 0.70×`, `0.5 -> 1.00×`, `1.0 -> 1.50×`).
pub fn intensity_rate_scale(intensity: f32) -> f32 {
    intensity_rate_scale_for_range(intensity, DEFAULT_INTENSITY_RATE_RANGE)
}

#[inline]
const fn bclip_layer_key(bone_mask: InternedId, additive: bool) -> InternedId {
    if additive {
        bone_mask ^ ADDITIVE_LAYER_KEY_SALT
    } else {
        bone_mask
    }
}

fn collect_actor_tracked_velocities(
    inertializers: &BTreeMap<(EntityHandle, InternedId), ActorInertializer>,
    actor: EntityHandle,
) -> Vec<(u16, [f32; 3], [f32; 3])> {
    let mut merged: BTreeMap<u16, ([f32; 3], [f32; 3])> = BTreeMap::new();
    for (&(a, _), init) in inertializers {
        if a != actor {
            continue;
        }
        for (bone_id, lin, ang) in init.tracked_bone_velocities() {
            let entry = merged.entry(bone_id).or_insert(([0.0; 3], [0.0; 3]));
            for i in 0..3 {
                entry.0[i] += lin[i];
                entry.1[i] += ang[i];
            }
        }
    }
    merged
        .into_iter()
        .map(|(bid, (lin, ang))| (bid, lin, ang))
        .collect()
}

fn merge_additive_overrides_dedup(overrides: Vec<BonePoseOverride>) -> Vec<BonePoseOverride> {
    let mut order: Vec<u16> = Vec::with_capacity(overrides.len());
    let mut by_bone: BTreeMap<u16, BonePoseOverride> = BTreeMap::new();
    for ov in overrides {
        if let Some(existing) = by_bone.get_mut(&ov.bone_id) {
            if let Some(t_add) = ov.local_translation {
                let base = existing
                    .local_translation
                    .map(Vec3::from_array)
                    .unwrap_or(Vec3::ZERO);
                let add = Vec3::from_array(t_add);
                if add.is_finite() {
                    existing.local_translation = Some((base + add).to_array());
                }
            }
            if let Some(r_add) = ov.local_rotation {
                let q_add = Quat::from_xyzw(r_add[0], r_add[1], r_add[2], r_add[3]);
                if q_add.is_finite() && q_add.length_squared() > 1e-8 {
                    let q_base = existing
                        .local_rotation
                        .map(|q| Quat::from_xyzw(q[0], q[1], q[2], q[3]))
                        .filter(|q| q.is_finite() && q.length_squared() > 1e-8)
                        .unwrap_or(Quat::IDENTITY);
                    existing.local_rotation = Some((q_base * q_add.normalize()).normalize().to_array());
                }
            }
            existing.weight = existing.weight.max(ov.weight);
        } else {
            order.push(ov.bone_id);
            by_bone.insert(ov.bone_id, ov);
        }
    }
    order
        .into_iter()
        .filter_map(|bid| by_bone.remove(&bid))
        .collect()
}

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

/// Compute contact-space pair separation (meters) from the entry node's `contact_anchor`
/// when `spec.approach.pair_separation_m` is omitted.
pub fn compute_contact_space_pair_separation_m(
    spec: &SceneSpec,
    snapshot: &ManifestSnapshot,
    pack_id: &str,
    init_skel: SkeletonMetrics,
    targ_skel: SkeletonMetrics,
) -> Option<f32> {
    let entry_node = spec.nodes.iter().find(|n| n.id == spec.entry_node)?;
    let anchor = entry_node.all_contact_anchors().next()?;
    let src_name = anchor.source_bone.as_deref().unwrap_or("SKEL_Pelvis");
    let dst_name = anchor
        .resolved_target_candidates()
        .first()
        .copied()
        .or(anchor.target_bone.as_deref())
        .unwrap_or("SKEL_Pelvis");
    let probe_socket = snapshot.resolve_socket(pack_id, src_name);
    let corridor_socket = snapshot.resolve_socket(pack_id, dst_name);
    let src_id = probe_socket.map_or_else(
        || resolve_bone_id(src_name),
        |s| resolve_bone_id(&s.parent_bone),
    );
    let is_hand_or_foot = matches!(
        src_id,
        SKEL_L_HAND | SKEL_R_HAND | SKEL_L_FOOT | SKEL_R_FOOT
    ) && probe_socket.is_none_or(|s| s.kind != SocketKind::Chain);

    if is_hand_or_foot {
        let arm_reach_m = ((init_skel
            .arm_span_mm
            .saturating_sub(init_skel.shoulder_width_mm) as f32)
            * 0.5
            / 1000.0)
            .clamp(0.35, 1.0);
        let init_chest_ant = init_skel.region_anterior_mm(Some("SKEL_Spine3")) as f32 / 1000.0;
        let targ_chest_ant = targ_skel.region_anterior_mm(Some("SKEL_Spine3")) as f32 / 1000.0;
        let min_clear = (init_chest_ant + targ_chest_ant + 0.020).max(0.24);
        let prop_reach = probe_socket.map_or(0.0, |s| {
            if let Some(dims) = s.prop_dimensions_m {
                let len = dims[0].max(dims[1]).max(dims[2]);
                let grip = s.grip_station_fraction.unwrap_or(0.42).clamp(0.0, 1.0);
                len * (1.0 - grip)
            } else {
                let off = Vec3::from_array(s.offset_local);
                if off.is_finite() {
                    off.length().min(0.45)
                } else {
                    0.0
                }
            }
        });
        let corridor_fwd = corridor_socket.map_or(0.0, |s| (-s.offset_local[1]).max(0.0));
        let max_depth = anchor
            .max_depth_m
            .or_else(|| corridor_socket.and_then(|s| s.max_depth_m))
            .unwrap_or(0.06)
            .clamp(0.0, 0.30);
        let target_reach = (0.68 * arm_reach_m).clamp(0.55 * arm_reach_m, 0.82 * arm_reach_m);
        let sep = (target_reach + prop_reach + corridor_fwd - 0.5 * max_depth).max(min_clear);
        return Some(sep.clamp(0.16, 1.50));
    }

    let is_pelvis_or_head_or_chain = matches!(
        anchor.kind,
        ContactAnchorKind::PelvisToPelvis
            | ContactAnchorKind::PelvisToThigh
            | ContactAnchorKind::ChestToChest
    ) || matches!(src_id, SKEL_PELVIS | SKEL_HEAD | SKEL_NECK_1)
        || probe_socket.is_some_and(|s| s.kind == SocketKind::Chain);
    if !is_pelvis_or_head_or_chain {
        return None;
    }

    let max_depth_m = anchor
        .max_depth_m
        .or_else(|| corridor_socket.and_then(|s| s.max_depth_m))
        .unwrap_or(0.15)
        .clamp(0.0, 0.40);
    let probe_fwd_m = probe_socket.map_or(0.0, |s| {
        let base_fwd = (-s.offset_local[1]).max(0.0);
        let chain_len: f32 = s.segment_lengths_m.iter().copied().filter(|v| v.is_finite() && *v > 0.0).sum();
        base_fwd + chain_len
    });
    let mut corridor_fwd_m = corridor_socket.map_or(0.0, |s| (-s.offset_local[1]).max(0.0));
    if corridor_fwd_m < 1e-3 {
        if let Some(lm) = corridor_socket.and_then(|s| s.anchor_landmark.as_deref()) {
            corridor_fwd_m = match lm.trim() {
                "pelvis.corridor_entry" => {
                    (targ_skel.region_anterior_mm(Some("SKEL_Pelvis")) as f32 / 1000.0) * 0.72
                }
                "face.mouth_center" => 0.09,
                _ => 0.0,
            };
        }
    }
    let init_ant = init_skel.region_anterior_mm(Some("SKEL_Pelvis")) as f32 / 1000.0;
    let targ_ant = targ_skel.region_anterior_mm(Some("SKEL_Pelvis")) as f32 / 1000.0;
    let min_clear = (init_ant + targ_ant).max(0.16);
    let sep = (probe_fwd_m + corridor_fwd_m - 0.5 * max_depth_m).max(min_clear);
    Some(sep.clamp(0.16, 1.50))
}

/// Stop radius (m) handed to `NavigateToAnchor` for Stage-1 approach walks.
const APPROACH_STOP_RADIUS_M: f32 = 0.05;
/// A Stage-1 walk has arrived once the pair distance is within this of the stage separation (m),
/// so the walk ends where the scene is staged instead of at the capture radius.
const APPROACH_ARRIVE_TOLERANCE_M: f32 = 0.08;
/// A pair already inside the capture radius skips the walk only when it also stands within this
/// of the stage separation (m); a larger gap is closed by a short walk, never by the align blend.
const APPROACH_NO_WALK_RESIDUAL_M: f32 = 0.15;
/// Seconds a mover that has walked must stand still short of the target before the stall hands
/// off to Stage 2 (peds cannot always close to the stage separation: capsules, steering buffers).
const APPROACH_STALL_HANDOFF_SEC: f32 = 0.35;
/// Seconds a mover inside the capture radius may fail to start walking at all before Stage 2
/// takes over (covers a ped that refuses a short step toward or away from its partner).
const APPROACH_NO_START_HANDOFF_SEC: f32 = 0.75;
/// Approach timeout model: `max(spec.timeout_sec, BASE + PATH_FACTOR * path_m / speed_mps)`.
const APPROACH_TIMEOUT_BASE_SEC: f32 = 2.0;
const APPROACH_TIMEOUT_PATH_FACTOR: f32 = 1.5;
/// While the walk is still closing in the timeout is extended up to this multiple of the model.
const APPROACH_TIMEOUT_CAP_FACTOR: f32 = 3.0;
/// Remaining-distance gain (m) that counts as progress, and how long (s) each gain keeps the
/// approach alive past the modelled timeout.
const APPROACH_PROGRESS_EPS_M: f32 = 0.05;
const APPROACH_PROGRESS_GRACE_SEC: f32 = 1.5;
/// An open island further than this (m) from where the pair would otherwise be staged is walked
/// to; every stored island centre is therefore also a relocate target.
const OPEN_ISLAND_RELOCATE_MIN_SHIFT_M: f32 = 0.30;
/// Island shift (m), measured from the bound actors' current midpoint, beyond which 729b764
/// relocated a scene. The player is never tasked to relocate below it, and a relocate below it
/// that no ped starts walking is staged where the pair stands instead of timing out.
const PLAYER_RELOCATE_MIN_SHIFT_M: f32 = 1.20;
/// Pair-midpoint distance (m) from the island centre at which a relocate that is still walking
/// counts as arrived. A relocate that stalls short hands off through the stall path instead, and
/// the island centre is never a place the align step moves anyone to.
const OPEN_ISLAND_WALK_ARRIVE_M: f32 = 0.15;
/// Times a relocate partner that stopped short of its slot is re-tasked to walk there.
const MAX_RELOCATE_PARTNER_REISSUES: u8 = 2;
/// A walk aimed at the partner's contour line has arrived only within this of its destination
/// (m); the pair distance alone is reached before the mover gets onto the contour.
const CONTOUR_WALK_ARRIVE_M: f32 = 0.15;
/// Peak / mean speed ratio of the `smootherstep` align blend (`15/8`).
const SMOOTHERSTEP_PEAK_SPEED_RATIO: f32 = 1.875;

/// Horizontal distance (m) between `a` and `b`.
fn xy_distance_m(a: Vec3, b: Vec3) -> f32 {
    (b.x - a.x).hypot(b.y - a.y)
}
/// Actor cylinder radius (m) the paired staging solver keeps clear of perceived obstacles.
const STAGED_PAIR_ACTOR_RADIUS_M: f32 = 0.30;
/// Stage-2 entry re-plans allowed per scene when the staged placement is obstructed.
const MAX_STAGE_REPLANS: u8 = 2;

#[allow(clippy::too_many_arguments)]
fn resolve_desired_pair_separation_m(
    spec: &SceneSpec,
    snapshot: &ManifestSnapshot,
    pack_id: &str,
    init_skel: SkeletonMetrics,
    targ_skel: SkeletonMetrics,
    capture_radius_m: f32,
    stop_radius_m: f32,
    cap_to_capture_radius: bool,
) -> f32 {
    let torso_pad = compute_pair_torso_separation_delta_m(init_skel, targ_skel);
    let max_sep = if cap_to_capture_radius {
        (capture_radius_m - stop_radius_m).max(0.15)
    } else {
        2.50
    };
    if let Some(base_sep) = spec
        .approach
        .pair_separation_m
        .filter(|v| v.is_finite() && *v > 0.05)
    {
        return (base_sep + torso_pad).clamp(0.15, max_sep);
    }
    if let Some(contact_sep) =
        compute_contact_space_pair_separation_m(spec, snapshot, pack_id, init_skel, targ_skel)
    {
        return contact_sep.clamp(0.15, max_sep);
    }
    if !cap_to_capture_radius {
        return (capture_radius_m - 0.07 + torso_pad).clamp(0.15, capture_radius_m.max(0.35));
    }
    if spec.approach.capture_radius_m.is_some() {
        (capture_radius_m - stop_radius_m - 0.02 + torso_pad).clamp(0.15, max_sep)
    } else {
        (capture_radius_m - stop_radius_m - 0.02).clamp(0.15, capture_radius_m * 0.90)
    }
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
            let p_in = node.primary_posture();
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
    let overrides = snapshot.overrides.get(&scene_hash)?;
    let shared = snapshot.scenes.get(&scene_hash).is_some_and(|s| s.shared_origin());
    overrides.iter().find(|ov| {
        ov.target_node == node_id
            && (!shared || ov.clip_replacements.is_empty())
            && eval_conditions(&ov.conditions, roles, ctx)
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
        initial_dist_m: f32,
        last_nav_dest: [f32; 3],
        repath_timer_sec: f32,
        settled_sec: f32,
        has_moved: bool,
        /// Second actor tasked with `NavigateToAnchor` by an open-island relocate
        /// (`EntityHandle::INVALID` while only `mover` walks).
        tasked_partner: EntityHandle,
        /// Pair separation (m) the walk aims for: where Stage 2 will stage the pair.
        stage_sep_m: f32,
        /// Pair distance band `[min, max]` (m) inside which the walk has arrived.
        arrive_band_m: [f32; 2],
        /// Ceiling for `timeout_sec` while the walk is still closing in on its destination.
        timeout_cap_sec: f32,
        /// Smallest distance (m) from `mover` to `last_nav_dest` seen so far.
        best_remaining_m: f32,
        /// Set once the navmesh -> straight-line task switch has been issued.
        straight_reissued: bool,
        /// Horizontal position of `mover` when the walk was planned (`has_moved` is measured
        /// from it, never from the pair distance a drifting partner also changes).
        mover_start_xy: [f32; 2],
        /// Fixed unit pair axis (mover -> partner) the walk is aimed along: the partner's contour
        /// line, or the slot axis of an island relocate. `[0, 0]` follows the live pair axis.
        walk_axis: [f32; 2],
        /// Slot `tasked_partner` was sent to (meaningful only while it is valid).
        partner_slot: [f32; 3],
        /// Horizontal position of `tasked_partner` when the relocate was planned.
        partner_start_xy: [f32; 2],
        /// Times `tasked_partner` has been re-tasked to `partner_slot` after stopping short.
        partner_reissues: u8,
    },
    /// Stage 2: Synchronized motion-warped scene graph + analytic Two-Bone IK.
    Playing,
}

impl ScenePhase {
    /// Enter Stage 1 with an approach timeout sized to the walk actually commanded:
    /// `max(spec timeout, 2.0 s + 1.5 x path / speed)`, extensible to 3x that while closing in.
    #[allow(clippy::too_many_arguments)]
    fn approaching(
        spec: &SceneSpec,
        mover: EntityHandle,
        tasked_partner: EntityHandle,
        path_len_m: f32,
        capture_radius_m: f32,
        initial_dist_m: f32,
        nav_dest: [f32; 3],
        stage_sep_m: f32,
        arrive_band_m: [f32; 2],
        mover_start_xy: [f32; 2],
        walk_axis: [f32; 2],
    ) -> Self {
        let path_len_m = if path_len_m.is_finite() {
            path_len_m.max(0.0)
        } else {
            0.0
        };
        let (timeout_sec, timeout_cap_sec) = if path_len_m > 1e-3 {
            let speed_mps = spec.approach.move_speed.speed_mps().max(0.1);
            let modelled = APPROACH_TIMEOUT_BASE_SEC
                + APPROACH_TIMEOUT_PATH_FACTOR * path_len_m / speed_mps;
            let timeout_sec = spec.approach.timeout_sec.max(modelled);
            (timeout_sec, timeout_sec * APPROACH_TIMEOUT_CAP_FACTOR)
        } else {
            // Nothing was told to walk (waiting on streaming only): the pack's timeout stands.
            (spec.approach.timeout_sec, spec.approach.timeout_sec)
        };
        Self::Approaching {
            mover,
            elapsed_sec: 0.0,
            timeout_sec,
            capture_radius_m,
            initial_dist_m,
            last_nav_dest: nav_dest,
            repath_timer_sec: 0.0,
            settled_sec: 0.0,
            has_moved: false,
            tasked_partner,
            stage_sep_m,
            arrive_band_m,
            timeout_cap_sec,
            best_remaining_m: path_len_m,
            straight_reissued: false,
            mover_start_xy,
            walk_axis,
            partner_slot: [0.0; 3],
            partner_start_xy: [0.0; 2],
            partner_reissues: 0,
        }
    }
}

pub type GarmentStateMap = BTreeMap<GarmentSlot, (GarmentState, i32, i32, f32)>;
pub type ActorGarmentMap = BTreeMap<EntityHandle, GarmentStateMap>;
type ClothCapsule = ([f32; 3], [f32; 3], f32);

/// Active N-actor scene instance pinned to the `ManifestSnapshot` generation it started on.
type EmittedFootPin = (LimbSlot, [f32; 3], [f32; 3], f32);
type EmittedFootPinMap = BTreeMap<(EntityHandle, u32), EmittedFootPin>;

#[derive(Debug, Clone)]
struct EmittedBclipLayer {
    actor: EntityHandle,
    clip_hash: InternedId,
    bone_mask: InternedId,
    additive: bool,
    weight: f32,
    blend_out_sec: f32,
    overrides: Vec<BonePoseOverride>,
}

/// Held outgoing `.bclip` layers cross-fading into a successor stage so combined clip weight
/// stays `1.0` across non-looping stage boundaries with zero dip toward the game's base pose.
#[derive(Debug, Clone)]
struct OutgoingBclipCrossfade {
    duration_sec: f32,
    elapsed_sec: f32,
    layers: BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer>,
}

fn blend_bone_pose_overrides(
    from: &[BonePoseOverride],
    to: &[BonePoseOverride],
    alpha: f32,
) -> Vec<BonePoseOverride> {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 1e-5 {
        return from.to_vec();
    }
    if a >= 1.0 - 1e-5 {
        return to.to_vec();
    }
    let from_map: BTreeMap<u16, &BonePoseOverride> = from.iter().map(|b| (b.bone_id, b)).collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(to.len().max(from.len()));
    for dst in to {
        seen.insert(dst.bone_id);
        if let Some(src) = from_map.get(&dst.bone_id) {
            let local_translation = match (src.local_translation, dst.local_translation) {
                (Some(t0), Some(t1)) => {
                    Some(Vec3::from_array(t0).lerp(Vec3::from_array(t1), a).to_array())
                }
                (Some(t0), None) => Some(Vec3::from_array(t0).lerp(Vec3::ZERO, a).to_array()),
                (None, Some(t1)) => Some(Vec3::ZERO.lerp(Vec3::from_array(t1), a).to_array()),
                (None, None) => None,
            };
            let local_rotation = match (src.local_rotation, dst.local_rotation) {
                (Some(r0), Some(r1)) => {
                    let q0 = Quat::from_xyzw(r0[0], r0[1], r0[2], r0[3]).normalize();
                    let mut q1 = Quat::from_xyzw(r1[0], r1[1], r1[2], r1[3]).normalize();
                    if q0.dot(q1) < 0.0 {
                        q1 = -q1;
                    }
                    Some(q0.slerp(q1, a).normalize().to_array())
                }
                (Some(r0), None) => {
                    let q0 = Quat::from_xyzw(r0[0], r0[1], r0[2], r0[3]).normalize();
                    let q1 = if q0.w < 0.0 { -Quat::IDENTITY } else { Quat::IDENTITY };
                    Some(q0.slerp(q1, a).normalize().to_array())
                }
                (None, Some(r1)) => {
                    let q1 = Quat::from_xyzw(r1[0], r1[1], r1[2], r1[3]).normalize();
                    let q0 = if q1.w < 0.0 { -Quat::IDENTITY } else { Quat::IDENTITY };
                    Some(q0.slerp(q1, a).normalize().to_array())
                }
                (None, None) => None,
            };
            let local_scale = match (src.local_scale, dst.local_scale) {
                (Some(s0), Some(s1)) => {
                    Some(Vec3::from_array(s0).lerp(Vec3::from_array(s1), a).to_array())
                }
                (Some(s0), None) => Some(Vec3::from_array(s0).lerp(Vec3::ONE, a).to_array()),
                (None, Some(s1)) => Some(Vec3::ONE.lerp(Vec3::from_array(s1), a).to_array()),
                (None, None) => None,
            };
            out.push(BonePoseOverride {
                bone_id: dst.bone_id,
                local_translation,
                local_rotation,
                local_scale,
                weight: (src.weight * (1.0 - a) + dst.weight * a).clamp(0.0, 1.0),
            });
        } else {
            let mut copy = *dst;
            copy.weight = (copy.weight * a).clamp(0.0, 1.0);
            out.push(copy);
        }
    }
    for src in from {
        if !seen.contains(&src.bone_id) {
            let mut copy = *src;
            copy.weight = (copy.weight * (1.0 - a)).clamp(0.0, 1.0);
            if copy.weight > 1e-4 {
                out.push(copy);
            }
        }
    }
    out
}

/// Detached post-scene pose & IK fade-out that immediately hands AI/locomotion/IK/camera
/// ownership back to the native game engine while smoothly decaying residual `.bclip` Stage-1
/// `crFrame` overrides and foot IK pins (`C^2` quintic smootherstep) directly against the live
/// engine animation graph over `duration_sec`.
#[derive(Debug, Clone)]
struct FadingPoseRelease {
    actor: EntityHandle,
    clip_hash: InternedId,
    bone_mask: InternedId,
    additive: bool,
    start_weight: f32,
    elapsed_sec: f32,
    duration_sec: f32,
    overrides: Vec<BonePoseOverride>,
    stop_layered_bone_mask: Option<InternedId>,
    ik_pins: Vec<(LimbSlot, [f32; 3], [f32; 3], f32)>,
    pelvis_offset: Option<([f32; 3], f32)>,
}

/// First-frame planar transform factored out of the imported pelvis track.
#[derive(Debug, Clone, Copy)]
struct PairReference {
    xy: Vec3,
    heading: Quat,
}

#[derive(Debug, Clone)]
pub(crate) struct SharedPair {
    // Retain sub-frame precision across long takes, even when sampling in f32.
    clock_sec: f64,
    // Placement follows scene role order. Sampling follows node clip order,
    // which may be reversed relative to the roles.
    references: [PairReference; 2],
    clips: [(String, Arc<crate::bclip::Bclip>); 2],
}

impl SharedPair {
    fn advance(&mut self, previous: f32, step: f32, duration: f32) -> f32 {
        if self.clock_sec as f32 != previous {
            self.clock_sec = f64::from(previous);
        }
        self.clock_sec += f64::from(step);
        let elapsed = self.clock_sec as f32;
        // Uneven steps can sum to one ULP below the duration (31 + 69 ms).
        if duration - elapsed <= duration * f32::EPSILON { duration } else { elapsed }
    }
}

impl ActiveScene {
    fn ensure_shared_pair(
        &mut self,
        clips: Option<&BclipLibrary>,
        spec: &SceneSpec,
        node: &NodeSpec,
    ) -> bool {
        if let Some(pair) = &self.shared_pair {
            return clips.is_some_and(|lib| pair.clips.iter().all(|pin| lib.contains_pin(pin)));
        }
        self.shared_pair = clips.zip(self.snapshot.scene_packs.get(&self.scene_hash))
            .and_then(|(lib, pack)| PairReference::pair(lib, pack, spec, node));
        self.shared_pair.is_some()
    }
}

impl PairReference {
    fn read(clip: &crate::bclip::Bclip) -> Option<Self> {
        if clip.header.frame_count == 0
            || clip.header.flags.contains(BclipFlags::ADDITIVE)
            || !clip.header.flags.contains(BclipFlags::TPOSE_REFERENCE)
        {
            return None;
        }
        let pelvis = clip.tracks.iter().find(|t| t.bone_id == SKEL_PELVIS)?;
        let pos = Vec3::from_array(*pelvis.translations.as_ref()?.first()?);
        let rot = Quat::from_array(*pelvis.rotations.as_ref()?.first()?);
        if !pos.is_finite() || !rot.is_normalized() {
            return None;
        }
        let forward = rot * Vec3::NEG_Y;
        if forward.x.hypot(forward.y) < 1e-4 {
            return None;
        }
        Some(Self {
            xy: Vec3::new(pos.x, pos.y, 0.0),
            heading: Quat::from_rotation_z(forward.x.atan2(-forward.y)),
        })
    }

    fn pair(
        lib: &BclipLibrary,
        pack: &str,
        spec: &SceneSpec,
        node: &NodeSpec,
    ) -> Option<SharedPair> {
        let read = |role: &str| {
            let clip = node.clips.iter().find(|c| c.role == role)?;
            let path = clip.bclip_path.as_deref()?;
            lib.pin_scoped(pack, path)
        };
        let first = read(&spec.roles.first()?.slot)?;
        let second = read(&spec.roles.get(1)?.slot)?;
        let (a, b) = (&first.1.header, &second.1.header);
        if a.fps == 0 || a.duration_ms == 0 || a.fps != b.fps
            || a.frame_count != b.frame_count || a.duration_ms != b.duration_ms
            || a.flags.contains(BclipFlags::LOOPING) || b.flags.contains(BclipFlags::LOOPING)
            // Clip headers store integer milliseconds. Permit one millisecond of rounding.
            || (node.duration_sec - a.duration_ms as f32 / 1000.0 / node.clips.first()?.rate).abs() > 0.001
        {
            return None;
        }
        let refs = [Self::read(&first.1)?, Self::read(&second.1)?];
        if let Some(hands) = &node.paired_hands {
            for (role, clip) in spec.roles.iter().zip([&first.1, &second.1]) {
                let (side, _) = hands.marker(&role.slot)?;
                if crate::shared_fit::invalid_track(clip, side).is_some()
                    || hands.to_sec + hands.blend_sec > a.duration_ms as f32 * 0.001
                {
                    return None;
                }
            }
        }
        let distance = refs[0].xy.distance(refs[1].xy);
        let clips = if node.clips.first()?.role == spec.roles[0].slot {
            [first, second]
        } else {
            [second, first]
        };
        (0.05..=2.0).contains(&distance).then_some(SharedPair { clock_sec: 0.0, references: refs, clips })
    }

    fn localize(self, poses: &mut [BonePoseOverride]) {
        let inverse = self.heading.conjugate();
        for ov in poses {
            if ov.bone_id == SKEL_PELVIS {
                ov.local_translation = ov.local_translation.map(|t| {
                    (inverse * (Vec3::from_array(t) - self.xy)).to_array()
                });
                ov.local_rotation = ov.local_rotation.map(|q| {
                    (inverse * Quat::from_array(q)).normalize().to_array()
                });
            } else {
                // Keep native bind lengths.
                ov.local_translation = None;
            }
        }
    }
}

/// Resolve both clips once for shared playback. The partner sampler only reads
/// the seven torso/head tracks and uses the same clock as the current actor.
fn shared_samples<'a>(
    node: &NodeSpec,
    pinned: Option<&'a SharedPair>,
    roles: &BTreeMap<String, EntityHandle>,
    world: &WorldSnapshot,
    profiles: Option<&BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>>,
) -> Option<[crate::shared_fit::Actor<'a>; 2]> {
    let [first, second] = node.clips.as_slice() else { return None };
    let pinned = pinned?;
    let resolve = |spec: &ClipSpec, index: usize| {
        if spec.bone_mask != crate::manifest::SHARED_ORIGIN_MASK {
            return None;
        }
        let handle = roles.get(&spec.role)?;
        let clip = pinned.clips[index].1.as_ref();
        let metrics = profiles.and_then(|p| p.get(handle)).map(|p| p.effective_metrics)
            .or_else(|| world.actors.iter().find(|a| a.handle == *handle).map(|a| a.skeleton))?;
        Some(crate::shared_fit::Actor {
            clip, metrics, origin: PairReference::read(clip)?.xy,
        })
    };
    Some([resolve(first, 0)?, resolve(second, 1)?])
}

/// The two known ground poses before taking a common frame. Never synthesize an
/// exit on terrain outside the approach, even if the original path becomes blocked.
#[derive(Debug, Clone, Copy)]
struct SharedOriginExit {
    poses: [(EntityHandle, TransformPod); 2],
}

/// Check the same cast corridor before preview leases and again before any approach.
fn shared_approach_clear(world: &WorldSnapshot, actors: [EntityHandle; 2]) -> bool {
    let [Some(a), Some(b)] = actors.map(|h| world.actors.iter().find(|a| a.handle == h)) else {
        return false;
    };
    let path = SharedOriginExit { poses: [(a.handle, a.root), (b.handle, b.root)] };
    path.clear_segment(world, 0.10, 8.0)
}

/// Reject obsolete or mismatched imports before taking control of the cast.
pub(crate) fn check_shared_clips(
    lib: &BclipLibrary,
    pack: &str,
    spec: &SceneSpec,
) -> Result<SharedPair, &'static str> {
    let node = spec.nodes.first().ok_or("Missing paired take")?;
    if let Some(pair) = PairReference::pair(lib, pack, spec, node) {
        return Ok(pair);
    }
    for binding in &node.clips {
        let (_, clip) = binding.bclip_path.as_deref().and_then(|path| lib.pin_scoped(pack, path))
            .ok_or("Missing paired clip. Reimport both tracks")?;
        if !clip.header.flags.contains(BclipFlags::TPOSE_REFERENCE) {
            return Err("Missing TPOSE_REFERENCE. Reimport both tracks with the current importer");
        }
        if let Some((side, _)) = node.paired_hands.as_ref().and_then(|h| h.marker(&binding.role)) {
            if crate::shared_fit::invalid_track(&clip, side).is_some() {
                return Err("Missing or invalid paired spine or arm rotation track. Reimport both tracks");
            }
        }
    }
    Err("Incompatible paired tracks. Reimport both together")
}

/// Carry both scoped clip identities across lease acquisition and the first tick.
#[derive(Debug)]
pub struct SharedPreview {
    snapshot: Arc<ManifestSnapshot>,
    scene: InternedId,
    pair: SharedPair,
    actors: [EntityHandle; 2],
}

impl SharedPreview {
    pub fn prepare(
        snapshot: &Arc<ManifestSnapshot>,
        scene: InternedId,
        lib: &BclipLibrary,
        world: &WorldSnapshot,
        actors: [EntityHandle; 2],
    ) -> Result<Self, &'static str> {
        let pack = snapshot.scene_packs.get(&scene).ok_or("Missing source pack")?;
        let spec = snapshot.scenes.get(&scene).ok_or("Missing paired scene")?;
        if !spec.shared_origin() || !spec.valid_shared_origin_pair() {
            return Err("Invalid shared scene");
        }
        let pair = check_shared_clips(lib, pack, spec)?;
        if !shared_approach_clear(world, actors) {
            return Err("Move the pair closer on clear ground");
        }
        Ok(Self { snapshot: Arc::clone(snapshot), scene, pair, actors })
    }
}

impl SharedOriginExit {
    fn clear(&self, world: &WorldSnapshot, margin: f32) -> bool {
        self.clear_segment(world, margin, 2.0)
    }

    fn clear_segment(&self, world: &WorldSnapshot, margin: f32, max_distance: f32) -> bool {
        let [(a, start), (b, end)] = self.poses;
        let from = start.position_vec3();
        let to = end.position_vec3();
        // Sample at <= 10 cm, padding by half a step so thin walls cannot slip through.
        let distance = from.distance(to);
        if !distance.is_finite() || distance > max_distance {
            return false;
        }
        let steps = (distance / 0.10).ceil().max(1.0) as usize;
        let radius = STAGED_PAIR_ACTOR_RADIUS_M + margin + 0.05;
        (0..=steps).all(|i| {
            let point = from.lerp(to, i as f32 / steps as f32);
            horizontal_clearance_filtered_m(point, &world.world_perception.obstacles, |o| {
                o.entity != Some(a) && o.entity != Some(b)
            }) >= radius && world.actors.iter().all(|actor| {
                let pos = actor.root.position_vec3();
                actor.handle == a || actor.handle == b
                    || (pos.z - point.z).abs() > 1.8
                    || xy_distance_m(pos, point) >= radius + STAGED_PAIR_ACTOR_RADIUS_M
            })
        })
    }

    fn still_bound(&self, world: &WorldSnapshot) -> bool {
        let end = self.poses[1].1.position_vec3();
        self.poses.iter().all(|&(handle, pose)| {
            world.actors.iter().find(|a| a.handle == handle).is_some_and(|a| {
                let start = pose.position_vec3();
                let span = end - start;
                let pos = a.root.position_vec3();
                let u = ((pos - start).dot(span) / span.length_squared().max(1e-6)).clamp(0.0, 1.0);
                a.health_norm.is_finite() && a.health_norm > 0.0
                    && !a.flags.intersects(ActorStateFlags::IN_VEHICLE | ActorStateFlags::ATTACHED_TO_PROP)
                    && pos.distance(start + u * span) < 0.20
            })
        })
    }
}

/// Smooth `C^2` Stage-2 face-to-face alignment blend for paired scenes (`pair_align_facing`).
#[derive(Debug, Clone)]
struct PairAlignBlend {
    elapsed_sec: f32,
    duration_sec: f32,
    entries: Vec<(EntityHandle, Vec3, Quat, Vec3, Quat)>,
}

/// Anatomical body region of a corridor socket, used to scope recoil/impact waves and
/// cooperative target counter-aim strictly to the matching body zone (preventing cross-region
/// spillover such as pelvic thrusts inflating facial cheek springs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CorridorBodyRegion {
    HeadFace,
    PelvisLower,
    TorsoChest,
    Limb,
    Generic,
}

/// Deterministically classify a corridor socket's body region from its optional `proxy_part`
/// and resolved parent bone name across vanilla RAGE 8/9 and custom `@role:*` skeletons.
pub fn classify_corridor_body_region(
    proxy_part: Option<&str>,
    bone_name: &str,
) -> CorridorBodyRegion {
    if let Some(part) = proxy_part.map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "head" | "neck" | "face" | "mouth" => return CorridorBodyRegion::HeadFace,
            "pelvis" | "groin" | "l_thigh" | "r_thigh" | "thigh" | "hip" | "glute" => {
                return CorridorBodyRegion::PelvisLower;
            }
            "chest" | "belly" | "torso" | "abdomen" | "spine" => {
                return CorridorBodyRegion::TorsoChest;
            }
            "l_hand" | "r_hand" | "l_forearm" | "r_forearm" | "l_upper_arm" | "r_upper_arm"
            | "l_calf" | "r_calf" | "l_foot" | "r_foot" => {
                return CorridorBodyRegion::Limb;
            }
            _ => {}
        }
    }
    let b = bone_name.trim();
    if matches!(b, "SKEL_Head" | "SKEL_Neck_1" | "SKEL_Neck0" | "SKEL_Neck1")
        || b.starts_with("@role:face.")
        || b.starts_with("FB_")
        || b.starts_with("FACIAL_")
        || b.starts_with("FACE_")
    {
        return CorridorBodyRegion::HeadFace;
    }
    if matches!(b, "SKEL_Pelvis" | "SKEL_L_Thigh" | "SKEL_R_Thigh")
        || b.starts_with("@role:aux.glute")
        || b.starts_with("@role:aux.genital")
    {
        return CorridorBodyRegion::PelvisLower;
    }
    if b.starts_with("SKEL_Spine")
        || b.starts_with("@role:aux.chest")
        || b.starts_with("@role:aux.belly")
    {
        return CorridorBodyRegion::TorsoChest;
    }
    if b.contains("Hand")
        || b.contains("Forearm")
        || b.contains("UpperArm")
        || b.contains("Calf")
        || b.contains("Foot")
        || b.contains("Finger")
        || b.contains("Clavicle")
    {
        return CorridorBodyRegion::Limb;
    }
    CorridorBodyRegion::Generic
}

#[derive(Debug, Clone)]
struct ActorMicroLifeState {
    gaze: GazeArbiter,
    affect: AffectState,
    full_breathing: FullChainBreathingState,
    anti_loop: AntiLoopLifeModulator,
}

impl ActorMicroLifeState {
    fn for_actor(actor: EntityHandle) -> Self {
        Self {
            gaze: GazeArbiter::new(actor.raw as u64),
            affect: AffectState::default(),
            full_breathing: FullChainBreathingState::new(),
            anti_loop: AntiLoopLifeModulator::new(actor.raw as u64),
        }
    }
}

/// References from the actual solve, including actor-specific socket overrides.
/// No desired transform is treated as a measurement of the attached object.
#[derive(Debug, Clone, Copy)]
pub struct SolvedPropContact {
    pub sample: backlot_bridge::pose_capture::SolverContact,
    pub source: EntityHandle,
    pub target: EntityHandle,
    pub prop_hash: InternedId,
    pub target_bone: u16,
}

#[derive(Debug)]
struct CorridorSelection {
    // Absolute command index and exact source/target socket pair this pass.
    grip_command: Option<(usize, ProbeGripKey)>,
    name: String,
    solved: Option<SolvedPropContact>,
}

fn selected_grip_key(
    selections: &BTreeMap<usize, CorridorSelection>,
    command: usize,
) -> Option<ProbeGripKey> {
    selections.values().find_map(|s| {
        let (index, key) = s.grip_command?;
        (index == command).then_some(key)
    })
}

#[derive(Debug)]
struct SceneArmDiagnostics {
    tick: u64,
    actor: EntityHandle,
    requested: [bool; 2],
    arms: [Option<backlot_bridge::pose_capture::ArmDiagnostic>; 2],
}


#[derive(Debug)]
pub struct ActiveScene {
    admitted_cast: crate::admission::Cast,
    // Pinned at start so reloads cannot change ownership at teardown.
    preserve_appearance: bool,
    pub instance_id: SceneInstanceId,
    pub scene_hash: InternedId,
    pub snapshot: Arc<ManifestSnapshot>,
    pub phase: ScenePhase,
    pub current_node_id: String,
    pub node_elapsed_sec: f32,
    /// Unwrapped total time spent inside `current_node_id` (so looping nodes do not re-trigger `blend_in`).
    pub node_total_elapsed_sec: f32,
    /// Continuous normalized intensity (0.0..=1.0) scaling playback rate via the active node/scene
    /// `intensity_rate_range` (default `0.70×..=1.50×`) & facial expression weight.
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
    /// Active `.bclip` pose override streams `(actor, clip_hash, bone_mask)` tracked for teardown zeroing.
    pub active_bclips: Vec<(EntityHandle, InternedId, InternedId)>,
    pub camera_active: bool,
    pub pending_inputs: Vec<(String, String)>,
    pub active_windows: Vec<ActiveWindow>,
    pub inertializers: BTreeMap<(EntityHandle, InternedId), ActorInertializer>,
    pub prev_bclip_poses: BTreeMap<(EntityHandle, InternedId), Vec<BonePoseOverride>>,
    pub prev_world_bones: BTreeMap<EntityHandle, Vec<(u16, TransformPod)>>,
    pub pose_feature_cache: PoseFeatureCache,
    pub warp_elapsed_sec: f32,
    pub warp_duration_sec: f32,
    pub warp_initial_delta: BTreeMap<EntityHandle, ([f32; 3], f32)>,
    pair_align_blend: Option<PairAlignBlend>,
    pub(crate) paired_fit: Option<crate::shared_fit::FitSample>,
    shared_pair: Option<SharedPair>,
    shared_origin_exit: Option<SharedOriginExit>,
    pub corridor_telemetry: BTreeMap<String, CorridorContactTelemetry>,
    corridor_pair_telemetry: BTreeMap<(EntityHandle, EntityHandle, String), CorridorContactTelemetry>,
    corridor_owners: BTreeMap<String, (EntityHandle, EntityHandle, CorridorBodyRegion, u16)>,
    corridor_selected_targets: BTreeMap<usize, CorridorSelection>,
    active_corridor_layers: BTreeSet<(EntityHandle, InternedId, InternedId)>,
    pub prev_corridor_depths: BTreeMap<(EntityHandle, EntityHandle, String), f32>,
    pub phase_warp_profile: PhaseWarpProfile,
    pub spring_bone_scale: f32,
    pub actor_garments: ActorGarmentMap,
    pub pose_scratch: PoseEvalScratch,
    driver_runtime: ContactDriverRuntime,
    spring_runtimes: BTreeMap<EntityHandle, ActorSpringBoneRuntime>,
    breathing_states: BTreeMap<EntityHandle, BreathingPhaseState>,
    original_worn_garments: BTreeMap<(EntityHandle, GarmentSlot), (i32, i32, f32)>,
    active_garment_variants: BTreeMap<(EntityHandle, GarmentSlot), GarmentVariantSpec>,
    active_garment_refit: BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
    last_composite_wearables: BTreeMap<EntityHandle, WearableFlags>,
    corridor_hysteresis: BTreeMap<(EntityHandle, EntityHandle, String), CorridorHistory>,
    staged_surface_height_m: f32,
    soft_tissue_state: AnatomicalSoftTissueState,
    micro_life_states: BTreeMap<EntityHandle, ActorMicroLifeState>,
    contact_friction_states: BTreeMap<(EntityHandle, String), LuGreFrictionState>,
    com_pelvis_bias_xy: BTreeMap<EntityHandle, [f32; 2]>,
    /// Hand-space attach offset last sent for each held prop `(actor, prop_model_hash)` after the
    /// grasp solver seated it against the palm, so the correction is sent once, not every tick.
    seated_prop_offsets: BTreeMap<(EntityHandle, InternedId), [f32; 3]>,
    /// Held-probe grasp plan per corridor engagement, decided once so the prop never slides in
    /// the hand from tick to tick (see [`crate::grip_clearance`]).
    probe_grip_plans: BTreeMap<ProbeGripKey, ProbeGripClearance>,
    leases: EntityLeaseRegistry,
    prev_bclip_times: BTreeMap<(EntityHandle, InternedId), f32>,
    grounding_states: BTreeMap<EntityHandle, ActorGroundingState>,
    grounding_foot_pins: BTreeMap<(EntityHandle, u32), LimbSlot>,
    prev_actor_roots: BTreeMap<EntityHandle, Vec3>,
    ped_ik_control_actors: BTreeSet<EntityHandle>,
    prev_anchor_parent_tf: Option<(EntityHandle, TransformPod)>,
    prev_pair_penetrations: BTreeMap<(EntityHandle, EntityHandle, &'static str, &'static str), f32>,
    active_driver_expressions: BTreeMap<EntityHandle, BTreeSet<InternedId>>,
    last_emitted_bclips: BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer>,
    outgoing_bclip_crossfade: Option<OutgoingBclipCrossfade>,
    /// Overrides of the last `PRE_EXPR_IK` layer emitted per actor (empty = none live). The
    /// buffers are reused tick to tick so remembering them never allocates in steady state.
    last_emitted_ik_overrides: BTreeMap<EntityHandle, Vec<BonePoseOverride>>,
    player_arm_solve: Option<(u64, EntityHandle, bool, f32)>,
    arm_diagnostics: Vec<SceneArmDiagnostics>,
    last_emitted_foot_pins: EmittedFootPinMap,
    last_emitted_pelvis_offsets: BTreeMap<EntityHandle, ([f32; 3], f32)>,
    active_auto_transition: Option<ActiveAutoTransition>,
    material_feedback_states: BTreeMap<EntityHandle, ActorMaterialFeedbackState>,
    last_material_feedback: BTreeMap<EntityHandle, ActorMaterialFeedbackSample>,
    direct_touch: DirectTouchAdmittanceSolver,
    xpbd_tethers: Vec<XpbdTetherConstraint>,
    last_tether_telemetry: Vec<TetherSolveTelemetry>,
    last_micro_intent_sig: Option<(String, u32)>,
    spatial_graph_state: SpatialGraphSceneState,
    spatial_graph_hand_pins: BTreeMap<(EntityHandle, u32), LimbSlot>,
    /// Actors held under Epic #34 Phase 1A `Candidate B1` kinematic scene shell
    /// (`FREEZE_ENTITY_POSITION(true)` with collision ON + native IK disabled).
    kinematic_shell_actors: BTreeSet<EntityHandle>,
    /// High-water normalized health (`0.0..=1.0`) per bound actor for 1-tick damage interruption.
    actor_health_watermarks: BTreeMap<EntityHandle, f32>,
    /// Perceived furniture/prop entity matched by contextual-first staging so obstacle repulsion
    /// never pushes actors off the matched anchor prop.
    staged_ignore_entity: Option<EntityHandle>,
    /// Actors already issued an atomic `ExtractFromScenario` during Stage-1 staging.
    extracted_scenario_actors: BTreeSet<EntityHandle>,
    /// Open-island destination resolved by `plan_open_world_staging` when local clutter forces shift.
    staged_open_island_center: Option<[f32; 3]>,
    /// True when Stage 1 actively issued `NavigateToAnchor` to walk actors to `staged_open_island_center`.
    staged_open_island_relocate: bool,
    /// `(entry node index, blend duration s)` when the Stage-2 align blend was lengthened past
    /// the pack's `warp_duration_sec` so its glide stays at walking speed; the entry node's
    /// corridor ramp-in then starts after the longer blend.
    pair_align_extended: Option<(usize, f32)>,
    /// Stage-2 entry re-plans spent because the staged pair placement was obstructed.
    stage_replans: u8,
    /// Epic #34 Phase 2 pre-expression XPBD/PBIK temporal elbow-pole & solved-bone cache.
    island_cache: IslandTemporalCache,
}

/// Semantic scene interaction flag bits mirroring `backlot-plugin-abi` v0.12 `INTERACT_FLAG_*`.
pub const MICRO_INTERACT_STRIP_UPPER: u32 = 1 << 0;
pub const MICRO_INTERACT_STRIP_LOWER: u32 = 1 << 1;
pub const MICRO_INTERACT_CONTACT_CHEST: u32 = 1 << 2;
pub const MICRO_INTERACT_CONTACT_ORAL: u32 = 1 << 3;
pub const MICRO_INTERACT_CONTACT_VAGINAL: u32 = 1 << 4;
pub const MICRO_INTERACT_CONTACT_ANAL: u32 = 1 << 5;
pub const MICRO_INTERACT_OVERRIDE_MICRO: u32 = 1 << 6;
pub const MICRO_INTERACT_FOREPLAY_ONLY: u32 = 1 << 7;

/// Phase event discriminants mirroring `backlot-plugin-abi` v0.12 `MICRO_PHASE_*`.
pub const MICRO_PHASE_STAGE_ENTER: u8 = 0;
pub const MICRO_PHASE_STAGE_CHANGE: u8 = 1;
pub const MICRO_PHASE_GARMENT_CHANGE: u8 = 2;
pub const MICRO_PHASE_SCENE_EXIT: u8 = 3;
pub const MICRO_PHASE_TICK: u8 = 4;

/// Maximum per-axis pelvis delta (meters) a companion plugin `on_pre_ik` hook may request (`±40 mm`).
pub const PRE_IK_MAX_PELVIS_DELTA_M: f32 = 0.040;
/// Maximum pelvis pitch delta (radians) a companion plugin `on_pre_ik` hook may request (`±0.21 rad`).
pub const PRE_IK_MAX_PELVIS_PITCH_RAD: f32 = 0.21;

/// Pure-Rust representation of a dynamic socket pose returned by a companion `on_pre_ik` hook.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MicroSolveSocketPose {
    pub socket_hash: u64,
    pub parent_bone_id: u16,
    pub offset_local_m: [f32; 3],
    pub normal_local: [f32; 3],
    pub opening_radius_m: f32,
}

/// Pure-Rust read-only context passed into [`MicroSolveHooks`] callbacks on the script fiber.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MicroSolveIntent {
    pub interaction_flags: u32,
    pub scene_id: SceneInstanceId,
    pub node_hash: u64,
    pub actor_a: EntityHandle,
    pub actor_b: EntityHandle,
    pub socket_hash: u64,
    pub dt_sec: f32,
    pub intensity: f32,
    pub lod_tier: u8,
    pub posture_in: u8,
    pub posture_out: u8,
    pub phase_event: u8,
}

/// Pure-Rust stack output returned by [`MicroSolveHooks::on_pre_ik`] (clamped by `SceneRunner`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MicroSolvePreIkHint {
    pub has_pelvis_delta: bool,
    pub pelvis_delta_mm: [f32; 3],
    pub pelvis_pitch_delta_rad: f32,
    pub contact_override_count: u8,
    pub contact_overrides: [MicroSolveSocketPose; 4],
}

/// Zero-allocation host callback interface invoked by [`SceneRunner`] for companion body/micro-solve
/// plugins (C-ABI v0.12) without coupling `backlot-stage` to `backlot-sdk` or `backlot-plugin-abi`.
pub trait MicroSolveHooks {
    fn on_scene_intent(&self, intent: &MicroSolveIntent);
    fn on_pre_ik(&self, intent: &MicroSolveIntent) -> MicroSolvePreIkHint;
    fn on_post_ik(&self, intent: &MicroSolveIntent);
}

#[inline]
const fn posture_state_to_u8(p: PostureState) -> u8 {
    match p {
        PostureState::Standing => 0,
        PostureState::Kneeling => 1,
        PostureState::Seated => 2,
        PostureState::Prone => 3,
        PostureState::Wall => 4,
        PostureState::Elevated => 5,
        PostureState::Supine => 6,
        PostureState::AllFours => 7,
        PostureState::SideLying => 8,
    }
}

pub mod outerwear;

impl ActiveScene {
    /// Only call for an explicitly approved preview pair in manifest role order.
    /// A tag alone grants no permission to modify either actor.
    pub fn permits_outerwear(&self, approved_pair: [EntityHandle; 2]) -> bool {
        let Some(spec) = self.snapshot.scenes.get(&self.scene_hash) else { return false };
        outerwear::configured(&self.snapshot, self.scene_hash)
            && spec.roles.len() == 2
            && self.role_bindings.len() == 2
            && approved_pair.iter().all(|actor| actor.raw != 0)
            && approved_pair[0].raw != approved_pair[1].raw
            && spec.roles.iter().zip(approved_pair).all(|(role, actor)| {
                self.role_bindings.get(&role.slot) == Some(&actor)
            })
    }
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

#[derive(Debug, Clone)]
struct FirstPersonRunnerState {
    actor: EntityHandle,
    stabilizer: FirstPersonStabilizer,
    free_look_yaw_deg: f32,
    free_look_pitch_deg: f32,
    last_output: Option<FirstPersonCameraOutput>,
}

/// Synchronous main-tick runner managing 1–10 high-fidelity concurrent N-actor scenes.
#[derive(Debug)]
pub struct SceneRunner {
    pub admission: crate::admission::Admission,
    canonical_pelvis: bool,
    next_instance_id: SceneInstanceId,
    max_concurrent: usize,
    active: BTreeMap<SceneInstanceId, ActiveScene>,
    pending_approach_failures: Vec<(SceneInstanceId, EntityHandle, u64)>,
    paused: bool,
    step_once_requested: bool,
    playback_rate: f32,
    local_sdfs: Option<Arc<LocalSdfLibrary>>,
    body_profiles: BodyProfileRegistry,
    synced_profile_gen: u64,
    active_deform_buffer: ActorDeformBuffer,
    active_morph_weights: BTreeMap<EntityHandle, BodyMorphWeights>,
    morph_filters: BTreeMap<EntityHandle, BodyMorphViscoelasticFilter>,
    body_swap_planner: BodySwapPlanner,
    foot_lock_cache: FootLockCache,
    fired_bclip_markers: Vec<FiredBclipMarker>,
    first_person: Option<FirstPersonRunnerState>,
    fading_releases: Vec<FadingPoseRelease>,
}

struct ApproachPair {
    mover: EntityHandle,
    /// Handle bound to the second role: the actor `mover` walks to.
    target: EntityHandle,
    init_pos: [f32; 3],
    init_skel: SkeletonMetrics,
    targ_pos: [f32; 3],
    targ_skel: SkeletonMetrics,
}

impl ApproachPair {
    /// Horizontal unit direction from the mover to its partner and their horizontal distance.
    /// Coincident actors fall back to `+Y`, matching the walk-destination convention.
    fn approach_dir(&self) -> (f32, f32, f32) {
        let dx = self.targ_pos[0] - self.init_pos[0];
        let dy = self.targ_pos[1] - self.init_pos[1];
        let dist = dx.hypot(dy);
        if dist > 1e-4 {
            (dx / dist, dy / dist, dist)
        } else {
            (0.0, 1.0, dist)
        }
    }

    /// Midpoint the pair will occupy once the mover stands `stage_sep_m` from its partner:
    /// half the stage separation back from the stationary actor along the walk axis `(ux, uy)`.
    fn predicted_stage_midpoint(&self, stage_sep_m: f32, (ux, uy): (f32, f32)) -> Vec3 {
        Vec3::new(
            self.targ_pos[0] - ux * (0.5 * stage_sep_m),
            self.targ_pos[1] - uy * (0.5 * stage_sep_m),
            self.targ_pos[2],
        )
    }
}

/// Stage-2 pair placement resolved by `SceneRunner::plan_pair_align` before anything is locked.
struct PairAlignPlan {
    init_h: EntityHandle,
    targ_h: EntityHandle,
    init_start_pos: Vec3,
    init_start_rot: Quat,
    targ_start_pos: Vec3,
    targ_start_rot: Quat,
    init_dest: Vec3,
    targ_dest: Vec3,
    init_rot: Quat,
    targ_rot: Quat,
    init_needs: bool,
    targ_needs: bool,
    /// Horizontal pair axis used to fan `roles[2..]` out around the staged midpoint.
    axis: (f32, f32),
    desired_sep: f32,
    /// `(parent_entity, surface_height_m)` of the furniture affordance anchoring the pair.
    affordance: Option<(Option<EntityHandle>, f32)>,
    /// Open-ground placement that still overlaps a perceived obstacle: must not be blended into.
    obstructed: bool,
}

/// Outcome of the Stage-2 entry gate (`SceneRunner::try_enter_playing`).
enum StageEntry {
    /// A shared-origin pair cannot safely acquire its common frame.
    Rejected,
    /// The scene entered `ScenePhase::Playing`.
    Entered,
    /// The staged placement was obstructed: the pair is walking to a re-planned open island.
    Replanned,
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

fn lookup_actor_bone_world_pos_with_slice(
    bones: &[(u16, TransformPod)],
    actor: &ActorSnapshot,
    bone_name: &str,
) -> Vec3 {
    let bid = resolve_bone_id(bone_name);
    if let Some(tf) = bones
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

fn lookup_actor_bone_world_pos(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    bone_name: &str,
) -> Vec3 {
    lookup_actor_bone_world_pos_with_slice(world.bones_for(actor), actor, bone_name)
}

fn lookup_actor_pre_ik_bone_world_pos(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    bone_name: &str,
) -> Vec3 {
    lookup_actor_bone_world_pos_with_slice(world.pre_ik_bones_for(actor), actor, bone_name)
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

#[allow(clippy::too_many_arguments)]
fn build_actor_body_volume(
    role: &str,
    actor: &ActorSnapshot,
    posture: PostureState,
    profile: Option<&ResolvedBodyProfile>,
    actor_garments: &ActorGarmentMap,
    active_garment_refit: &BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
    fallback_bones: Option<&[(u16, TransformPod)]>,
    world: &WorldSnapshot,
) -> ActorBodyVolume {
    let bones = world.bones_for(actor);
    let bone_vec = if !bones.is_empty() {
        bones.to_vec()
    } else {
        fallback_bones.unwrap_or(&[]).to_vec()
    };
    let rig = ActorRigPose {
        role: role.to_string(),
        actor: actor.handle,
        root: actor.root,
        posture,
        bones: bone_vec,
        ik_pins_applied: Vec::new(),
        pelvis_offset_m: [0.0; 3],
    };
    let refit_mode = effective_refit_for_actor(active_garment_refit, actor.handle, profile);
    let thickness_map = garment_thickness_map_for_actor(actor_garments, actor.handle);
    resolve_body_volume_for_actor(
        &rig,
        actor.skeleton,
        profile,
        refit_mode,
        (!thickness_map.is_empty()).then_some(&thickness_map),
    )
}

#[allow(clippy::too_many_arguments)]
fn build_actor_body_volume_pre_ik(
    role: &str,
    actor: &ActorSnapshot,
    posture: PostureState,
    profile: Option<&ResolvedBodyProfile>,
    actor_garments: &ActorGarmentMap,
    active_garment_refit: &BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
    fallback_bones: Option<&[(u16, TransformPod)]>,
    world: &WorldSnapshot,
) -> ActorBodyVolume {
    let bones = world.pre_ik_bones_for(actor);
    let bone_vec = if !bones.is_empty() {
        bones.to_vec()
    } else {
        fallback_bones.unwrap_or(&[]).to_vec()
    };
    let rig = ActorRigPose {
        role: role.to_string(),
        actor: actor.handle,
        root: actor.root,
        posture,
        bones: bone_vec,
        ik_pins_applied: Vec::new(),
        pelvis_offset_m: [0.0; 3],
    };
    let refit_mode = effective_refit_for_actor(active_garment_refit, actor.handle, profile);
    let thickness_map = garment_thickness_map_for_actor(actor_garments, actor.handle);
    resolve_body_volume_for_actor(
        &rig,
        actor.skeleton,
        profile,
        refit_mode,
        (!thickness_map.is_empty()).then_some(&thickness_map),
    )
}

fn infer_soft_tissue_preset(
    region: CorridorBodyRegion,
    socket_name: &str,
    explicit_profile: Option<&str>,
) -> Option<SoftTissueRegionPreset> {
    let hint = explicit_profile.unwrap_or(socket_name).to_ascii_lowercase();
    if let Some(prof) = explicit_profile {
        if prof.to_ascii_lowercase().contains("oral") || prof.to_ascii_lowercase().contains("mouth") {
            return Some(SoftTissueRegionPreset::Oral);
        }
        if prof.to_ascii_lowercase().contains("anal") || prof.to_ascii_lowercase().contains("sphincter") {
            return Some(SoftTissueRegionPreset::PelvicAnal);
        }
        if prof.to_ascii_lowercase().contains("glute") || prof.to_ascii_lowercase().contains("butt") {
            return Some(SoftTissueRegionPreset::GluteCleft);
        }
        if prof.to_ascii_lowercase().contains("chest") || prof.to_ascii_lowercase().contains("cleavage") {
            return Some(SoftTissueRegionPreset::ChestCleavage);
        }
        if prof.to_ascii_lowercase().contains("vagin") || prof.to_ascii_lowercase().contains("pelv") {
            return Some(SoftTissueRegionPreset::PelvicVaginal);
        }
        return Some(SoftTissueRegionPreset::Custom);
    }
    match region {
        CorridorBodyRegion::HeadFace => Some(SoftTissueRegionPreset::Oral),
        CorridorBodyRegion::PelvisLower => {
            if hint.contains("anal") || hint.contains("sphincter") {
                Some(SoftTissueRegionPreset::PelvicAnal)
            } else if hint.contains("glute") || hint.contains("butt") {
                Some(SoftTissueRegionPreset::GluteCleft)
            } else {
                Some(SoftTissueRegionPreset::PelvicVaginal)
            }
        }
        CorridorBodyRegion::TorsoChest => {
            if hint.contains("cleavage") || hint.contains("breast") || hint.contains("chest") {
                Some(SoftTissueRegionPreset::ChestCleavage)
            } else {
                None
            }
        }
        CorridorBodyRegion::Limb | CorridorBodyRegion::Generic => None,
    }
}

fn resolve_target_sdf_for_actor<'a>(
    local_sdfs: Option<&'a LocalSdfLibrary>,
    pack_id: Option<&str>,
    profile: Option<&ResolvedBodyProfile>,
    socket: Option<&crate::manifest::SocketSpec>,
    part_name: &str,
) -> Option<&'a crate::local_sdf::LocalSdfGrid> {
    let lib = local_sdfs?;
    if let Some(p) = profile.and_then(|bp| bp.resolve_sdf_path(part_name)) {
        if let Some(g) = lib.get_for_pack(pack_id, p) {
            return Some(g);
        }
    }
    if let Some(p) = socket.and_then(|s| s.sdf_path.as_deref()) {
        if let Some(g) = lib.get_for_pack(pack_id, p) {
            return Some(g);
        }
    }
    None
}

fn garment_thickness_map_for_actor(
    actor_garments: &ActorGarmentMap,
    actor: EntityHandle,
) -> BTreeMap<GarmentSlot, (GarmentState, f32)> {
    actor_garments
        .get(&actor)
        .map(|m| {
            m.iter()
                .map(|(&slot, &(state, _, _, t))| (slot, (state, t)))
                .collect()
        })
        .unwrap_or_default()
}

fn effective_refit_for_actor(
    active_garment_refit: &BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
    actor: EntityHandle,
    profile: Option<&ResolvedBodyProfile>,
) -> GarmentRefitMode {
    let mut per_slot: BTreeMap<GarmentSlot, GarmentRefitMode> = BTreeMap::new();
    for (&(a, slot), &mode) in active_garment_refit {
        if a == actor {
            per_slot.insert(slot, mode);
        }
    }
    if per_slot.is_empty() {
        profile.map_or(GarmentRefitMode::Natural, |p| p.garment_refit.default_mode)
    } else {
        GarmentRegistry::effective_refit_mode(&per_slot)
    }
}

fn actor_anatomy_key(actor: &ActorSnapshot) -> AnatomyIdentityKey {
    let mut key = actor.anatomy_key;
    if key.ped_model_hash == 0 && actor.archetype_hash != 0 {
        key.ped_model_hash = actor.archetype_hash;
    }
    key
}

fn part_name_to_bone_id(part: &str) -> u16 {
    match part {
        "pelvis" | "l_glute" | "r_glute" => SKEL_PELVIS,
        "belly" => SKEL_SPINE1,
        "chest" | "l_breast" | "r_breast" => SKEL_SPINE3,
        "head" => SKEL_HEAD,
        "neck" => SKEL_NECK_1,
        "l_upper_arm" => SKEL_L_UPPER_ARM,
        "l_forearm" => SKEL_L_FOREARM,
        "l_hand" => SKEL_L_HAND,
        "r_upper_arm" => SKEL_R_UPPER_ARM,
        "r_forearm" => SKEL_R_FOREARM,
        "r_hand" => SKEL_R_HAND,
        "l_thigh" => SKEL_L_THIGH,
        "l_calf" => SKEL_L_CALF,
        "l_foot" => SKEL_L_FOOT,
        "r_thigh" => SKEL_R_THIGH,
        "r_calf" => SKEL_R_CALF,
        "r_foot" => SKEL_R_FOOT,
        _ => SKEL_SPINE3,
    }
}

fn find_world_entity_transform(world: &WorldSnapshot, handle: EntityHandle) -> Option<TransformPod> {
    if let Some(v) = world.vehicles.iter().find(|v| v.handle == handle) {
        return Some(v.root);
    }
    if let Some(a) = world.actors.iter().find(|a| a.handle == handle) {
        return Some(a.root);
    }
    None
}

fn garment_socket_body_part(name: &str) -> &'static str {
    match name {
        "garment:collar" | "garment:zipper" => "chest",
        "garment:waistband_front" | "garment:waistband_back" => "pelvis",
        "garment:hem" => "belly",
        _ => "chest",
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
    resolve_actor_bone_or_socket_for_actor(
        actor,
        bone_or_socket_name,
        pack_id,
        snapshot,
        None,
        None,
        world,
    )
}

/// Actor-scoped variant of [`resolve_actor_bone_or_socket`] checking `actor_profile` socket
/// overrides first and propagating real active garment thickness from `actor_garments` into
/// `garment:*` standard garment sockets.
#[allow(clippy::too_many_arguments)]
pub fn resolve_actor_bone_or_socket_for_actor<'a>(
    actor: &ActorSnapshot,
    bone_or_socket_name: &'a str,
    pack_id: &str,
    snapshot: &'a ManifestSnapshot,
    actor_profile: Option<&'a ResolvedBodyProfile>,
    actor_garments: Option<&GarmentStateMap>,
    world: &WorldSnapshot,
) -> (Vec3, Option<&'a str>, Option<&'a str>) {
    let (position, bone, part, _) = resolve_actor_bone_or_socket_internal(
        actor,
        bone_or_socket_name,
        pack_id,
        snapshot,
        actor_profile,
        actor_garments,
        world,
        false,
    );
    (position, bone, part)
}

#[allow(clippy::too_many_arguments)]
fn resolve_actor_pre_ik_bone_or_socket_for_actor<'a>(
    actor: &ActorSnapshot,
    bone_or_socket_name: &'a str,
    pack_id: &str,
    snapshot: &'a ManifestSnapshot,
    actor_profile: Option<&'a ResolvedBodyProfile>,
    actor_garments: Option<&GarmentStateMap>,
    world: &WorldSnapshot,
) -> (Vec3, Option<&'a str>, Option<&'a str>) {
    let (position, bone, part, _) = resolve_actor_bone_or_socket_internal(
        actor,
        bone_or_socket_name,
        pack_id,
        snapshot,
        actor_profile,
        actor_garments,
        world,
        true,
    );
    (position, bone, part)
}

#[allow(clippy::too_many_arguments)]
fn resolve_actor_bone_or_socket_internal<'a>(
    actor: &ActorSnapshot,
    bone_or_socket_name: &'a str,
    pack_id: &str,
    snapshot: &'a ManifestSnapshot,
    actor_profile: Option<&'a ResolvedBodyProfile>,
    actor_garments: Option<&GarmentStateMap>,
    world: &WorldSnapshot,
    use_pre_ik: bool,
) -> (Vec3, Option<&'a str>, Option<&'a str>, [f32; 3]) {
    let bones = if use_pre_ik {
        world.pre_ik_bones_for(actor)
    } else {
        world.bones_for(actor)
    };
    if let Some(socket) =
        snapshot.resolve_socket_for_actor(pack_id, bone_or_socket_name, actor_profile)
    {
        let base_world =
            lookup_actor_bone_world_pos_with_slice(bones, actor, &socket.parent_bone);
        let parent_rot =
            lookup_actor_bone_world_rot_with_slice(bones, actor, &socket.parent_bone);
        let off = Vec3::from_array(socket.offset_local);
        let safe_off = if off.is_finite() { off } else { Vec3::ZERO };
        let world_pos = base_world + parent_rot * safe_off;
        return (
            world_pos,
            Some(socket.parent_bone.as_str()),
            socket.proxy_part.as_deref(),
            socket.offset_local,
        );
    }
    if bone_or_socket_name.starts_with("garment:") {
        let skel = actor_profile.map_or(actor.skeleton, |p| p.effective_metrics);
        let thickness_mm = if let Some(garments) = actor_garments {
            let t_map: BTreeMap<GarmentSlot, (GarmentState, f32)> = garments
                .iter()
                .map(|(&slot, &(state, _, _, t))| (slot, (state, t)))
                .collect();
            GarmentRegistry::active_thickness_mm_for_part(
                &t_map,
                garment_socket_body_part(bone_or_socket_name),
            )
        } else {
            0.0
        };
        if let Some(socket) = standard_garment_socket(bone_or_socket_name, skel, thickness_mm) {
            let base_world =
                lookup_actor_bone_world_pos_with_slice(bones, actor, &socket.parent_bone);
            let parent_rot =
                lookup_actor_bone_world_rot_with_slice(bones, actor, &socket.parent_bone);
            let off = Vec3::from_array(socket.offset_local);
            let safe_off = if off.is_finite() { off } else { Vec3::ZERO };
            let world_pos = base_world + parent_rot * safe_off;
            return (
                world_pos,
                static_garment_bone_name(&socket.parent_bone),
                socket.proxy_part.as_deref().and_then(static_garment_proxy_part),
                socket.offset_local,
            );
        }
    }
    let world_pos = lookup_actor_bone_world_pos_with_slice(bones, actor, bone_or_socket_name);
    (world_pos, Some(bone_or_socket_name), None, [0.0; 3])
}

fn euler_deg_to_quat(deg: [f32; 3]) -> Quat {
    let [rx, ry, rz] = deg;
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return Quat::IDENTITY;
    }
    Quat::from_euler(EulerRot::XYZ, rx.to_radians(), ry.to_radians(), rz.to_radians()).normalize()
}

fn lookup_actor_bone_world_rot_with_slice(
    bones: &[(u16, TransformPod)],
    actor: &ActorSnapshot,
    bone_name: &str,
) -> Quat {
    let bone_id = resolve_bone_id(bone_name);
    bones
        .iter()
        .find_map(|&(id, tf)| (id == bone_id).then_some(tf.rotation_quat()))
        .unwrap_or_else(|| actor.root.rotation_quat())
}

fn lookup_actor_bone_world_rot(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    bone_name: &str,
) -> Quat {
    lookup_actor_bone_world_rot_with_slice(world.bones_for(actor), actor, bone_name)
}

fn lookup_actor_pre_ik_bone_world_rot(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    bone_name: &str,
) -> Quat {
    lookup_actor_bone_world_rot_with_slice(world.pre_ik_bones_for(actor), actor, bone_name)
}

struct EffectorEmitCtx<'a> {
    spec: &'a SceneSpec,
    node: &'a NodeSpec,
    pack_id: &'a str,
    snapshot: &'a ManifestSnapshot,
    anchor_id: Option<u64>,
    elapsed_sec: f32,
    roles: &'a BTreeMap<String, EntityHandle>,
    actor_profiles: &'a BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
    actor_garments: &'a ActorGarmentMap,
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
    actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
    actor_garments: &ActorGarmentMap,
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

    let src_profile = actor_profiles.get(&src_actor.handle).map(Arc::as_ref);
    let dst_profile = actor_profiles.get(&dst_actor.handle).map(Arc::as_ref);
    let (src_world, src_bone, src_proxy) = resolve_actor_bone_or_socket_for_actor(
        src_actor,
        src_name,
        pack_id,
        snapshot,
        src_profile,
        actor_garments.get(&src_actor.handle),
        world,
    );
    let (dst_world, dst_bone, dst_proxy) = resolve_actor_bone_or_socket_for_actor(
        dst_actor,
        dst_name,
        pack_id,
        snapshot,
        dst_profile,
        actor_garments.get(&dst_actor.handle),
        world,
    );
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

/// Posture used by the canonical evaluator before applying authored clip layers.
pub(crate) fn canonical_posture(node: &NodeSpec, role: &str, elapsed: f32) -> PostureState {
    if let Some(spec) = node.role_posture_spec(role) {
        return spec.posture;
    }
    let start = node.posture_in.unwrap_or(PostureState::Standing);
    if elapsed >= node.duration_sec * 0.5 {
        node.posture_out.unwrap_or(start)
    } else {
        start
    }
}

// During canonical blend-in a floor correction tracks the animated foot while
// the world latch is deferred. Smooth only rapid horizontal movement. Keep
// the current height, and release any lag before the plant takes ownership.
fn approach_plant(
    current: [f32; 3],
    previous: [f32; 3],
    dt: f32,
    remaining: f32,
) -> [f32; 3] {
    use crate::grounding::{
        FOOT_LATCH_MAX_HORIZONTAL_DRIFT_M, FOOT_LOCK_ENTER_VXY_MPS,
        FOOT_LOCK_EXIT_VXY_MPS, FOOT_LOCK_TAU_LOCK_SEC,
    };
    let xy = Vec3::from_array(current) - Vec3::from_array(previous);
    let distance = xy.x.hypot(xy.y);
    if !distance.is_finite() || distance > FOOT_LATCH_MAX_HORIZONTAL_DRIFT_M
        || !dt.is_finite() || dt <= 0.0 || !remaining.is_finite() || remaining <= 0.0
    {
        return current;
    }
    let speed = distance / dt;
    let rate = smootherstep01(
        ((speed - FOOT_LOCK_ENTER_VXY_MPS) / (FOOT_LOCK_EXIT_VXY_MPS - FOOT_LOCK_ENTER_VXY_MPS))
            .clamp(0.0, 1.0),
    );
    // Keep the regular response through peak blend velocity. Shortening it
    // too early forces the foot to catch up during that peak at coarse steps.
    let tau = FOOT_LOCK_TAU_LOCK_SEC.min(remaining);
    // Never carry more than half the previous correction into this frame.
    let carry = 0.5 * rate * (-dt / tau).exp();
    [current[0] - xy.x * carry, current[1] - xy.y * carry, current[2]]
}

struct CanonicalClips<'a> {
    node: &'a NodeSpec,
    elapsed: f32,
    commands: std::ops::Range<usize>,
}

impl CanonicalClips<'_> {
    fn pelvis(
        &self,
        snapshot: &ActorSnapshot,
        roles: &BTreeMap<String, EntityHandle>,
        commands: &[SceneCommand],
    ) -> Option<crate::island_solver::IslandLegFrame> {
        let handle = snapshot.handle;
        let mut matches = roles.iter().filter(|(_, h)| **h == handle);
        let (role, _) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }

        // Use this tick's emitted poses, including outgoing crossfades. The cached
        // layer selected for rotations may omit an outgoing translation writer.
        let mut writer = None;
        let mut other_leg_layer = [false; 2];
        for cmd in &commands[self.commands.clone()] {
            let SceneCommand::ApplyBonePoseOverrides {
                actor, weight, additive, overrides, ..
            } = cmd else {
                continue;
            };
            if *actor != handle || *weight <= 1e-4 {
                continue;
            }
            if !overrides.iter().any(|ov| {
                ov.bone_id == SKEL_PELVIS || ov.bone_id == backlot_bridge::bones::SKEL_ROOT
            }) {
                for ov in overrides {
                    match ov.bone_id {
                        SKEL_L_THIGH | SKEL_L_CALF | SKEL_L_FOOT => other_leg_layer[0] = true,
                        SKEL_R_THIGH | SKEL_R_CALF | SKEL_R_FOOT => other_leg_layer[1] = true,
                        _ => {}
                    }
                }
                continue;
            }
            if *additive || writer.is_some() {
                return None;
            }
            writer = Some((overrides, *weight));
        }
        let (bones, weight) = writer?;
        let mut frame = crate::pose_eval::canonical_clip_pelvis(
            snapshot.skeleton,
            canonical_posture(self.node, role, self.elapsed),
            bones,
            weight,
        )?;
        // A second leg layer makes that foot's single-layer orientation
        // ambiguous. Keep its measured orientation and the valid pelvis.
        for (foot, ambiguous) in frame.feet_relative.iter_mut().zip(other_leg_layer) {
            if ambiguous {
                *foot = None;
            }
        }
        Some(frame)
    }
}

impl SceneRunner {
    /// Only canonical, offline callers know the pre-clip posture. Native game
    /// playback keeps the measured anchor until the adapter provides its pose.
    #[cfg(any(test, feature = "mock"))]
    pub(crate) fn set_canonical_pelvis(&mut self, enabled: bool) {
        self.canonical_pelvis = enabled;
    }

    pub fn new(max_concurrent: usize) -> Self {
        Self {
            admission: Default::default(),
            canonical_pelvis: false,
            next_instance_id: 1,
            max_concurrent,
            active: BTreeMap::new(),
            pending_approach_failures: Vec::new(),
            paused: false,
            step_once_requested: false,
            playback_rate: 1.0,
            local_sdfs: None,
            body_profiles: BodyProfileRegistry::default(),
            synced_profile_gen: 0,
            active_deform_buffer: ActorDeformBuffer::with_default_capacity(),
            active_morph_weights: BTreeMap::new(),
            morph_filters: BTreeMap::new(),
            body_swap_planner: BodySwapPlanner::new(),
            foot_lock_cache: FootLockCache::default(),
            fired_bclip_markers: Vec::new(),
            first_person: None,
            fading_releases: Vec::new(),
        }
    }

    /// Number of currently active detached post-scene engine blend-outs.
    pub fn active_fading_release_count(&self) -> usize {
        self.fading_releases.len()
    }

    fn emit_fading_release_zero(rel: &FadingPoseRelease, out_cmds: &mut Vec<SceneCommand>) {
        out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
            actor: rel.actor,
            clip_hash: rel.clip_hash,
            bone_mask: rel.bone_mask,
            additive: false,
            weight: 0.0,
            overrides: Vec::new(),
        });
        if let Some(bm) = rel.stop_layered_bone_mask {
            out_cmds.push(SceneCommand::StopLayeredClip {
                actor: rel.actor,
                bone_mask: bm,
                blend_out_sec: 0.0,
            });
        }
        for &(limb, _, _, _) in &rel.ik_pins {
            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                actor: rel.actor,
                limb,
                target_world: [0.0; 3],
                pole_world: [0.0; 3],
                weight: 0.0,
            });
        }
        if rel.pelvis_offset.is_some() {
            out_cmds.push(SceneCommand::SetPelvisOffset {
                actor: rel.actor,
                delta_world: [0.0; 3],
                weight: 0.0,
            });
        }
    }

    fn cancel_fading_releases_for_actors(
        &mut self,
        actors: &[EntityHandle],
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if self.fading_releases.is_empty() || actors.is_empty() {
            return;
        }
        let mut kept = Vec::with_capacity(self.fading_releases.len());
        for rel in self.fading_releases.drain(..) {
            if actors.contains(&rel.actor) {
                Self::emit_fading_release_zero(&rel, out_cmds);
            } else {
                kept.push(rel);
            }
        }
        self.fading_releases = kept;
    }

    /// Immediately zero and drain every detached post-scene `FadingPoseRelease` (used on
    /// save/load teardown and Core unload so residual pose/IK layers never persist across reload).
    pub fn cancel_all_fading_releases(&mut self, out_cmds: &mut Vec<SceneCommand>) -> usize {
        let count = self.fading_releases.len();
        for rel in self.fading_releases.drain(..) {
            Self::emit_fading_release_zero(&rel, out_cmds);
        }
        count
    }

    /// Drop detached fading releases in memory only without emitting native commands (used on a
    /// fail-closed `SafetyGate` trip).
    pub fn clear_fading_releases_silent(&mut self) {
        self.fading_releases.clear();
    }

    fn tick_fading_releases(
        &mut self,
        delta_sec: f32,
        world: &WorldSnapshot,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if self.fading_releases.is_empty() {
            return;
        }
        let dt = if delta_sec.is_finite() && delta_sec > 0.0 {
            delta_sec
        } else {
            0.0
        };
        let emergency_flags = ActorStateFlags::DEAD
            | ActorStateFlags::RAGDOLL
            | ActorStateFlags::DOWNED
            | ActorStateFlags::IN_COMBAT;
        let check_world_actors = !(world.tick == 0 && world.actors.is_empty());

        let mut kept = Vec::with_capacity(self.fading_releases.len());
        for mut rel in self.fading_releases.drain(..) {
            let emergency_or_gone = if check_world_actors {
                world
                    .actors
                    .iter()
                    .find(|a| a.handle == rel.actor)
                    .is_none_or(|a| a.flags.intersects(emergency_flags))
            } else {
                false
            };
            if emergency_or_gone || !rel.duration_sec.is_finite() || rel.duration_sec <= 1e-4 {
                Self::emit_fading_release_zero(&rel, out_cmds);
                continue;
            }
            rel.elapsed_sec += dt;
            let u = (rel.elapsed_sec / rel.duration_sec).clamp(0.0, 1.0);
            let decay = (1.0 - smootherstep01(u)).clamp(0.0, 1.0);
            let w = (rel.start_weight * decay).clamp(0.0, 1.0);
            if u < 1.0 && w > 1e-4 {
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor: rel.actor,
                    clip_hash: rel.clip_hash,
                    bone_mask: rel.bone_mask,
                    additive: rel.additive,
                    weight: w,
                    overrides: rel.overrides.clone(),
                });
                for &(limb, target_world, pole_world, pin_start_w) in &rel.ik_pins {
                    let pin_w = (pin_start_w * decay).clamp(0.0, 1.0);
                    out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                        actor: rel.actor,
                        limb,
                        target_world,
                        pole_world,
                        weight: if pin_w > 1e-4 { pin_w } else { 0.0 },
                    });
                }
                if let Some((delta_world, pel_start_w)) = rel.pelvis_offset {
                    let pel_w = (pel_start_w * decay).clamp(0.0, 1.0);
                    out_cmds.push(SceneCommand::SetPelvisOffset {
                        actor: rel.actor,
                        delta_world,
                        weight: if pel_w > 1e-4 { pel_w } else { 0.0 },
                    });
                }
                kept.push(rel);
            } else {
                Self::emit_fading_release_zero(&rel, out_cmds);
            }
        }
        self.fading_releases = kept;
    }

    /// Attach or clear a `.bsdf` [`LocalSdfLibrary`] used for high-precision pairwise contact
    /// refinement and contact-driver evaluation on every tick.
    pub fn set_local_sdf_library(&mut self, sdfs: Option<Arc<LocalSdfLibrary>>) {
        self.local_sdfs = sdfs;
    }

    pub fn local_sdf_library(&self) -> Option<&Arc<LocalSdfLibrary>> {
        self.local_sdfs.as_ref()
    }

    /// Borrow the runner's actor-scoped 4-tier [`BodyProfileRegistry`].
    pub fn body_profiles(&self) -> &BodyProfileRegistry {
        &self.body_profiles
    }

    /// Mutably borrow the runner's actor-scoped [`BodyProfileRegistry`] to register user
    /// calibrations, author `body_profile.toml` profiles, or auto-capsule calibrations.
    pub fn body_profiles_mut(&mut self) -> &mut BodyProfileRegistry {
        &mut self.body_profiles
    }

    /// Borrow the per-tick Tier 2 deformation field buffer populated during active scene ticks.
    pub fn active_deform_buffer(&self) -> &ActorDeformBuffer {
        &self.active_deform_buffer
    }

    /// Borrow per-actor 15-channel custom-body corrective morph weights solved during active ticks.
    pub fn active_morph_weights(&self) -> &BTreeMap<EntityHandle, BodyMorphWeights> {
        &self.active_morph_weights
    }

    /// Borrow the runner's shared-base-body Tier 1 NPC component-swap planner.
    pub fn body_swap_planner(&self) -> &BodySwapPlanner {
        &self.body_swap_planner
    }

    /// Mutably borrow the runner's shared-base-body Tier 1 NPC component-swap planner.
    pub fn body_swap_planner_mut(&mut self) -> &mut BodySwapPlanner {
        &mut self.body_swap_planner
    }

    /// Borrow the runner's bounded `(clip_id_hash, skel_hash)` auto `foot_lock` curve cache.
    pub fn foot_lock_cache(&self) -> &FootLockCache {
        &self.foot_lock_cache
    }

    pub fn foot_lock_cache_mut(&mut self) -> &mut FootLockCache {
        &mut self.foot_lock_cache
    }

    /// Drain all `.bclip` timeline markers (`AudioCue`, `PropAttach`, `Event`, `Hit`, `Parry`)
    /// fired during scene playback ticks.
    pub fn drain_bclip_markers(&mut self) -> Vec<FiredBclipMarker> {
        std::mem::take(&mut self.fired_bclip_markers)
    }

    /// Enable horizon-stabilized first-person camera tracking for `actor`.
    pub fn enable_first_person(
        &mut self,
        actor: EntityHandle,
        config: FirstPersonStabilizerConfig,
    ) {
        self.first_person = Some(FirstPersonRunnerState {
            actor,
            stabilizer: FirstPersonStabilizer::new(config),
            free_look_yaw_deg: 0.0,
            free_look_pitch_deg: 0.0,
            last_output: None,
        });
    }

    /// Update clamped free-look `(yaw_deg, pitch_deg)` inputs for the active first-person stabilizer.
    pub fn set_first_person_free_look(&mut self, yaw_deg: f32, pitch_deg: f32) {
        if let Some(fp) = &mut self.first_person {
            fp.free_look_yaw_deg = yaw_deg;
            fp.free_look_pitch_deg = pitch_deg;
        }
    }

    /// Disable first-person camera stabilization and restore local head visibility cleanly.
    pub fn disable_first_person(&mut self, out_cmds: &mut Vec<SceneCommand>) {
        if let Some(fp) = self.first_person.take() {
            out_cmds.push(SceneCommand::SetFirstPersonHeadVisibility {
                actor: fp.actor,
                visible: true,
                near_clip_m: 0.15,
            });
        }
    }

    /// Return the most recently computed horizon-stabilized [`FirstPersonCameraOutput`].
    pub fn first_person_camera(&self) -> Option<FirstPersonCameraOutput> {
        self.first_person.as_ref().and_then(|fp| fp.last_output)
    }

    fn sync_snapshot_body_profiles(&mut self, snapshot: &ManifestSnapshot) {
        if snapshot.generation != self.synced_profile_gen {
            for bp in &snapshot.body_profiles {
                self.body_profiles.register_author_profile(bp.clone());
            }
            self.synced_profile_gen = snapshot.generation;
        }
    }

    fn resolve_scene_actor_profiles(
        body_profiles: &mut BodyProfileRegistry,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
    ) -> BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>> {
        let mut resolved = BTreeMap::new();
        for &actor_h in roles.values() {
            if let Some(actor_snap) = world.actors.iter().find(|a| a.handle == actor_h) {
                let key = actor_anatomy_key(actor_snap);
                let prof = body_profiles.resolve_for_actor(actor_h, key, actor_snap.skeleton, &[]);
                resolved.insert(actor_h, prof);
            }
        }
        resolved
    }

    /// Pause or resume all active scene timeline progression.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if !paused {
            self.step_once_requested = false;
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Advance active scene timelines by a single frame on the next tick even while paused.
    pub fn request_step_frame(&mut self) {
        if self.paused {
            self.step_once_requested = true;
        }
    }

    /// Configure global scene timeline playback rate multiplier (clamped to `[0.1, 4.0]`).
    pub fn set_playback_rate(&mut self, rate: f32) {
        if rate.is_finite() {
            self.playback_rate = rate.clamp(0.1, 4.0);
        }
    }

    pub fn playback_rate(&self) -> f32 {
        self.playback_rate
    }

    /// Update the non-linear phase-warping profile across every currently active scene.
    pub fn set_scene_phase_warp_all(&mut self, profile: PhaseWarpProfile) {
        for scene in self.active.values_mut() {
            scene.phase_warp_profile = profile;
        }
    }

    /// Inspect `(instance_id, current_node_id, normalized_phase)` for the primary active scene.
    pub fn primary_scene_timeline(&self) -> Option<(u64, String, f32)> {
        let (&id, scene) = self.active.iter().next()?;
        let dur = scene
            .snapshot
            .scenes
            .get(&scene.scene_hash)
            .and_then(|s| s.nodes.iter().find(|n| n.id == scene.current_node_id))
            .map(|n| n.duration_sec)
            .unwrap_or(0.0);
        let norm = if dur > 1e-6 {
            (scene.node_elapsed_sec / dur).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Some((id, scene.current_node_id.clone(), norm))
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

    /// Borrow the instance and its pinned manifest without cloning role bindings.
    pub fn active_scene(&self, id: SceneInstanceId) -> Option<&ActiveScene> {
        self.active.get(&id)
    }

    /// Wrist clamp and absolute elbow twist (degrees) of the player's emitted
    /// Stage 1 right-arm solution. This does not establish live application.
    pub fn solved_right_arm(
        &self,
        scene_id: SceneInstanceId,
        actor: EntityHandle,
        tick: u64,
    ) -> Option<(bool, f32)> {
        let (stamp, player, clamped, twist) = self.active.get(&scene_id)?.player_arm_solve?;
        (actor == player && tick == stamp).then_some((clamped, twist))
    }

    /// Same-tick solver output for either hand of any participant. Never
    /// substitute a different actor, a previous generation or a stale solve.
    pub fn arm_diagnostic(
        &self, scene_id: SceneInstanceId, actor: EntityHandle, tick: u64, left: bool,
    ) -> Option<backlot_bridge::pose_capture::ArmDiagnostic> {
        self.active.get(&scene_id)?.arm_diagnostics.iter()
            .find(|row| row.tick == tick && row.actor == actor)
            .and_then(|row| row.arms[usize::from(!left)])
    }

    /// None means no data for this scene/actor/tick. False means no positional goal.
    pub fn arm_requested(
        &self, scene_id: SceneInstanceId, actor: EntityHandle, tick: u64, left: bool,
    ) -> Option<bool> {
        self.active.get(&scene_id)?.arm_diagnostics.iter()
            .find(|row| row.tick == tick && row.actor == actor)
            .map(|row| row.requested[usize::from(!left)])
    }

    /// Lookup by anchor index so contacts sharing a target name cannot alias.
    pub fn solved_prop_contact(
        &self,
        id: SceneInstanceId,
        anchor_index: usize,
        socket: &str,
    ) -> Option<SolvedPropContact> {
        let scene = self.active.get(&id)?;
        let selected = scene.corridor_selected_targets.get(&anchor_index)?;
        selected.solved.filter(|_| selected.name == socket)
    }

    pub fn current_node_id(&self, id: SceneInstanceId) -> Option<&str> {
        self.active.get(&id).map(|s| s.current_node_id.as_str())
    }

    #[cfg(any(test, feature = "mock"))]
    pub(crate) fn sampled_clip_time(&self, id: SceneInstanceId, actor: EntityHandle, hash: InternedId) -> Option<f32> {
        self.active.get(&id)?.prev_bclip_times.get(&(actor, hash)).copied()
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

    /// Includes preview and shared-origin scenes, which intentionally skip native snapshots.
    pub fn preserves_appearance(&self, actor: EntityHandle) -> bool {
        self.active.values().any(|scene| {
            scene.preserve_appearance && scene.role_bindings.values().any(|&h| h == actor)
        })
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
        let scene = self.active.get(&scene_id)?;
        if let Some(exact) = scene.corridor_telemetry.get(socket_id) {
            return Some(exact.clone());
        }
        scene
            .corridor_telemetry
            .iter()
            .find_map(|(k, v)| {
                k.rsplit_once(':')
                    .is_some_and(|(_, bare)| bare == socket_id)
                    .then(|| v.clone())
            })
    }

    /// Look up corridor telemetry for a specific `(source_actor, target_actor, socket_id)` triple
    /// in N-actor scenes where multiple receivers share the same socket name.
    pub fn corridor_telemetry_for_pair(
        &self,
        scene_id: SceneInstanceId,
        source_actor: EntityHandle,
        target_actor: EntityHandle,
        socket_id: &str,
    ) -> Option<CorridorContactTelemetry> {
        self.active
            .get(&scene_id)?
            .corridor_pair_telemetry
            .get(&(source_actor, target_actor, socket_id.to_string()))
            .cloned()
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

    /// Return the currently arbitrated target socket/bone name for corridor anchor index
    /// `anchor_idx` on `scene_id` (populated when `candidate_target_bones` or a corridor is active).
    pub fn corridor_selected_target(
        &self,
        scene_id: SceneInstanceId,
        anchor_idx: usize,
    ) -> Option<String> {
        self.active
            .get(&scene_id)
            .and_then(|s| s.corridor_selected_targets.get(&anchor_idx))
            .map(|selection| selection.name.clone())
    }

    /// Held-probe grasp plans (and their measured hand-to-entry clearance) for every corridor
    /// contact engaged on `scene_id` so far.
    pub fn probe_grip_clearances(
        &self,
        scene_id: SceneInstanceId,
    ) -> Vec<(ProbeGripKey, ProbeGripClearance)> {
        self.active
            .get(&scene_id)
            .map(|s| s.probe_grip_plans.iter().map(|(k, v)| (*k, *v)).collect())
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
        let Some(scene) = self.active.get(&id) else {
            return false;
        };
        let snapshot_for_sync = Arc::clone(&scene.snapshot);
        self.sync_snapshot_body_profiles(&snapshot_for_sync);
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
        if spec.shared_origin() && !scene.ensure_shared_pair(clips, spec, next_node) {
            return false;
        }

        // Zero any active IK pins, grounding foot pins, pelvis offsets, and `.bclip` streams from the previous node.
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
        for (&(actor, _), &limb) in &scene.grounding_foot_pins {
            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                actor,
                limb,
                target_world: [0.0, 0.0, 0.0],
                pole_world: [0.0, 0.0, 0.0],
                weight: 0.0,
            });
        }
        scene.grounding_foot_pins.clear();
        for (&(actor, _), &limb) in &scene.spatial_graph_hand_pins {
            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                actor,
                limb,
                target_world: [0.0, 0.0, 0.0],
                pole_world: [0.0, 0.0, 0.0],
                weight: 0.0,
            });
        }
        scene.spatial_graph_hand_pins.clear();

        // Pelvis offsets, effectors, the pre-expression IK layer and corridor layers are left live:
        // the re-emission below plus `reconcile_active_effectors` clears only what the target
        // node drops, so persisting contacts never see a zero-weight write.
        let active_bclips = std::mem::take(&mut scene.active_bclips);
        for (actor, clip_hash, bone_mask) in active_bclips {
            if (clip_hash == PRE_EXPR_IK_CLIP_HASH && bone_mask == PRE_EXPR_IK_MASK_HASH)
                || scene
                    .active_corridor_layers
                    .contains(&(actor, clip_hash, bone_mask))
            {
                scene.active_bclips.push((actor, clip_hash, bone_mask));
                continue;
            }
            out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                additive: false,
                weight: 0.0,
                overrides: Vec::new(),
            });
        }
        scene.prev_bclip_times.clear();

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

        let actor_profiles = Self::resolve_scene_actor_profiles(
            &mut self.body_profiles,
            &scene.role_bindings,
            world,
        );

        scene.active_override_id = next_ov.map(|o| o.id.clone());
        Self::emit_node_start(
            spec,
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
            let has_outgoing_edge = spec.edges.iter().any(|e| e.from == next_node.id);
            Self::emit_node_bclip_overrides(
                id,
                next_node,
                next_ov,
                &snapshot,
                pack_id,
                scene.node_elapsed_sec,
                0.0,
                world.delta_sec,
                has_outgoing_edge,
                &scene.role_bindings,
                &actor_profiles,
                world,
                clip_lib,
                scene.shared_pair.as_ref(),
                &mut scene.paired_fit,
                &mut scene.active_bclips,
                &mut scene.attached_props,
                &mut scene.prev_bclip_times,
                &mut self.fired_bclip_markers,
                &mut scene.inertializers,
                &mut scene.prev_bclip_poses,
                &mut scene.last_emitted_bclips,
                &mut scene.outgoing_bclip_crossfade,
                scene.phase_warp_profile,
                scene.intensity,
                out_cmds,
            );
        }
        let contact_rules =
            resolve_node_contact_rules(next_node, &scene.snapshot.contact_profiles, pack_id);
        let no_warp_protected = BTreeSet::new();
        let scene_enter_cmds_start = out_cmds.len();
        Self::emit_node_pelvis_offsets(
            spec,
            next_node,
            pack_id.unwrap_or(""),
            &scene.snapshot,
            &contact_rules,
            start_elapsed,
            0.0,
            &scene.role_bindings,
            &actor_profiles,
            &scene.actor_garments,
            world,
            &no_warp_protected,
            &mut scene.active_pelvis_offsets,
            &mut scene.last_emitted_pelvis_offsets,
            out_cmds,
        );
        Self::emit_node_ik_pins(
            next_node,
            pack_id.unwrap_or(""),
            &scene.snapshot,
            &contact_rules,
            scene.scene_hash,
            scene.anchor_id,
            start_elapsed,
            &scene.role_bindings,
            &actor_profiles,
            &scene.actor_garments,
            &scene.active_garment_refit,
            self.local_sdfs.as_deref(),
            &self.body_swap_planner,
            world,
            nudges,
            &mut self.active_deform_buffer,
            &mut scene.active_bclips,
            &mut scene.contact_friction_states,
            None,
            &mut scene.active_ik_pins,
            out_cmds,
        );
        let mut tick_effectors: BTreeSet<(EntityHandle, u16)> = BTreeSet::new();
        Self::emit_node_effectors(
            &EffectorEmitCtx {
                spec,
                node: next_node,
                pack_id: pack_id.unwrap_or(""),
                snapshot: &scene.snapshot,
                anchor_id: scene.anchor_id,
                elapsed_sec: start_elapsed,
                roles: &scene.role_bindings,
                actor_profiles: &actor_profiles,
                actor_garments: &scene.actor_garments,
                world,
            },
            &mut tick_effectors,
            out_cmds,
        );
        scene.corridor_telemetry.clear();
        scene.corridor_pair_telemetry.clear();
        scene.corridor_owners.clear();
        scene.corridor_selected_targets.clear();
        Self::retain_persisting_corridor_state(scene, next_node);
        scene.spatial_graph_state.reset();
        Self::emit_node_corridors(
            spec,
            next_node,
            pack_id.unwrap_or(""),
            scene.node_total_elapsed_sec,
            scene.node_elapsed_sec,
            scene.pair_align_blend.is_some(),
            spec.approach.warp_duration_sec.unwrap_or(0.0),
            &scene.snapshot,
            &scene.role_bindings,
            &actor_profiles,
            &scene.actor_garments,
            &scene.active_garment_refit,
            self.local_sdfs.as_deref(),
            world,
            &self.body_swap_planner,
            &scene.active_ik_pins,
            &mut self.active_deform_buffer,
            &mut self.active_morph_weights,
            scene_enter_cmds_start,
            &mut scene.active_pelvis_offsets,
            &mut scene.last_emitted_pelvis_offsets,
            &mut scene.active_effectors,
            &mut tick_effectors,
            &mut scene.active_bclips,
            &mut scene.active_corridor_layers,
            &mut scene.spatial_graph_hand_pins,
            &mut scene.corridor_telemetry,
            &mut scene.corridor_pair_telemetry,
            &mut scene.corridor_owners,
            &mut scene.corridor_selected_targets,
            &mut scene.prev_corridor_depths,
            &mut scene.corridor_hysteresis,
            &mut scene.soft_tissue_state,
            &mut scene.contact_friction_states,
            &mut scene.com_pelvis_bias_xy,
            &mut scene.spatial_graph_state,
            scene.instance_id,
            &mut scene.seated_prop_offsets,
            &mut scene.probe_grip_plans,
            &scene.last_emitted_bclips,
            &scene.island_cache,
            None,
            out_cmds,
        );
        Self::reconcile_active_effectors(&mut scene.active_effectors, &tick_effectors, out_cmds);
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
        if spec.shared_origin() && !scene.ensure_shared_pair(clips, spec, next_node) {
            return Err("shared clip pair changed".to_owned());
        }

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
            .map(|scene| collect_actor_tracked_velocities(&scene.inertializers, actor))
            .unwrap_or_default()
    }

    /// Return the latest accumulated exertion/contact thermal flush & moisture sample for `actor`.
    pub fn actor_material_feedback(
        &self,
        instance_id: SceneInstanceId,
        actor: EntityHandle,
    ) -> Option<ActorMaterialFeedbackSample> {
        self.active
            .get(&instance_id)
            .and_then(|scene| scene.last_material_feedback.get(&actor).copied())
    }

    /// Activate or update a physics-coupled Direct Touch spring-grab target on `(actor, bone_id)`.
    pub fn set_direct_touch_grab(
        &mut self,
        scene_id: SceneInstanceId,
        actor: EntityHandle,
        bone_id: u16,
        target_world: [f32; 3],
        stiffness_scale: f32,
    ) -> bool {
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        scene
            .direct_touch
            .set_grab(actor, bone_id, Vec3::from_array(target_world), stiffness_scale);
        true
    }

    /// Release an active Direct Touch grab handle so it damps smoothly back to rest pose.
    pub fn release_direct_touch_grab(
        &mut self,
        scene_id: SceneInstanceId,
        actor: EntityHandle,
        bone_id: u16,
    ) -> bool {
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        scene.direct_touch.release_grab(actor, bone_id)
    }

    /// Inject a one-shot linear impulse (`N*s`) into `(actor, bone_id)` via the Direct Touch admittance solver.
    pub fn inject_direct_touch_impulse(
        &mut self,
        scene_id: SceneInstanceId,
        actor: EntityHandle,
        bone_id: u16,
        impulse_ns: [f32; 3],
    ) -> bool {
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        scene
            .direct_touch
            .inject_impulse(actor, bone_id, Vec3::from_array(impulse_ns))
    }

    /// Add or update an XPBD distance tether constraint for `scene_id`.
    pub fn upsert_xpbd_tether(
        &mut self,
        scene_id: SceneInstanceId,
        tether: XpbdTetherConstraint,
    ) -> bool {
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        if let Some(existing) = scene.xpbd_tethers.iter_mut().find(|t| t.id == tether.id) {
            *existing = tether;
        } else {
            scene.xpbd_tethers.push(tether);
        }
        true
    }

    /// Remove an active XPBD tether constraint by `tether_id`.
    pub fn remove_xpbd_tether(&mut self, scene_id: SceneInstanceId, tether_id: u64) -> bool {
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        let before = scene.xpbd_tethers.len();
        scene.xpbd_tethers.retain(|t| t.id != tether_id);
        scene.xpbd_tethers.len() != before
    }

    /// Return the latest solved telemetry for all XPBD tethers in `scene_id`.
    pub fn tether_telemetry(&self, scene_id: SceneInstanceId) -> &[TetherSolveTelemetry] {
        self.active
            .get(&scene_id)
            .map(|scene| scene.last_tether_telemetry.as_slice())
            .unwrap_or(&[])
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
            let rate_range = scene
                .snapshot
                .scenes
                .get(&scene.scene_hash)
                .and_then(|spec| {
                    spec.nodes
                        .iter()
                        .find(|n| n.id == scene.current_node_id)
                        .and_then(|n| n.intensity_rate_range)
                        .or(spec.intensity_rate_range)
                })
                .unwrap_or(DEFAULT_INTENSITY_RATE_RANGE);
            let rate_scale = intensity_rate_scale_for_range(clamped, rate_range);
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
        self.start_scene_internal(manager, scene_hash, role_bindings, anchor_id, false, out_cmds)
    }

    /// F4 previews never take ownership of an actor's outfit, even during startup.
    pub fn start_preview(
        &mut self,
        manager: &mut ManifestManager,
        scene_hash: InternedId,
        role_bindings: BTreeMap<String, EntityHandle>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Option<SceneInstanceId> {
        self.start_scene_internal(manager, scene_hash, role_bindings, None, true, out_cmds)
    }

    /// Start only the generation checked before the preview acquired its leases.
    pub fn start_shared_preview(
        &mut self,
        manager: &mut ManifestManager,
        prepared: SharedPreview,
        role_bindings: BTreeMap<String, EntityHandle>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Option<SceneInstanceId> {
        if !Arc::ptr_eq(&manager.current(), &prepared.snapshot) {
            return None;
        }
        // The sweep is symmetric, and role declarations can be in either order.
        if role_bindings.values().any(|h| !prepared.actors.contains(h)) {
            return None;
        }
        let id = self.start_preview(manager, prepared.scene, role_bindings, out_cmds)?;
        self.active.get_mut(&id)?.shared_pair = Some(prepared.pair);
        Some(id)
    }

    fn start_scene_internal(
        &mut self,
        manager: &mut ManifestManager,
        scene_hash: InternedId,
        role_bindings: BTreeMap<String, EntityHandle>,
        anchor_id: Option<u64>,
        preview: bool,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Option<SceneInstanceId> {
        if self.active.len() >= self.max_concurrent {
            return None;
        }
        let snapshot = manager.current();
        let spec = snapshot.scenes.get(&scene_hash)?;
        self.admission.scene(&snapshot, scene_hash, role_bindings.values().copied()).ok()?;
        let admitted_cast = self.admission.pin(&snapshot, scene_hash, role_bindings.values().copied())?;
        let _entry = spec.nodes.iter().find(|n| n.id == spec.entry_node)?;

        if spec.shared_origin()
            && (!spec.valid_shared_origin_pair()
                || anchor_id.is_some()
                || role_bindings.len() != 2
                || role_bindings.values().any(|h| !h.is_valid())
                || role_bindings.values().next() == role_bindings.values().next_back())
        {
            return None;
        }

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
        self.cancel_fading_releases_for_actors(&actors, out_cmds);
        // Restoring an untouched shop snapshot can invalidate the fitted rig.
        let preserve_appearance = preview || spec.shared_origin();
        for &actor in &actors {
            if !preserve_appearance {
                out_cmds.push(SceneCommand::SnapshotActorAppearance {
                    actor,
                    scene: instance_id,
                });
            }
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
                admitted_cast,
                preserve_appearance,
                instance_id,
                scene_hash,
                snapshot,
                phase: ScenePhase::PendingEntry,
                current_node_id: entry_node_id,
                node_elapsed_sec: 0.0,
                node_total_elapsed_sec: 0.0,
                intensity: 0.5,
                arm_diagnostics: Vec::with_capacity(role_bindings.len()),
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
                pair_align_blend: None,
                paired_fit: None,
                shared_pair: None,
                shared_origin_exit: None,
                corridor_telemetry: BTreeMap::new(),
                corridor_pair_telemetry: BTreeMap::new(),
                corridor_owners: BTreeMap::new(),
                corridor_selected_targets: BTreeMap::new(),
                active_corridor_layers: BTreeSet::new(),
                prev_corridor_depths: BTreeMap::new(),
                phase_warp_profile: PhaseWarpProfile::Linear,
                spring_bone_scale: 1.0,
                actor_garments: BTreeMap::new(),
                pose_scratch: PoseEvalScratch::default(),
                driver_runtime: ContactDriverRuntime::new(),
                spring_runtimes: BTreeMap::new(),
                breathing_states: BTreeMap::new(),
                original_worn_garments: BTreeMap::new(),
                active_garment_variants: BTreeMap::new(),
                active_garment_refit: BTreeMap::new(),
                last_composite_wearables: BTreeMap::new(),
                corridor_hysteresis: BTreeMap::new(),
                staged_surface_height_m: 0.0,
                soft_tissue_state: AnatomicalSoftTissueState::new(),
                micro_life_states: BTreeMap::new(),
                contact_friction_states: BTreeMap::new(),
                com_pelvis_bias_xy: BTreeMap::new(),
                seated_prop_offsets: BTreeMap::new(),
                probe_grip_plans: BTreeMap::new(),
                leases: EntityLeaseRegistry::new(),
                prev_bclip_times: BTreeMap::new(),
                grounding_states: BTreeMap::new(),
                grounding_foot_pins: BTreeMap::new(),
                prev_actor_roots: BTreeMap::new(),
                ped_ik_control_actors: BTreeSet::new(),
                prev_anchor_parent_tf: None,
                prev_pair_penetrations: BTreeMap::new(),
                active_driver_expressions: BTreeMap::new(),
                last_emitted_bclips: BTreeMap::new(),
                outgoing_bclip_crossfade: None,
                last_emitted_ik_overrides: BTreeMap::new(),
                player_arm_solve: None,
                last_emitted_foot_pins: BTreeMap::new(),
                last_emitted_pelvis_offsets: BTreeMap::new(),
                active_auto_transition: None,
                material_feedback_states: BTreeMap::new(),
                last_material_feedback: BTreeMap::new(),
                direct_touch: DirectTouchAdmittanceSolver::new(),
                xpbd_tethers: Vec::new(),
                last_tether_telemetry: Vec::new(),
                last_micro_intent_sig: None,
                spatial_graph_state: SpatialGraphSceneState::default(),
                spatial_graph_hand_pins: BTreeMap::new(),
                kinematic_shell_actors: BTreeSet::new(),
                actor_health_watermarks: BTreeMap::new(),
                staged_ignore_entity: None,
                extracted_scenario_actors: BTreeSet::new(),
                staged_open_island_center: None,
                staged_open_island_relocate: false,
                pair_align_extended: None,
                stage_replans: 0,
                island_cache: IslandTemporalCache::default(),
            },
        );

        Some(instance_id)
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
            target: targ_h,
            init_pos: init_a.root.position,
            init_skel: init_a.skeleton,
            targ_pos: targ_a.root.position,
            targ_skel: targ_a.skeleton,
        })
    }

    /// `true` when `h` is the player ped (`WorldSnapshot::player_handle` or `IS_PLAYER`).
    fn actor_is_player(world: &WorldSnapshot, h: EntityHandle) -> bool {
        h.is_valid()
            && (h == world.player_handle
                || world
                    .actors
                    .iter()
                    .any(|a| a.handle == h && a.flags.contains(ActorStateFlags::IS_PLAYER)))
    }

    /// Whether an open-island relocate may task this scene's actors to walk.
    ///
    /// - More than two bound roles: never. A relocate walks only the pair and the align blend
    ///   would then slide every other role by the whole relocate distance.
    /// - The partner (`roles[1]`) is the player: never; the mover is staged beside the player
    ///   where they stand (729b764 only ever tasked a player partner through a relocate).
    /// - The walker (`roles[0]`, or the solo actor) is the player: only for a Stage-1 relocate
    ///   whose island lies beyond 729b764's 1.20 m threshold from the actors' current midpoint
    ///   (`base_shift_m`); Stage-2 re-plans (`None`) never task the player.
    fn relocate_permitted(
        spec: &SceneSpec,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        base_shift_m: Option<f32>,
    ) -> bool {
        if roles.len() > 2 {
            return false;
        }
        let bound = |idx: usize| {
            spec.roles
                .get(idx)
                .and_then(|r| roles.get(&r.slot))
                .copied()
                .unwrap_or(EntityHandle::INVALID)
        };
        let (walker, partner) = (bound(0), bound(1));
        if Self::actor_is_player(world, partner) {
            return false;
        }
        if Self::actor_is_player(world, walker) {
            return base_shift_m.is_some_and(|s| s > PLAYER_RELOCATE_MIN_SHIFT_M);
        }
        true
    }

    /// Unit walk axis (mover -> partner) that ends the approach on the partner's contour line
    /// when the ground under the partner is steeper than the paired-slope contour threshold.
    /// Of the two contour directions the one closer to the current approach is used, so the
    /// mover stays on its own side of the partner. `None` on gentler ground.
    fn contour_walk_axis(pair: &ApproachPair, world: &WorldSnapshot) -> Option<(f32, f32)> {
        let normal = world
            .world_perception
            .terrain_for(pair.target)
            .map(|t| t.avg_normal)
            .or_else(|| {
                world
                    .actors
                    .iter()
                    .find(|a| a.handle == pair.target)
                    .map(|a| a.ground_normal)
            })?;
        let n = Vec3::from_array(normal);
        if !n.is_finite() || n.z <= 1e-3 {
            return None;
        }
        if slope_deg_from_normal(normal) <= PAIRED_SLOPE_CONTOUR_THRESHOLD_DEG {
            return None;
        }
        let grad = Vec2::new(-n.x, -n.y).try_normalize()?;
        let contour = Vec2::new(-grad.y, grad.x);
        let (ux, uy, _) = pair.approach_dir();
        let c = if contour.dot(Vec2::new(ux, uy)) >= 0.0 {
            contour
        } else {
            -contour
        };
        Some((c.x, c.y))
    }

    fn stage_capture_radius(scene: &ActiveScene, spec: &SceneSpec, pair: &ApproachPair) -> f32 {
        let radius = compute_pair_capture_radius_m(spec, pair.init_skel, pair.targ_skel);
        if let Some(pair) = &scene.shared_pair {
            let [a, b] = pair.references;
            // Reserve the walk's stopping tolerance on both sides of its destination.
            if spec.approach.capture_radius_m.is_none() {
                return radius.max(a.xy.distance(b.xy) + 2.0 * APPROACH_ARRIVE_TOLERANCE_M).min(2.0);
            }
        }
        radius
    }

    /// Pair separation Stage 2 will actually stage `pair` at: the face-to-face align blend places
    /// the pair at the pack's own separation, while the plain Stage-2 warp only bridges inside
    /// the capture radius. Stage 1 walks to this distance, so nothing is left for a frozen actor
    /// to glide across. Resolve once per approach (it allocates), never per tick.
    fn resolve_stage_pair_separation_m(
        scene: &ActiveScene,
        spec: &SceneSpec,
        pair: &ApproachPair,
        capture_radius_m: f32,
    ) -> f32 {
        let pack_id = scene
            .snapshot
            .scene_packs
            .get(&scene.scene_hash)
            .map(String::as_str)
            .unwrap_or("");
        let normal = resolve_desired_pair_separation_m(
            spec,
            &scene.snapshot,
            pack_id,
            pair.init_skel,
            pair.targ_skel,
            capture_radius_m,
            APPROACH_STOP_RADIUS_M,
            !spec.approach.pair_align_facing,
        );
        // Keep at least the normal approach clearance for closer authored pairs.
        scene.shared_pair.as_ref().map_or(normal, |pair| {
            let [a, b] = pair.references;
            normal.max(a.xy.distance(b.xy) + APPROACH_ARRIVE_TOLERANCE_M)
        })
    }

    /// Pair distance band `[min, max]` inside which a Stage-1 approach has arrived.
    ///
    /// - `contextual`: the pair is staged relative to matched furniture, not at `stage_sep_m`
    ///   from the partner, so the capture radius remains the arrival test.
    /// - `walking`: a walk was commanded and ends within [`APPROACH_ARRIVE_TOLERANCE_M`] of the
    ///   stage separation; otherwise the pair already stood inside the no-walk gate (which, for
    ///   scenes without the face-to-face align blend, is the capture radius alone).
    fn approach_arrive_band_m(
        spec: &SceneSpec,
        capture_radius_m: f32,
        stage_sep_m: f32,
        contextual: bool,
        walking: bool,
    ) -> [f32; 2] {
        let capture_max = capture_radius_m + 0.02;
        if contextual || (!walking && !spec.approach.pair_align_facing) {
            return [0.0, capture_max];
        }
        let tolerance = if walking {
            APPROACH_ARRIVE_TOLERANCE_M
        } else {
            APPROACH_NO_WALK_RESIDUAL_M
        };
        let mut max = stage_sep_m + tolerance;
        let mut min = (stage_sep_m - tolerance).max(0.0);
        if !spec.approach.pair_align_facing {
            // The plain Stage-2 warp bridges anything inside the capture radius with the mover
            // alone, so only a walk that stops short is not yet arrived.
            max = max.min(capture_max);
            min = 0.0;
        } else if !walking {
            max = max.min(capture_max);
        }
        [min, max]
    }

    /// Task both actors of `pair` to walk to their slots either side of an open-island centre and
    /// return the Stage-1 phase tracking that walk. Each actor keeps the side of the island it is
    /// already on (slots lie along the current approach direction), so the two never cross.
    fn begin_island_relocate(
        spec: &SceneSpec,
        pair: &ApproachPair,
        capture_radius_m: f32,
        stage_sep_m: f32,
        island_c: [f32; 3],
        island_yaw: f32,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> ScenePhase {
        let dx = pair.targ_pos[0] - pair.init_pos[0];
        let dy = pair.targ_pos[1] - pair.init_pos[1];
        let dist = dx.hypot(dy);
        let (ux, uy) = if dist > 1e-4 {
            (dx / dist, dy / dist)
        } else {
            let fwd = Quat::from_rotation_z(island_yaw) * Vec3::NEG_Y;
            let l = fwd.x.hypot(fwd.y);
            if l > 1e-4 {
                (fwd.x / l, fwd.y / l)
            } else {
                (0.0, -1.0)
            }
        };
        let half = 0.5 * stage_sep_m;
        let init_slot = [island_c[0] - ux * half, island_c[1] - uy * half, island_c[2]];
        let targ_slot = [island_c[0] + ux * half, island_c[1] + uy * half, island_c[2]];
        // Canonical `-Y` forward heading: `Quat::from_rotation_z(theta) * (0, -1, 0) = (sin(theta), -cos(theta), 0)`.
        let heading_rad = ux.atan2(-uy);
        let speed_mps = spec.approach.move_speed.speed_mps();
        out_cmds.push(SceneCommand::NavigateToAnchor {
            actor: pair.mover,
            target_world: init_slot,
            heading_rad,
            stop_radius_m: APPROACH_STOP_RADIUS_M,
            speed_mps,
        });
        let mut path_len_m =
            (init_slot[0] - pair.init_pos[0]).hypot(init_slot[1] - pair.init_pos[1]);
        let mut tasked_partner = EntityHandle::INVALID;
        if pair.target != pair.mover && pair.target.is_valid() {
            out_cmds.push(SceneCommand::NavigateToAnchor {
                actor: pair.target,
                target_world: targ_slot,
                heading_rad: heading_rad + std::f32::consts::PI,
                stop_radius_m: APPROACH_STOP_RADIUS_M,
                speed_mps,
            });
            tasked_partner = pair.target;
            path_len_m = path_len_m
                .max((targ_slot[0] - pair.targ_pos[0]).hypot(targ_slot[1] - pair.targ_pos[1]));
        }
        let mut phase = ScenePhase::approaching(
            spec,
            pair.mover,
            tasked_partner,
            path_len_m,
            capture_radius_m,
            dist,
            init_slot,
            stage_sep_m,
            Self::approach_arrive_band_m(spec, capture_radius_m, stage_sep_m, false, true),
            [pair.init_pos[0], pair.init_pos[1]],
            [ux, uy],
        );
        if let ScenePhase::Approaching {
            partner_slot,
            partner_start_xy,
            ..
        } = &mut phase
        {
            *partner_slot = targ_slot;
            *partner_start_xy = [pair.targ_pos[0], pair.targ_pos[1]];
        }
        phase
    }

    /// Stage-2 entry gate. Enters `Playing` unless the placement the align step would blend into
    /// (partner where it stands, mover at the stage separation) overlaps a perceived non-ped
    /// obstacle and a re-plan is possible: then nothing is locked or blended and the pair walks
    /// to an open island around where it currently stands (at most [`MAX_STAGE_REPLANS`] times
    /// per scene). When no re-plan is possible (budget spent, relocate not permitted, planner
    /// declined, or no island meaningfully away from here) the scene starts on that placement,
    /// as 729b764 did; it never fails to start because of the verdict.
    #[allow(clippy::too_many_arguments)]
    fn try_enter_playing(
        scene: &mut ActiveScene,
        spec: &SceneSpec,
        entry_node: &NodeSpec,
        world: &WorldSnapshot,
        ctx: &dyn ActorContextView,
        clips: Option<&BclipLibrary>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> StageEntry {
        if spec.shared_origin() && !scene.ensure_shared_pair(clips, spec, entry_node) {
            return StageEntry::Rejected;
        }
        let plan = Self::plan_pair_align(scene, spec, world);
        if spec.shared_origin() {
            let Some(pair) = Self::resolve_approach_pair(spec, &scene.role_bindings, world) else {
                return StageEntry::Rejected;
            };
            let minimum = 0.40 + compute_pair_torso_separation_delta_m(pair.init_skel, pair.targ_skel).max(0.0);
            if plan.as_ref().is_none_or(|p| xy_distance_m(p.init_start_pos, p.targ_start_pos) < minimum) {
                return StageEntry::Rejected;
            }
        }
        let obstructed = plan.is_some_and(|plan| plan.obstructed);
        if obstructed && spec.shared_origin() {
            return StageEntry::Rejected;
        }
        if obstructed && scene.stage_replans < MAX_STAGE_REPLANS {
            if let Some(phase) = Self::plan_stage_replan(scene, spec, world, out_cmds) {
                scene.stage_replans += 1;
                scene.phase = phase;
                return StageEntry::Replanned;
            }
        }
        Self::on_scene_enter_playing(scene, spec, entry_node, world, ctx, clips, out_cmds);
        StageEntry::Entered
    }

    /// Re-plan an obstructed Stage-2 placement onto an open island around the pair's current
    /// midpoint. Returns the Stage-1 phase walking there, or `None` (nothing emitted) when no
    /// relocate is possible.
    fn plan_stage_replan(
        scene: &mut ActiveScene,
        spec: &SceneSpec,
        world: &WorldSnapshot,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Option<ScenePhase> {
        if !Self::relocate_permitted(spec, &scene.role_bindings, world, None) {
            return None;
        }
        let pair = Self::resolve_approach_pair(spec, &scene.role_bindings, world)?;
        let capture_radius_m = Self::stage_capture_radius(scene, spec, &pair);
        let stage_sep_m =
            Self::resolve_stage_pair_separation_m(scene, spec, &pair, capture_radius_m);
        let bound_actors: Vec<EntityHandle> = scene.role_bindings.values().copied().collect();
        // The island must hold both actor cylinders, not just the midpoint.
        let staging_cfg = OpenWorldStagingConfig {
            min_clearance_m: OPEN_ISLAND_MIN_CLEARANCE_M
                .max(0.5 * stage_sep_m + STAGED_PAIR_ACTOR_RADIUS_M + 0.05),
            max_slope_deg: spec.approach.max_slope_deg,
            ..OpenWorldStagingConfig::default()
        };
        let current_mid = Vec3::new(
            0.5 * (pair.init_pos[0] + pair.targ_pos[0]),
            0.5 * (pair.init_pos[1] + pair.targ_pos[1]),
            0.5 * (pair.init_pos[2] + pair.targ_pos[2]),
        );
        // Open ground only: the furniture match already failed to anchor this placement.
        let decision =
            plan_open_world_staging_at(&[], &bound_actors, world, &staging_cfg, Some(current_mid));
        let OpenWorldStagingDecision::OpenIsland {
            center, yaw_rad, ..
        } = decision
        else {
            return None;
        };
        let shift = (center[0] - current_mid.x).hypot(center[1] - current_mid.y);
        if shift <= OPEN_ISLAND_RELOCATE_MIN_SHIFT_M {
            // The planner has nowhere better than the spot just judged obstructed.
            return None;
        }
        scene.staged_open_island_center = Some(center);
        scene.staged_open_island_relocate = true;
        Some(Self::begin_island_relocate(
            spec,
            &pair,
            capture_radius_m,
            stage_sep_m,
            center,
            yaw_rad,
            out_cmds,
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
        self.tick_with_ground_probes(world, manager, ctx, nudges, clips, None, out_cmds);
    }

    /// Advance all active scenes synchronously with optional alignment nudges, `.bclip` library,
    /// and per-actor dual heel+ball ground probes (`[L_heel, L_ball, R_heel, R_ball]`) for
    /// Level 0 moving-platform-safe grounding.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_with_ground_probes(
        &mut self,
        world: &WorldSnapshot,
        manager: &mut ManifestManager,
        ctx: &dyn ActorContextView,
        nudges: Option<&AlignmentNudgeStore>,
        clips: Option<&BclipLibrary>,
        ground_probes: Option<&BTreeMap<EntityHandle, [Option<WorldProbeHit>; 4]>>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        self.tick_with_ground_probes_and_micro_hooks(
            world,
            manager,
            ctx,
            nudges,
            clips,
            ground_probes,
            None,
            out_cmds,
        );
    }

    /// Advance all active scenes synchronously with optional ground probes and zero-allocation
    /// companion body-framework two-phase micro-solver hooks (C-ABI v0.12).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_with_ground_probes_and_micro_hooks(
        &mut self,
        world: &WorldSnapshot,
        manager: &mut ManifestManager,
        ctx: &dyn ActorContextView,
        nudges: Option<&AlignmentNudgeStore>,
        clips: Option<&BclipLibrary>,
        ground_probes: Option<&BTreeMap<EntityHandle, [Option<WorldProbeHit>; 4]>>,
        micro_hooks: Option<&dyn MicroSolveHooks>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let effective_delta_sec = if self.paused {
            if self.step_once_requested {
                self.step_once_requested = false;
                world.delta_sec * self.playback_rate
            } else {
                0.0
            }
        } else {
            world.delta_sec * self.playback_rate
        };
        // Reset per-tick Tier 2 deformation field buffer and custom morph weights before advancing scenes.
        self.active_deform_buffer.clear_for_tick(world.tick);
        self.active_morph_weights.clear();
        // Advance detached post-scene engine blend-outs before ticking active scenes so
        // stopped scenes smoothly melt back into the native engine animation graph even when
        // `self.active` is empty.
        self.tick_fading_releases(effective_delta_sec, world, out_cmds);
        let mut finished: Vec<(SceneInstanceId, bool)> = Vec::new();
        let mut approach_failures: Vec<(SceneInstanceId, EntityHandle, u64)> = Vec::new();

        let current = manager.current();
        let active = &mut self.active;
        let body_profiles = &mut self.body_profiles;
        let synced_profile_gen = &mut self.synced_profile_gen;
        let active_deform_buffer = &mut self.active_deform_buffer;
        let active_morph_weights = &mut self.active_morph_weights;
        let body_swap_planner = &self.body_swap_planner;
        let foot_lock_cache = &mut self.foot_lock_cache;
        let fired_bclip_markers = &mut self.fired_bclip_markers;
        let local_sdfs = self.local_sdfs.as_deref();

        for (&id, scene) in active.iter_mut() {
            scene.paired_fit = None;
            scene.player_arm_solve = None;
            scene.arm_diagnostics.clear();
            if manager.is_generation_expired(scene.snapshot.generation)
                || !scene.admitted_cast.valid(&self.admission, &current, scene.scene_hash, world)
            {
                finished.push((id, true));
                continue;
            }
            let snapshot = Arc::clone(&scene.snapshot);
            if snapshot.generation != *synced_profile_gen {
                for bp in &snapshot.body_profiles {
                    body_profiles.register_author_profile(bp.clone());
                }
                *synced_profile_gen = snapshot.generation;
            }
            let Some(spec) = snapshot.scenes.get(&scene.scene_hash) else {
                finished.push((id, true));
                continue;
            };
            let Some(entry_node) = spec.nodes.iter().find(|n| n.id == spec.entry_node) else {
                finished.push((id, true));
                continue;
            };

            // Check both pack-scoped tracks before Stage 1 can task either actor. A
            // same-named global clip is not a substitute for one half of a reference pair.
            if spec.shared_origin() && !scene.ensure_shared_pair(clips, spec, entry_node) {
                finished.push((id, true));
                continue;
            }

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
            // Smart Interruptible Kinematic Lock (Epic #34 Phase 1A): if any bound actor takes
            // live combat/melee/fall damage (`health_norm` drops >= 2%), abort in 1 tick so the
            // Candidate B1 shell drops instantly for Euphoria / combat handoff.
            let mut any_actor_damaged = false;
            if !(world.tick == 0 && world.actors.is_empty()) && !spec.allow_combat_or_downed {
                for &h in scene.role_bindings.values() {
                    if let Some(a) = world.actors.iter().find(|a| a.handle == h) {
                        if a.health_norm.is_finite() {
                            let wm = scene
                                .actor_health_watermarks
                                .entry(h)
                                .or_insert(a.health_norm);
                            if a.health_norm > *wm {
                                *wm = a.health_norm;
                            } else if (*wm - a.health_norm) >= 0.02 {
                                any_actor_damaged = true;
                            }
                        }
                    }
                }
            }
            // Keep a small clearance reserve so a pedestrian approaching the exit
            // interrupts playback before the original ground poses become unusable.
            let lost_exit = scene.shared_origin_exit.is_some_and(|exit| {
                !exit.still_bound(world) || !exit.clear(world, 0.10)
            });
            if !actors_healthy || any_actor_damaged || lost_exit {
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
                    // Epic #34 Phase 1B: Contextual-First Open-World Staging & Clean Scenario Extraction.
                    // When the caller explicitly bound an `anchor_id` (e.g., moving vehicle/world anchor),
                    // honor that anchor directly and record its `parent_entity` as `staged_ignore_entity`.
                    let mut island_relocate_target: Option<([f32; 3], f32)> = None;
                    scene.staged_open_island_relocate = false;
                    // `true` when matched furniture (not the partner's position) defines where
                    // Stage 2 places the pair.
                    let mut contextual_staging = false;
                    // Resolve the approach pair, its capture radius and the separation Stage 2
                    // will stage it at once, before any walk is planned.
                    let approach = Self::resolve_approach_pair(spec, &scene.role_bindings, world)
                        .map(|pair| {
                            let capture_radius_m =
                                Self::stage_capture_radius(scene, spec, &pair);
                            let stage_sep_m = Self::resolve_stage_pair_separation_m(
                                scene,
                                spec,
                                &pair,
                                capture_radius_m,
                            );
                            (pair, capture_radius_m, stage_sep_m)
                        });
                    // On a slope the align step no longer rotates the pair onto the contour (it
                    // never moves the partner), so a planned walk is aimed at the partner's
                    // contour line instead.
                    let contour_axis = approach
                        .as_ref()
                        .filter(|(pair, cap_r, sep)| {
                            let dist = pair.approach_dir().2;
                            spec.approach.pair_align_facing
                                && (dist > cap_r + 0.02
                                    || (dist - sep).abs() > APPROACH_NO_WALK_RESIDUAL_M)
                        })
                        .and_then(|(pair, _, _)| Self::contour_walk_axis(pair, world));
                    if let Some(aid) = scene.anchor_id {
                        scene.staged_open_island_center = None;
                        scene.staged_ignore_entity = world
                            .anchors
                            .iter()
                            .find(|a| a.anchor_id == aid)
                            .and_then(|a| a.parent_entity);
                    } else if spec.shared_origin() {
                        // An imported pair owns a single, unobstructed approach segment.
                        // Never relocate either actor to an alternate staging island.
                        if approach.as_ref().is_none_or(|(pair, _, _)|
                            !shared_approach_clear(world, [pair.mover, pair.target]))
                        {
                            finished.push((id, true));
                            continue;
                        }
                    } else if !world.actors.is_empty() {
                        let bound_actors: Vec<EntityHandle> =
                            scene.role_bindings.values().copied().collect();
                        let staging_cfg = OpenWorldStagingConfig {
                            max_slope_deg: spec.approach.max_slope_deg,
                            ..OpenWorldStagingConfig::default()
                        };
                        // Plan around where the pair will stand after the walk (beside the
                        // stationary actor), not around the pre-approach midpoint.
                        let stage_origin = approach.as_ref().map(|(pair, _, sep)| {
                            let axis = contour_axis.unwrap_or_else(|| {
                                let (ux, uy, _) = pair.approach_dir();
                                (ux, uy)
                            });
                            pair.predicted_stage_midpoint(*sep, axis)
                        });
                        let decision = plan_open_world_staging_at(
                            &spec.allowed_anchors,
                            &bound_actors,
                            world,
                            &staging_cfg,
                            stage_origin,
                        );
                        match decision {
                            OpenWorldStagingDecision::Declined { .. } => {
                                // Blocked in clutter within 6.0 m with no contextual match: decline cleanly.
                                finished.push((id, true));
                                continue;
                            }
                            OpenWorldStagingDecision::ContextualInPlace {
                                affordance,
                                ignore_entity,
                                extractions,
                                ..
                            } => {
                                scene.staged_ignore_entity = ignore_entity;
                                scene.staged_surface_height_m = affordance.surface_height_m;
                                scene.staged_open_island_center = None;
                                contextual_staging = true;
                                let mut extracted_now = false;
                                for ext in extractions {
                                    if scene.extracted_scenario_actors.insert(ext.actor) {
                                        out_cmds.push(SceneCommand::ExtractFromScenario {
                                            actor: ext.actor,
                                            step_out_pos: ext.step_out_pos,
                                            heading_rad: ext.heading_rad,
                                        });
                                        extracted_now = true;
                                    }
                                }
                                if extracted_now {
                                    // Yield 1 tick so the game executes `CLEAR_PED_TASKS_IMMEDIATELY`
                                    // + step-out before Stage-1 approach or Stage-2 shell lock.
                                    scene.pending_inputs.clear();
                                    continue;
                                }
                            }
                            OpenWorldStagingDecision::OpenIsland {
                                center,
                                yaw_rad,
                                extractions,
                                ..
                            } => {
                                scene.staged_ignore_entity = None;
                                let mut extracted_now = false;
                                for ext in extractions {
                                    if scene.extracted_scenario_actors.insert(ext.actor) {
                                        out_cmds.push(SceneCommand::ExtractFromScenario {
                                            actor: ext.actor,
                                            step_out_pos: ext.step_out_pos,
                                            heading_rad: ext.heading_rad,
                                        });
                                        extracted_now = true;
                                    }
                                }
                                if extracted_now {
                                    scene.pending_inputs.clear();
                                    continue;
                                }
                                scene.staged_open_island_center = None;
                                if !world.world_perception.obstacles.is_empty() {
                                    // Reference point: where the pair would be staged without a
                                    // relocate (a solo actor is staged where it stands).
                                    let stage_ref = stage_origin.or_else(|| {
                                        let mut mid = Vec3::ZERO;
                                        let mut count = 0usize;
                                        for &h in &bound_actors {
                                            if let Some(a) =
                                                world.actors.iter().find(|a| a.handle == h)
                                            {
                                                mid += a.root.position_vec3();
                                                count += 1;
                                            }
                                        }
                                        (count > 0).then(|| mid / count as f32)
                                    });
                                    if let Some(mid) = stage_ref {
                                        let shift = (center[0] - mid.x).hypot(center[1] - mid.y);
                                        // Only non-ped clutter justifies walking the actors
                                        // somewhere else: a bystander walking past does not.
                                        let clutter_m = horizontal_clearance_filtered_m(
                                            mid,
                                            &world.world_perception.obstacles,
                                            |o: &WorldObstacle| {
                                                o.kind != ObstacleKind::Ped
                                                    && !o.entity.is_some_and(|e| {
                                                        bound_actors.contains(&e)
                                                    })
                                            },
                                        );
                                        // 729b764's shift metric (from where the actors stand
                                        // now) gates any relocate that would task the player.
                                        let mut now_mid = Vec3::ZERO;
                                        let mut now_count = 0usize;
                                        for &h in &bound_actors {
                                            if let Some(a) =
                                                world.actors.iter().find(|a| a.handle == h)
                                            {
                                                now_mid += a.root.position_vec3();
                                                now_count += 1;
                                            }
                                        }
                                        let base_shift = (now_count > 0).then(|| {
                                            let m = now_mid / now_count as f32;
                                            (center[0] - m.x).hypot(center[1] - m.y)
                                        });
                                        // One threshold: an island is only remembered when the
                                        // actors are also sent to walk there.
                                        if shift > OPEN_ISLAND_RELOCATE_MIN_SHIFT_M
                                            && clutter_m < staging_cfg.min_clearance_m
                                            && Self::relocate_permitted(
                                                spec,
                                                &scene.role_bindings,
                                                world,
                                                base_shift,
                                            )
                                        {
                                            scene.staged_open_island_center = Some(center);
                                            scene.staged_open_island_relocate = true;
                                            island_relocate_target = Some((center, yaw_rad));
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if let Some((pair, capture_radius_m, stage_sep_m)) = approach {
                        let mover = pair.mover;
                        let init_pos = pair.init_pos;
                        let targ_pos = pair.targ_pos;
                        let dx = targ_pos[0] - init_pos[0];
                        let dy = targ_pos[1] - init_pos[1];
                        let dz = targ_pos[2] - init_pos[2];
                        let dist = dx.hypot(dy);
                        // The capture radius only decides whether a walk is needed at all: the
                        // pair must also already stand at the stage separation, otherwise the
                        // gap would be closed by sliding a locked actor in the align blend. Scenes
                        // without the face-to-face align blend keep the capture-radius gate: their
                        // Stage-2 warp moves only the mover, inside the capture radius.
                        let no_walk_needed = dist <= capture_radius_m + 0.02
                            && (contextual_staging
                                || !spec.approach.pair_align_facing
                                || (dist - stage_sep_m).abs() <= APPROACH_NO_WALK_RESIDUAL_M);
                        let within_capture = no_walk_needed
                            && dz.abs() <= 1.5
                            && island_relocate_target.is_none();
                        if !within_capture || !dicts_ready {
                            if let Some((island_c, island_yaw)) = island_relocate_target {
                                scene.phase = Self::begin_island_relocate(
                                    spec,
                                    &pair,
                                    capture_radius_m,
                                    stage_sep_m,
                                    island_c,
                                    island_yaw,
                                    out_cmds,
                                );
                            } else {
                                // Furniture-anchored staging keeps the capture-capped walk.
                                let walk_sep_m = if contextual_staging {
                                    stage_sep_m
                                        .min((capture_radius_m - APPROACH_STOP_RADIUS_M).max(0.15))
                                } else {
                                    stage_sep_m
                                };
                                let mut nav_dest = init_pos;
                                let mut path_len_m = 0.0f32;
                                // Furniture places the pair itself; on open ground a steep
                                // partner contour fixes the axis the walk ends on.
                                let walk_axis = contour_axis.filter(|_| !contextual_staging);
                                if !within_capture {
                                    let (ux, uy) = walk_axis.unwrap_or_else(|| {
                                        let (ux, uy, _) = pair.approach_dir();
                                        (ux, uy)
                                    });
                                    let dest = [
                                        targ_pos[0] - ux * walk_sep_m,
                                        targ_pos[1] - uy * walk_sep_m,
                                        targ_pos[2],
                                    ];
                                    nav_dest = dest;
                                    path_len_m =
                                        (dest[0] - init_pos[0]).hypot(dest[1] - init_pos[1]);
                                    // Canonical `-Y` forward heading: `Quat::from_rotation_z(theta) * (0, -1, 0) = (sin(theta), -cos(theta), 0)`.
                                    let heading_rad = if walk_axis.is_some() {
                                        ux.atan2(-uy)
                                    } else if dist > 1e-4 {
                                        dx.atan2(-dy)
                                    } else {
                                        0.0
                                    };
                                    out_cmds.push(SceneCommand::NavigateToAnchor {
                                        actor: mover,
                                        target_world: dest,
                                        heading_rad,
                                        stop_radius_m: APPROACH_STOP_RADIUS_M,
                                        speed_mps: spec.approach.move_speed.speed_mps(),
                                    });
                                }
                                scene.phase = ScenePhase::approaching(
                                    spec,
                                    mover,
                                    EntityHandle::INVALID,
                                    path_len_m,
                                    capture_radius_m,
                                    dist,
                                    nav_dest,
                                    walk_sep_m,
                                    Self::approach_arrive_band_m(
                                        spec,
                                        capture_radius_m,
                                        walk_sep_m,
                                        contextual_staging,
                                        !within_capture,
                                    ),
                                    [init_pos[0], init_pos[1]],
                                    walk_axis
                                        .filter(|_| !within_capture)
                                        .map_or([0.0; 2], |(x, y)| [x, y]),
                                );
                            }
                            scene.pending_inputs.clear();
                            continue;
                        }
                    } else if let Some((island_c, island_yaw)) = island_relocate_target {
                        if let Some(&solo_h) = scene.role_bindings.values().next() {
                            out_cmds.push(SceneCommand::NavigateToAnchor {
                                actor: solo_h,
                                target_world: island_c,
                                heading_rad: island_yaw,
                                stop_radius_m: 0.20,
                                speed_mps: spec.approach.move_speed.speed_mps(),
                            });
                            let path_len_m = world
                                .actors
                                .iter()
                                .find(|a| a.handle == solo_h)
                                .map_or(2.0, |a| {
                                    (island_c[0] - a.root.position[0])
                                        .hypot(island_c[1] - a.root.position[1])
                                });
                            let solo_xy = world
                                .actors
                                .iter()
                                .find(|a| a.handle == solo_h)
                                .map_or([0.0; 2], |a| [a.root.position[0], a.root.position[1]]);
                            scene.phase = ScenePhase::approaching(
                                spec,
                                solo_h,
                                EntityHandle::INVALID,
                                path_len_m,
                                0.50,
                                2.0,
                                island_c,
                                0.0,
                                [0.0, 0.0],
                                solo_xy,
                                [0.0; 2],
                            );
                            scene.pending_inputs.clear();
                            continue;
                        }
                    } else if !dicts_ready {
                        scene.phase = ScenePhase::approaching(
                            spec,
                            EntityHandle::INVALID,
                            EntityHandle::INVALID,
                            0.0,
                            0.0,
                            0.0,
                            [0.0; 3],
                            0.0,
                            [0.0, 0.0],
                            [0.0; 2],
                            [0.0; 2],
                        );
                        scene.pending_inputs.clear();
                        continue;
                    }
                    match Self::try_enter_playing(
                        scene, spec, entry_node, world, ctx, clips, out_cmds,
                    ) {
                        StageEntry::Entered => {}
                        StageEntry::Rejected => {
                            finished.push((id, true));
                            continue;
                        }
                        StageEntry::Replanned => {
                            scene.pending_inputs.clear();
                            continue;
                        }
                    }
                }
                ScenePhase::Approaching {
                    mover,
                    elapsed_sec,
                    timeout_sec,
                    capture_radius_m,
                    initial_dist_m,
                    last_nav_dest,
                    repath_timer_sec,
                    settled_sec,
                    has_moved,
                    tasked_partner,
                    stage_sep_m,
                    arrive_band_m,
                    timeout_cap_sec,
                    best_remaining_m,
                    straight_reissued,
                    mover_start_xy,
                    walk_axis,
                    partner_slot,
                    partner_start_xy,
                    partner_reissues,
                } => {
                    *elapsed_sec += effective_delta_sec;
                    *repath_timer_sec += effective_delta_sec;
                    let mover_h = *mover;
                    let cap_r = *capture_radius_m;

                    if !slope_ok {
                        finished.push((id, true));
                        continue;
                    }

                    let mut arrived = !mover_h.is_valid();
                    if !arrived {
                        // A walk that is still closing in on its destination (navmesh detour,
                        // island relocate, a ped slower than commanded) is not timed out
                        // mid-stride: each gain keeps it alive, up to the hard cap.
                        let mut mover_remaining_m = f32::INFINITY;
                        let mut mover_displaced_m = 0.0f32;
                        if let Some(a) = world.actors.iter().find(|a| a.handle == mover_h) {
                            let remaining_m = (a.root.position[0] - last_nav_dest[0])
                                .hypot(a.root.position[1] - last_nav_dest[1]);
                            mover_remaining_m = remaining_m;
                            mover_displaced_m = (a.root.position[0] - mover_start_xy[0])
                                .hypot(a.root.position[1] - mover_start_xy[1]);
                            if remaining_m + APPROACH_PROGRESS_EPS_M < *best_remaining_m {
                                *best_remaining_m = remaining_m;
                                *timeout_sec = timeout_sec
                                    .max(*elapsed_sec + APPROACH_PROGRESS_GRACE_SEC)
                                    .min(*timeout_cap_sec);
                            }
                        }
                        if let Some(pair) =
                            Self::resolve_approach_pair(spec, &scene.role_bindings, world)
                        {
                            let dx = pair.targ_pos[0] - pair.init_pos[0];
                            let dy = pair.targ_pos[1] - pair.init_pos[1];
                            let dist = dx.hypot(dy);
                            let dz = (pair.targ_pos[2] - pair.init_pos[2]).abs();

                            let mover_horiz_speed = world
                                .actors
                                .iter()
                                .find(|a| a.handle == mover_h)
                                .map_or(0.0, |a| a.velocity[0].hypot(a.velocity[1]));
                            // An island relocate walks the partner too: a stall handoff must not
                            // lock a pair while either of them is still on the move.
                            let partner_h = *tasked_partner;
                            let partner_snap = world
                                .actors
                                .iter()
                                .find(|a| a.handle == partner_h)
                                .filter(|_| partner_h.is_valid());
                            let partner_speed = partner_snap
                                .map_or(0.0, |a| a.velocity[0].hypot(a.velocity[1]));
                            let walk_speed = partner_speed.max(mover_horiz_speed);
                            // The mover's own motion arms the short stall hand-off; a partner
                            // drifting (pair distance changing) never does.
                            if mover_horiz_speed > 0.20 || mover_displaced_m >= 0.08 {
                                *has_moved = true;
                            }
                            let relocating = scene.staged_open_island_relocate;
                            // A relocate has started once either tasked actor has moved.
                            let partner_moved = partner_snap.is_some_and(|a| {
                                (a.root.position[0] - partner_start_xy[0])
                                    .hypot(a.root.position[1] - partner_start_xy[1])
                                    >= 0.08
                            });
                            let walk_started = *has_moved || partner_moved;

                            // Relocate partner whose walk task ended short of its slot: re-task
                            // it on the repath throttle (a bounded number of times).
                            let mut partner_reissued = false;
                            if let Some(p) = partner_snap {
                                let slot_off = (p.root.position[0] - partner_slot[0])
                                    .hypot(p.root.position[1] - partner_slot[1]);
                                if relocating
                                    && *repath_timer_sec >= 0.45
                                    && partner_speed < 0.12
                                    && slot_off > OPEN_ISLAND_RELOCATE_MIN_SHIFT_M
                                    && *partner_reissues < MAX_RELOCATE_PARTNER_REISSUES
                                {
                                    let (ax, ay) = (walk_axis[0], walk_axis[1]);
                                    out_cmds.push(SceneCommand::NavigateToAnchor {
                                        actor: partner_h,
                                        target_world: *partner_slot,
                                        heading_rad: (-ax).atan2(ay),
                                        stop_radius_m: APPROACH_STOP_RADIUS_M,
                                        speed_mps: spec.approach.move_speed.speed_mps(),
                                    });
                                    *partner_reissues += 1;
                                    *repath_timer_sec = 0.0;
                                    partner_reissued = true;
                                }
                            }

                            // Pair-midpoint distance from the relocate island (0 when none).
                            let island_off_m = scene
                                .staged_open_island_center
                                .filter(|_| relocating)
                                .map_or(0.0, |c| {
                                    let mid_x = 0.5 * (pair.init_pos[0] + pair.targ_pos[0]);
                                    let mid_y = 0.5 * (pair.init_pos[1] + pair.targ_pos[1]);
                                    (mid_x - c[0]).hypot(mid_y - c[1])
                                });
                            // A walking relocate has arrived once its midpoint is close to the
                            // island; one that stops short hands off through the stall path and
                            // is staged where it stands (the centre is never snapped to).
                            let island_reached =
                                island_off_m <= OPEN_ISLAND_WALK_ARRIVE_M || !relocating;
                            let has_walk_axis = walk_axis[0] != 0.0 || walk_axis[1] != 0.0;
                            // A walk aimed at the partner's contour line must also have reached
                            // its destination: the pair distance alone is met off the contour.
                            let contour_reached = !has_walk_axis
                                || relocating
                                || mover_remaining_m <= CONTOUR_WALK_ARRIVE_M;
                            // Arrival is measured against the separation Stage 2 stages the pair
                            // at, so the walk ends where the scene starts and nothing is left
                            // for a locked actor to slide across.
                            let in_arrive_band =
                                dist >= arrive_band_m[0] && dist <= arrive_band_m[1];
                            if in_arrive_band && dz <= 1.5 && island_reached && contour_reached {
                                arrived = true;
                            } else {
                                // Geometry-derived settled handoff: live peds cannot always
                                // close to the stage separation (capsules, steering buffers), so
                                // a mover that has stopped short hands off to Stage 2 instead of
                                // stalling until the timeout; the align blend applies what is
                                // left to the mover. A mover inside the capture radius that
                                // never starts walking hands off too, after a longer wait.
                                let torso_clearance_m = ((pair.init_skel.chest_depth_mm as f32
                                    + pair.targ_skel.chest_depth_mm as f32)
                                    / 1000.0)
                                    .clamp(0.35, 0.70);
                                let handoff_radius_m =
                                    cap_r.max(arrive_band_m[1]) + torso_clearance_m;
                                // A long relocate hands off only once somebody actually walked
                                // (729b764 also required it): one nobody walked keeps waiting
                                // and times out. A short relocate (a shift 729b764 did not walk
                                // at all) that no ped starts hands off after the no-start wait
                                // and is staged where the pair stands, so a ped that ignores the
                                // walk never costs a scene that used to start. Wherever a
                                // stalled relocate stopped, the Stage-2 obstruction verdict
                                // decides what happens next.
                                let unwalked_short_relocate = relocating
                                    && !walk_started
                                    && island_off_m <= PLAYER_RELOCATE_MIN_SHIFT_M;
                                let may_settle = if relocating {
                                    walk_started || unwalked_short_relocate
                                } else {
                                    *has_moved || dist <= cap_r + 0.02
                                };
                                if may_settle
                                    && !partner_reissued
                                    && (relocating || dist <= handoff_radius_m)
                                    && dz <= 1.5
                                    && walk_speed < 0.12
                                {
                                    *settled_sec += effective_delta_sec;
                                } else {
                                    *settled_sec = 0.0;
                                }
                                let settle_needed_sec = if walk_started {
                                    APPROACH_STALL_HANDOFF_SEC
                                } else {
                                    APPROACH_NO_START_HANDOFF_SEC
                                };
                                if *settled_sec >= settle_needed_sec {
                                    arrived = true;
                                    if unwalked_short_relocate {
                                        // These peds do not take the walk: asking again would
                                        // only repeat the wait.
                                        scene.stage_replans = MAX_STAGE_REPLANS;
                                    }
                                } else if *repath_timer_sec >= 0.45 && dist > 1e-4 {
                                    let (ux, uy) = if has_walk_axis {
                                        (walk_axis[0], walk_axis[1])
                                    } else {
                                        (dx / dist, dy / dist)
                                    };
                                    let desired_sep = *stage_sep_m;
                                    let dest = if let Some(c) =
                                        scene.staged_open_island_center.filter(|_| !island_reached)
                                    {
                                        [
                                            c[0] - ux * (0.5 * desired_sep),
                                            c[1] - uy * (0.5 * desired_sep),
                                            c[2],
                                        ]
                                    } else {
                                        [
                                            pair.targ_pos[0] - ux * desired_sep,
                                            pair.targ_pos[1] - uy * desired_sep,
                                            pair.targ_pos[2],
                                        ]
                                    };
                                    let dest_drift = (dest[0] - last_nav_dest[0])
                                        .hypot(dest[1] - last_nav_dest[1]);
                                    // The navmesh -> straight-line task switch is issued once per
                                    // approach; after it only a destination that really moved
                                    // re-tasks the ped.
                                    let in_straight_range =
                                        dist <= (STRAIGHT_LINE_MAX_DIST_M - 0.2);
                                    let switch_to_straight = !*straight_reissued
                                        && *initial_dist_m > STRAIGHT_LINE_MAX_DIST_M
                                        && in_straight_range;
                                    if dest_drift > 0.30 || switch_to_straight {
                                        let heading_rad = ux.atan2(-uy);
                                        out_cmds.push(SceneCommand::NavigateToAnchor {
                                            actor: mover_h,
                                            target_world: dest,
                                            heading_rad,
                                            stop_radius_m: APPROACH_STOP_RADIUS_M,
                                            speed_mps: spec.approach.move_speed.speed_mps(),
                                        });
                                        if in_straight_range {
                                            *straight_reissued = true;
                                        }
                                        *last_nav_dest = dest;
                                        *repath_timer_sec = 0.0;
                                        *best_remaining_m = (dest[0] - pair.init_pos[0])
                                            .hypot(dest[1] - pair.init_pos[1]);
                                    }
                                }
                            }
                        } else if let Some(c) = scene.staged_open_island_center {
                            if let Some(a) = world.actors.iter().find(|a| a.handle == mover_h) {
                                let d = (a.root.position[0] - c[0])
                                    .hypot(a.root.position[1] - c[1]);
                                if d <= 0.65 {
                                    arrived = true;
                                }
                            }
                        }
                    }

                    let timed_out = *elapsed_sec >= *timeout_sec;
                    if arrived && dicts_ready {
                        match Self::try_enter_playing(
                            scene, spec, entry_node, world, ctx, clips, out_cmds,
                        ) {
                            StageEntry::Entered => {}
                            StageEntry::Rejected => {
                                finished.push((id, true));
                                continue;
                            }
                            StageEntry::Replanned => {
                                scene.pending_inputs.clear();
                                continue;
                            }
                        }
                    } else {
                        if timed_out {
                            approach_failures.push((id, mover_h, scene.scene_hash));
                            finished.push((id, true));
                        }
                        scene.pending_inputs.clear();
                        continue;
                    }
                }
                ScenePhase::Playing => {}
            }

            let Some(node) = spec.nodes.iter().find(|n| n.id == scene.current_node_id) else {
                scene.pending_inputs.clear();
                finished.push((id, true));
                continue;
            };
            let rate_range = node
                .intensity_rate_range
                .or(spec.intensity_rate_range)
                .unwrap_or(DEFAULT_INTENSITY_RATE_RANGE);
            let rate_scale = intensity_rate_scale_for_range(scene.intensity, rate_range);
            // The endpoint was dispatched last tick. Clear it only after one full
            // presentation interval, and only after the normal interruption checks.
            if spec.shared_origin() && scene.node_elapsed_sec >= node.duration_sec {
                finished.push((id, false));
                continue;
            }
            // Root commands are asynchronous. Wait for both measured transforms,
            // retrying the destination for up to half a second before releasing.
            if let Some(blend) = scene.pair_align_blend.as_ref().filter(|blend| {
                spec.shared_origin() && blend.elapsed_sec >= blend.duration_sec
            }) {
                if blend.entries.iter().all(|&(h, _, _, pos, rot)| {
                    world.actors.iter().find(|a| a.handle == h).is_some_and(|a|
                        a.root.position_vec3().distance(pos) <= 0.02
                            && a.root.rotation_quat().angle_between(rot) <= 0.035)
                }) {
                    scene.pair_align_blend = None;
                } else if blend.elapsed_sec - blend.duration_sec >= 0.5 {
                    finished.push((id, true));
                    continue;
                }
            }
            // Both tracks start at frame zero once the common frame has settled.
            let dt_scaled = if scene.pair_align_blend.is_some() && spec.shared_origin() {
                0.0
            } else {
                effective_delta_sec * rate_scale
            };
            if let Some(pair) = &mut scene.shared_pair {
                scene.node_elapsed_sec = pair.advance(scene.node_elapsed_sec, dt_scaled, node.duration_sec);
                scene.node_total_elapsed_sec = scene.node_elapsed_sec;
            } else {
                scene.node_elapsed_sec += dt_scaled;
                scene.node_total_elapsed_sec += dt_scaled;
            }

            // Smooth `C^2` Stage-2 face-to-face pair alignment blend (avoids single-tick snap/skate).
            if let Some(ref mut blend) = scene.pair_align_blend {
                blend.elapsed_sec += effective_delta_sec;
                let u = if blend.duration_sec > 1e-4 {
                    (blend.elapsed_sec / blend.duration_sec).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let t = smootherstep01(u);
                for &(actor_h, p0, q0, p1, q1) in &blend.entries {
                    let pos = p0.lerp(p1, t);
                    let q1_aligned = if q0.dot(q1) < 0.0 { -q1 } else { q1 };
                    let rot = q0.slerp(q1_aligned, t).normalize();
                    if pos.is_finite() && rot.is_finite() {
                        out_cmds.push(SceneCommand::SetActorRootTransform {
                            actor: actor_h,
                            position: pos.to_array(),
                            rotation: rot.to_array(),
                            no_offset: true,
                        });
                    }
                }
                if !spec.shared_origin() && u >= 1.0 - 1e-4 {
                    scene.pair_align_blend = None;
                }
            }

            let active_ov = scene.active_override_id.as_deref().and_then(|ov_id| {
                scene
                    .snapshot
                    .overrides
                    .get(&scene.scene_hash)?
                    .iter()
                    .find(|ov| ov.id == ov_id && ov.target_node == scene.current_node_id)
            });

            // Moving-anchor (`AnchorSnapshot::parent_entity`) rigid-body frame tracking.
            if let Some(aid) = scene.anchor_id {
                if let Some(anchor_snap) = world.anchors.iter().find(|a| a.anchor_id == aid) {
                    if let Some(parent_h) = anchor_snap.parent_entity {
                        if let Some(curr_parent_tf) = find_world_entity_transform(world, parent_h) {
                            if let Some((prev_h, prev_parent_tf)) = scene.prev_anchor_parent_tf {
                                if prev_h == parent_h {
                                    let prev_pos = prev_parent_tf.position_vec3();
                                    let curr_pos = curr_parent_tf.position_vec3();
                                    let prev_rot = prev_parent_tf.rotation_quat();
                                    let curr_rot = curr_parent_tf.rotation_quat();
                                    let delta_pos = curr_pos - prev_pos;
                                    let delta_rot = (curr_rot * prev_rot.inverse()).normalize();
                                    if delta_pos.is_finite()
                                        && delta_rot.is_finite()
                                        && (delta_pos.length_squared() > 1e-8
                                            || (1.0 - delta_rot.w.abs()) > 1e-7)
                                    {
                                        for &actor_h in scene.role_bindings.values() {
                                            if let Some(actor_snap) =
                                                world.actors.iter().find(|a| a.handle == actor_h)
                                            {
                                                let rel = actor_snap.root.position_vec3() - prev_pos;
                                                let next_pos = curr_pos + delta_rot * rel;
                                                let next_rot =
                                                    (delta_rot * actor_snap.root.rotation_quat())
                                                        .normalize();
                                                if next_pos.is_finite() && next_rot.is_finite() {
                                                    out_cmds.push(
                                                        SceneCommand::SetActorRootTransform {
                                                            actor: actor_h,
                                                            position: next_pos.to_array(),
                                                            rotation: next_rot.to_array(),
                                                            no_offset: true,
                                                        },
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            scene.prev_anchor_parent_tf = Some((parent_h, curr_parent_tf));
                        }
                    }
                }
            }

            // Detect actor root snaps (> 0.12 m) and emit `ResetActorCloth` to avoid cloth explosion.
            for &actor_h in scene.role_bindings.values() {
                if let Some(actor_snap) = world.actors.iter().find(|a| a.handle == actor_h) {
                    let cur_pos = actor_snap.root.position_vec3();
                    let prev_pos = scene.prev_actor_roots.get(&actor_h).copied();
                    if root_snap_needs_cloth_reset(prev_pos, cur_pos) {
                        out_cmds.push(SceneCommand::ResetActorCloth { actor: actor_h });
                    }
                    if cur_pos.is_finite() {
                        scene.prev_actor_roots.insert(actor_h, cur_pos);
                    }
                }
            }

            // Resolve actor-scoped anatomical body profiles (zero steady-state allocs via LRU cache).
            let actor_profiles =
                Self::resolve_scene_actor_profiles(body_profiles, &scene.role_bindings, world);

            let pack_id = scene
                .snapshot
                .scene_packs
                .get(&scene.scene_hash)
                .map(String::as_str);

            Self::emit_node_keyframes(
                id,
                scene.preserve_appearance,
                node,
                pack_id.unwrap_or(""),
                active_ov,
                &snapshot,
                world,
                &actor_profiles,
                scene.node_elapsed_sec,
                &mut scene.fired_keyframes,
                &mut scene.fired_override_keyframes,
                &scene.role_bindings,
                &mut scene.euphoria_actors,
                &mut scene.attached_props,
                &mut scene.actor_garments,
                &mut scene.original_worn_garments,
                &mut scene.active_garment_variants,
                &mut scene.active_garment_refit,
                &mut scene.last_composite_wearables,
                out_cmds,
            );
            let clip_start = out_cmds.len();
            let mut paired_contact = 0.0;
            if let Some(clip_lib) = clips {
                let has_outgoing_edge = spec.edges.iter().any(|e| e.from == node.id);
                paired_contact = Self::emit_node_bclip_overrides(
                    id,
                    node,
                    active_ov,
                    &snapshot,
                    pack_id,
                    scene.node_elapsed_sec,
                    scene.node_total_elapsed_sec,
                    effective_delta_sec,
                    has_outgoing_edge,
                    &scene.role_bindings,
                    &actor_profiles,
                    world,
                    clip_lib,
                    scene.shared_pair.as_ref(),
                    &mut scene.paired_fit,
                    &mut scene.active_bclips,
                    &mut scene.attached_props,
                    &mut scene.prev_bclip_times,
                    fired_bclip_markers,
                    &mut scene.inertializers,
                    &mut scene.prev_bclip_poses,
                    &mut scene.last_emitted_bclips,
                    &mut scene.outgoing_bclip_crossfade,
                    scene.phase_warp_profile,
                    scene.intensity,
                    out_cmds,
                );
            }
            let canonical = self.canonical_pelvis.then_some(CanonicalClips {
                node,
                elapsed: scene.node_elapsed_sec,
                commands: clip_start..out_cmds.len(),
            });
            let contact_rules =
                resolve_node_contact_rules(node, &snapshot.contact_profiles, pack_id);
            let warp_active = scene.warp_duration_sec > 1e-4
                && scene.warp_elapsed_sec < scene.warp_duration_sec;
            let warp_decay = if warp_active {
                let t = (scene.warp_elapsed_sec / scene.warp_duration_sec).clamp(0.0, 1.0);
                1.0 - (t * t * (3.0 - 2.0 * t))
            } else {
                0.0
            };
            let mut warp_protected_actors = BTreeSet::new();
            if warp_active {
                for (&actor, &(_, weight)) in &scene.warp_initial_delta {
                    if weight * warp_decay > 1e-4 {
                        warp_protected_actors.insert(actor);
                    }
                }
            }
            // Companion Body Framework v0.12: derive semantic interaction flags, fire
            // `on_scene_intent` on stage/garment changes, and run clamped `on_pre_ik` negotiation.
            let mut micro_intent = {
                let mut flags = 0u32;
                if node.foreplay_only {
                    flags |= MICRO_INTERACT_FOREPLAY_ONLY;
                }
                if node.override_procedural_micro {
                    flags |= MICRO_INTERACT_OVERRIDE_MICRO;
                }
                for slots in scene.actor_garments.values() {
                    for (&slot, &(st, _, _, _)) in slots {
                        if matches!(st, GarmentState::Displaced | GarmentState::Removed) {
                            match slot {
                                GarmentSlot::Top | GarmentSlot::UnderTop | GarmentSlot::Outerwear => {
                                    flags |= MICRO_INTERACT_STRIP_UPPER;
                                }
                                GarmentSlot::Bottom | GarmentSlot::UnderBottom => {
                                    flags |= MICRO_INTERACT_STRIP_LOWER;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                let mut primary_socket_hash = 0u64;
                for anchor in node.all_contact_anchors() {
                    if let Some(tb) = anchor.target_bone.as_deref() {
                        if primary_socket_hash == 0 && anchor.kind == ContactAnchorKind::CorridorAlign {
                            primary_socket_hash = hash_canonical_str(tb);
                        }
                        let lower = tb.to_ascii_lowercase();
                        if lower.contains("oral") || lower.contains("mouth") {
                            flags |= MICRO_INTERACT_CONTACT_ORAL;
                        } else if lower.contains("vaginal") || lower.contains("pelvis") {
                            flags |= MICRO_INTERACT_CONTACT_VAGINAL;
                        } else if lower.contains("anal") || lower.contains("glute") {
                            flags |= MICRO_INTERACT_CONTACT_ANAL;
                        } else if lower.contains("chest") || lower.contains("breast") {
                            flags |= MICRO_INTERACT_CONTACT_CHEST;
                        }
                    }
                }
                let actor_a = spec
                    .roles
                    .first()
                    .and_then(|r| scene.role_bindings.get(&r.slot).copied())
                    .or_else(|| scene.role_bindings.values().next().copied())
                    .unwrap_or(EntityHandle::INVALID);
                let actor_b = spec
                    .roles
                    .get(1)
                    .and_then(|r| scene.role_bindings.get(&r.slot).copied())
                    .or_else(|| scene.role_bindings.values().nth(1).copied())
                    .unwrap_or(EntityHandle::INVALID);
                MicroSolveIntent {
                    interaction_flags: flags,
                    scene_id: id,
                    node_hash: hash_canonical_str(&node.id),
                    actor_a,
                    actor_b,
                    socket_hash: primary_socket_hash,
                    dt_sec: effective_delta_sec,
                    intensity: scene.intensity,
                    lod_tier: 0,
                    posture_in: posture_state_to_u8(node.primary_posture()),
                    posture_out: posture_state_to_u8(
                        node.posture_out.unwrap_or_else(|| node.primary_posture()),
                    ),
                    phase_event: MICRO_PHASE_TICK,
                }
            };
            let mut pre_ik_hint = MicroSolvePreIkHint::default();
            if let Some(hooks) = micro_hooks {
                let sig = (node.id.clone(), micro_intent.interaction_flags);
                let phase_opt = match &scene.last_micro_intent_sig {
                    None => Some(MICRO_PHASE_STAGE_ENTER),
                    Some((prev_node, _)) if prev_node != &node.id => Some(MICRO_PHASE_STAGE_CHANGE),
                    Some((_, prev_flags)) if *prev_flags != micro_intent.interaction_flags => {
                        Some(MICRO_PHASE_GARMENT_CHANGE)
                    }
                    _ => None,
                };
                if let Some(phase_ev) = phase_opt {
                    let mut ev_intent = micro_intent;
                    ev_intent.phase_event = phase_ev;
                    hooks.on_scene_intent(&ev_intent);
                    scene.last_micro_intent_sig = Some(sig);
                }
                micro_intent.phase_event = MICRO_PHASE_TICK;
                pre_ik_hint = hooks.on_pre_ik(&micro_intent);
            }

            let scene_ik_cmds_start = out_cmds.len();
            Self::emit_node_pelvis_offsets(
                spec,
                node,
                pack_id.unwrap_or(""),
                &snapshot,
                &contact_rules,
                scene.node_elapsed_sec,
                scene.node_total_elapsed_sec,
                &scene.role_bindings,
                &actor_profiles,
                &scene.actor_garments,
                world,
                &warp_protected_actors,
                &mut scene.active_pelvis_offsets,
                &mut scene.last_emitted_pelvis_offsets,
                out_cmds,
            );
            // Apply clamped companion `on_pre_ik` pelvis delta (`±40.0 mm` per axis) onto actor_a.
            if pre_ik_hint.has_pelvis_delta && micro_intent.actor_a.is_valid() {
                let dx_m = if pre_ik_hint.pelvis_delta_mm[0].is_finite() {
                    (pre_ik_hint.pelvis_delta_mm[0] / 1000.0)
                        .clamp(-PRE_IK_MAX_PELVIS_DELTA_M, PRE_IK_MAX_PELVIS_DELTA_M)
                } else {
                    0.0
                };
                let dy_m = if pre_ik_hint.pelvis_delta_mm[1].is_finite() {
                    (pre_ik_hint.pelvis_delta_mm[1] / 1000.0)
                        .clamp(-PRE_IK_MAX_PELVIS_DELTA_M, PRE_IK_MAX_PELVIS_DELTA_M)
                } else {
                    0.0
                };
                let dz_m = if pre_ik_hint.pelvis_delta_mm[2].is_finite() {
                    (pre_ik_hint.pelvis_delta_mm[2] / 1000.0)
                        .clamp(-PRE_IK_MAX_PELVIS_DELTA_M, PRE_IK_MAX_PELVIS_DELTA_M)
                } else {
                    0.0
                };
                if dx_m.abs() > 1e-5 || dy_m.abs() > 1e-5 || dz_m.abs() > 1e-5 {
                    Self::merge_pelvis_offset_cmd(
                        out_cmds,
                        scene_ik_cmds_start,
                        &mut scene.active_pelvis_offsets,
                        Some(&mut scene.last_emitted_pelvis_offsets),
                        micro_intent.actor_a,
                        [dx_m, dy_m, dz_m],
                        1.0,
                        0.85,
                        (-0.85, 0.85),
                    );
                }
                let pitch_rad = if pre_ik_hint.pelvis_pitch_delta_rad.is_finite() {
                    pre_ik_hint
                        .pelvis_pitch_delta_rad
                        .clamp(-PRE_IK_MAX_PELVIS_PITCH_RAD, PRE_IK_MAX_PELVIS_PITCH_RAD)
                } else {
                    0.0
                };
                if pitch_rad.abs() > 1e-4 {
                    let clip_h = hash_canonical_str("__backlot_pre_ik_pelvis_pitch:clip");
                    let mask_h = hash_canonical_str("__backlot_pre_ik_pelvis_pitch");
                    let q_pitch = Quat::from_rotation_x(pitch_rad).normalize();
                    let layer_key = (micro_intent.actor_a, clip_h, mask_h);
                    if !scene.active_bclips.contains(&layer_key) {
                        scene.active_bclips.push(layer_key);
                    }
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor: micro_intent.actor_a,
                        clip_hash: clip_h,
                        bone_mask: mask_h,
                        additive: true,
                        weight: 1.0,
                        overrides: vec![BonePoseOverride {
                            bone_id: SKEL_PELVIS,
                            local_translation: None,
                            local_rotation: Some(q_pitch.to_array()),
                            local_scale: None,
                            weight: 1.0,
                        }],
                    });
                }
            }
            if warp_active {
                for (&actor, &(delta, weight)) in &scene.warp_initial_delta {
                    let eff_w = weight * warp_decay;
                    if eff_w > 1e-4 && !scene.active_pelvis_offsets.contains(&actor) {
                        Self::merge_pelvis_offset_cmd(
                            out_cmds,
                            scene_ik_cmds_start,
                            &mut scene.active_pelvis_offsets,
                            Some(&mut scene.last_emitted_pelvis_offsets),
                            actor,
                            // The decay rides in the weight (`delta * weight` is what consumers
                            // apply), so the raw delta goes in: decaying both would square it.
                            delta,
                            eff_w,
                            0.85,
                            (-0.85, 0.85),
                        );
                    }
                }
                scene.warp_elapsed_sec += effective_delta_sec;
                if scene.warp_elapsed_sec >= scene.warp_duration_sec {
                    scene.warp_initial_delta.clear();
                }
            }
            if let Some(trans) = scene.active_auto_transition.as_mut() {
                if !trans.advance(effective_delta_sec) {
                    scene.active_auto_transition = None;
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
                &actor_profiles,
                &scene.actor_garments,
                &scene.active_garment_refit,
                local_sdfs,
                body_swap_planner,
                world,
                nudges,
                active_deform_buffer,
                &mut scene.active_bclips,
                &mut scene.contact_friction_states,
                scene.active_auto_transition.as_ref(),
                &mut scene.active_ik_pins,
                out_cmds,
            );
            let mut tick_effectors: BTreeSet<(EntityHandle, u16)> = BTreeSet::new();
            Self::emit_node_effectors(
                &EffectorEmitCtx {
                    spec,
                    node,
                    pack_id: pack_id.unwrap_or(""),
                    snapshot: &scene.snapshot,
                    anchor_id: scene.anchor_id,
                    elapsed_sec: scene.node_elapsed_sec,
                    roles: &scene.role_bindings,
                    actor_profiles: &actor_profiles,
                    actor_garments: &scene.actor_garments,
                    world,
                },
                &mut tick_effectors,
                out_cmds,
            );
            // A prop detached since the last tick is re-seated from scratch if it comes back.
            scene
                .seated_prop_offsets
                .retain(|key, _| scene.attached_props.contains(key));
            // Corridors ramp in after the align blend: a blend lengthened to keep its glide at
            // walking speed delays that ramp by the same amount.
            let align_gate_sec = match (spec.approach.warp_duration_sec, scene.pair_align_extended)
            {
                (Some(d), Some((idx, ext)))
                    if d > 1e-4 && spec.nodes.get(idx).is_some_and(|n| std::ptr::eq(n, node)) =>
                {
                    d.max(ext)
                }
                (d, _) => d.unwrap_or(0.0),
            };
            Self::emit_node_corridors(
                spec,
                node,
                pack_id.unwrap_or(""),
                scene.node_total_elapsed_sec,
                scene.node_elapsed_sec,
                scene.pair_align_blend.is_some(),
                align_gate_sec,
                &scene.snapshot,
                &scene.role_bindings,
                &actor_profiles,
                &scene.actor_garments,
                &scene.active_garment_refit,
                local_sdfs,
                world,
                body_swap_planner,
                &scene.active_ik_pins,
                active_deform_buffer,
                active_morph_weights,
                scene_ik_cmds_start,
                &mut scene.active_pelvis_offsets,
                &mut scene.last_emitted_pelvis_offsets,
                &mut scene.active_effectors,
                &mut tick_effectors,
                &mut scene.active_bclips,
                &mut scene.active_corridor_layers,
                &mut scene.spatial_graph_hand_pins,
                &mut scene.corridor_telemetry,
                &mut scene.corridor_pair_telemetry,
                &mut scene.corridor_owners,
                &mut scene.corridor_selected_targets,
                &mut scene.prev_corridor_depths,
                &mut scene.corridor_hysteresis,
                &mut scene.soft_tissue_state,
                &mut scene.contact_friction_states,
                &mut scene.com_pelvis_bias_xy,
                &mut scene.spatial_graph_state,
                scene.instance_id,
                &mut scene.seated_prop_offsets,
                &mut scene.probe_grip_plans,
                &scene.last_emitted_bclips,
                &scene.island_cache,
                Some(&pre_ik_hint),
                out_cmds,
            );
            Self::emit_relaxed_hand_defaults(
                world,
                &scene.last_emitted_bclips,
                &mut scene.active_bclips,
                out_cmds,
            );

            if !scene.direct_touch.is_empty() || !scene.xpbd_tethers.is_empty() {
                let mut rest_bones: BTreeMap<(EntityHandle, u16), Vec3> = BTreeMap::new();
                for &actor_h in scene.role_bindings.values() {
                    if let Some(a_snap) = world.actors.iter().find(|a| a.handle == actor_h) {
                        for &(bid, tf) in world.bones_for(a_snap) {
                            rest_bones.insert((actor_h, bid), tf.position_vec3());
                        }
                    }
                }
                let mut direct_touch_driven: BTreeSet<(EntityHandle, u16)> = BTreeSet::new();
                if !scene.direct_touch.is_empty() {
                    let dt_outs = scene.direct_touch.step(&rest_bones, effective_delta_sec);
                    for out in &dt_outs {
                        rest_bones.insert((out.actor, out.bone_id), out.solved_pos);
                        direct_touch_driven.insert((out.actor, out.bone_id));
                        tick_effectors.insert((out.actor, out.bone_id));
                        out_cmds.push(SceneCommand::SetSixDofEffector {
                            actor: out.actor,
                            source_bone_id: out.bone_id,
                            source_offset_local: [0.0; 3],
                            source_rot_local: [0.0, 0.0, 0.0, 1.0],
                            target_world: out.solved_pos.to_array(),
                            target_rot: None,
                            position_weight: out.weight,
                            orientation_weight: 0.0,
                            align_mode: EffectorAlignMode::PositionOnly.as_u8(),
                        });
                        if out.euphoria_handoff {
                            scene.euphoria_actors.insert(out.actor);
                            out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                                actor: out.actor,
                                body_part_mask: 0xFFFF_FFFF,
                                stiffness: 0.45,
                                damping: 0.85,
                            });
                        }
                    }

                    // Propagate linear momentum from fast-moving Direct Touch effectors into nearby
                    // bones on opposing scene actors (at most one transfer per actor pair per tick).
                    let mut transferred_pairs: BTreeSet<(EntityHandle, EntityHandle)> =
                        BTreeSet::new();
                    for out in &dt_outs {
                        if out.solved_vel.length_squared() <= 0.04 {
                            continue;
                        }
                        let mut nearest_by_actor: BTreeMap<EntityHandle, (u16, Vec3, f32)> =
                            BTreeMap::new();
                        for (&(other_actor, other_bone), &other_pos) in &rest_bones {
                            if other_actor == out.actor || !other_pos.is_finite() {
                                continue;
                            }
                            let dist = (other_pos - out.solved_pos).length();
                            if dist <= 0.14 {
                                let replace = nearest_by_actor
                                    .get(&other_actor)
                                    .is_none_or(|(_, _, prev_d)| dist < *prev_d);
                                if replace {
                                    nearest_by_actor
                                        .insert(other_actor, (other_bone, other_pos, dist));
                                }
                            }
                        }
                        for (other_actor, (other_bone, other_pos, _)) in nearest_by_actor {
                            if !transferred_pairs.insert((out.actor, other_actor)) {
                                continue;
                            }
                            let contact_normal = (other_pos - out.solved_pos).normalize_or_zero();
                            if contact_normal.length_squared() <= 1e-8 {
                                continue;
                            }
                            let transfer = compute_bidirectional_momentum_impulse(
                                &MomentumTransferInput {
                                    source_vel: out.solved_vel,
                                    target_vel: Vec3::ZERO,
                                    contact_normal,
                                    source_eff_mass_kg: 4.5,
                                    target_eff_mass_kg: 6.0,
                                    restitution: 0.25,
                                },
                                18.0,
                            );
                            if transfer.impulse_ns > 0.05 {
                                let target_imp = contact_normal * transfer.impulse_ns;
                                scene.direct_touch.inject_impulse(
                                    other_actor,
                                    other_bone,
                                    target_imp,
                                );
                                if transfer.triggers_euphoria_handoff {
                                    scene.euphoria_actors.insert(other_actor);
                                    out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                                        actor: other_actor,
                                        body_part_mask: 0xFFFF_FFFF,
                                        stiffness: 0.45,
                                        damping: 0.85,
                                    });
                                }
                            }
                        }
                    }
                }
                if !scene.xpbd_tethers.is_empty() {
                    let tels = solve_xpbd_tethers(
                        &scene.xpbd_tethers,
                        &mut rest_bones,
                        effective_delta_sec,
                        6,
                    );
                    for (tether, tel) in scene.xpbd_tethers.iter().zip(tels.iter()) {
                        if !tel.taut {
                            continue;
                        }
                        for (ep, pt) in [
                            (tether.endpoint_a, tel.point_a),
                            (tether.endpoint_b, tel.point_b),
                        ] {
                            if let TetherEndpoint::ActorBone {
                                actor,
                                bone_id,
                                inv_mass,
                            } = ep
                            {
                                if inv_mass > 0.0 && !direct_touch_driven.contains(&(actor, bone_id)) {
                                    tick_effectors.insert((actor, bone_id));
                                    out_cmds.push(SceneCommand::SetSixDofEffector {
                                        actor,
                                        source_bone_id: bone_id,
                                        source_offset_local: [0.0; 3],
                                        source_rot_local: [0.0, 0.0, 0.0, 1.0],
                                        target_world: pt.to_array(),
                                        target_rot: None,
                                        position_weight: 0.95,
                                        orientation_weight: 0.0,
                                        align_mode: EffectorAlignMode::PositionOnly.as_u8(),
                                    });
                                }
                            }
                        }
                    }
                    scene.last_tether_telemetry = tels;
                } else {
                    scene.last_tether_telemetry.clear();
                }
            }
            Self::reconcile_active_effectors(&mut scene.active_effectors, &tick_effectors, out_cmds);

            // Level 0 Grounding (strict precedence: Level 2 explicit foot pins > Level 1 > Level 0)
            // + Native Ped IK arbitration (`SetPedIkControl`).
            let effective_surface_height_m = if scene.staged_surface_height_m > 0.01 {
                scene.staged_surface_height_m
            } else {
                scene
                    .anchor_id
                    .and_then(|aid| world.anchors.iter().find(|a| a.anchor_id == aid))
                    .map(|a| {
                        let hz = a.bounds_half_extents[2];
                        if hz.is_finite() && hz > 0.01 {
                            hz
                        } else {
                            0.0
                        }
                    })
                    .unwrap_or(0.0)
            };
            Self::emit_level0_grounding_and_ik_control(
                canonical.as_ref(),
                node,
                active_ov,
                &scene.snapshot,
                pack_id,
                scene.node_elapsed_sec,
                effective_delta_sec,
                scene.pair_align_blend.is_some(),
                effective_surface_height_m,
                &scene.role_bindings,
                world,
                clips,
                ground_probes,
                foot_lock_cache,
                &scene.active_ik_pins,
                scene_ik_cmds_start,
                &mut scene.active_pelvis_offsets,
                &mut scene.grounding_states,
                &mut scene.grounding_foot_pins,
                &mut scene.last_emitted_foot_pins,
                &mut scene.last_emitted_pelvis_offsets,
                &scene.kinematic_shell_actors,
                &mut scene.ped_ik_control_actors,
                out_cmds,
            );

            // Epic #34 Phase 2: Pre-Expression XPBD/PBIK Multi-Actor Island Solver pass.
            // Solves all active arm/leg IK effectors & pins cleanly in canonical space BEFORE RAGE
            // evaluates `.yed` expressions (`0.000 deg` forearm twist, pronation on `SKEL_*_Hand.rx`,
            // ergonomic outward/downward elbow pole with torso/partner/OBB clearance) and emits a
            // single Stage-1 `PRE_EXPR_IK_CLIP_HASH` layer per solved actor.
            scene.player_arm_solve = Self::emit_pre_expression_island_ik(
                &mut scene.arm_diagnostics,
                &scene.probe_grip_plans,
                &scene.corridor_selected_targets,
                canonical,
                &scene.role_bindings,
                &scene.last_emitted_bclips,
                world,
                scene_ik_cmds_start,
                &mut scene.island_cache,
                &mut scene.active_bclips,
                &mut scene.last_emitted_ik_overrides,
                out_cmds,
            );

            // Companion Body Framework v0.12: run script-fiber `on_post_ik` micro-solvers
            // after Backlot's macro IK, corridor, tether, and grounding pass.
            if let Some(hooks) = micro_hooks {
                hooks.on_post_ik(&micro_intent);
            }

            Self::emit_reactive_and_spring_overrides(
                spec,
                node,
                paired_contact,
                &contact_rules,
                &scene.snapshot,
                pack_id,
                &scene.role_bindings,
                &actor_profiles,
                &scene.actor_garments,
                &scene.active_garment_refit,
                local_sdfs,
                world,
                &scene.corridor_telemetry,
                &scene.corridor_owners,
                &scene.prev_world_bones,
                &scene.prev_actor_roots,
                &scene.last_emitted_bclips,
                &scene.leases,
                effective_delta_sec,
                scene.spring_bone_scale,
                ctx,
                &mut scene.driver_runtime,
                &mut scene.spring_runtimes,
                &mut scene.breathing_states,
                &mut scene.micro_life_states,
                &mut scene.material_feedback_states,
                &mut scene.last_material_feedback,
                &mut scene.active_bclips,
                scene_ik_cmds_start,
                &mut scene.active_pelvis_offsets,
                &mut scene.last_emitted_pelvis_offsets,
                &mut scene.prev_pair_penetrations,
                &mut scene.active_driver_expressions,
                out_cmds,
            );
            if scene.role_bindings.len() >= 2 {
                Self::emit_cloth_colliders(
                    node.primary_posture(),
                    &scene.role_bindings,
                    &actor_profiles,
                    &scene.actor_garments,
                    &scene.active_garment_refit,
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
            } else if !spec.shared_origin() && scene.node_elapsed_sec >= node.duration_sec {
                if let Some(edge) =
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

        // Optional FirstPersonStabilizer integration (emits head-cull visibility & updates camera).
        if let Some(fp) = &mut self.first_person {
            if let Some(actor_snap) = world.actors.iter().find(|a| a.handle == fp.actor) {
                let head_tf = world
                    .bones_for(actor_snap)
                    .iter()
                    .find_map(|&(bid, tf)| (bid == SKEL_HEAD).then_some(tf))
                    .unwrap_or_else(|| {
                        let p = lookup_actor_bone_world_pos(world, actor_snap, "SKEL_Head");
                        TransformPod::from_glam(p, actor_snap.root.rotation_quat())
                    });
                let out = fp.stabilizer.step(
                    head_tf,
                    fp.free_look_yaw_deg,
                    fp.free_look_pitch_deg,
                    effective_delta_sec,
                );
                fp.last_output = Some(out);
                out_cmds.push(SceneCommand::SetFirstPersonHeadVisibility {
                    actor: fp.actor,
                    visible: !out.hide_local_head,
                    near_clip_m: out.near_clip_m,
                });
            }
        }

        self.pending_approach_failures.extend(approach_failures);
        for (id, aborted) in finished {
            if let Some(hooks) = micro_hooks {
                if let Some(scene) = self.active.get(&id) {
                    let mut roles_iter = scene.role_bindings.values().copied();
                    let exit_intent = MicroSolveIntent {
                        interaction_flags: scene
                            .last_micro_intent_sig
                            .as_ref()
                            .map_or(0, |(_, f)| *f),
                        scene_id: id,
                        node_hash: hash_canonical_str(&scene.current_node_id),
                        actor_a: roles_iter.next().unwrap_or(EntityHandle::INVALID),
                        actor_b: roles_iter.next().unwrap_or(EntityHandle::INVALID),
                        socket_hash: 0,
                        dt_sec: effective_delta_sec,
                        intensity: scene.intensity,
                        lod_tier: 0,
                        posture_in: 0,
                        posture_out: 0,
                        phase_event: MICRO_PHASE_SCENE_EXIT,
                    };
                    hooks.on_scene_intent(&exit_intent);
                }
            }
            self.end_scene_internal(manager, id, aborted, !aborted, Some(world), out_cmds);
        }

        // Step viscoelastic orifice morph filters (fast opening tau = 45 ms, slower tissue rebound
        // tau = 220 ms) for all active and withdrawing/rebounding actors.
        let mut morph_actors: Vec<EntityHandle> = self
            .morph_filters
            .keys()
            .copied()
            .chain(self.active_morph_weights.keys().copied())
            .collect();
        morph_actors.sort_unstable_by_key(|h| (h.raw, h.gen));
        morph_actors.dedup();
        for actor_h in morph_actors {
            let had_target = self.active_morph_weights.contains_key(&actor_h);
            let raw_target = self
                .active_morph_weights
                .get(&actor_h)
                .copied()
                .unwrap_or_default();
            let filter = self.morph_filters.entry(actor_h).or_default();
            let filtered = filter.step(raw_target, effective_delta_sec);
            if filter.is_settled_zero() && !had_target {
                self.morph_filters.remove(&actor_h);
                self.active_morph_weights.remove(&actor_h);
            } else {
                self.active_morph_weights.insert(actor_h, filtered);
            }
        }

        manager.gc_retired();
    }

    /// Gracefully stop an active scene, immediately returning AI/locomotion/IK/camera/anchor
    /// ownership to the native game engine while smoothly cross-fading residual `.bclip` poses
    /// and foot IK pins (`C^2` smootherstep) into the engine's live animation graph over each
    /// clip's authored `blend_out_sec`.
    ///
    /// Automatically falls back to instant hard teardown if any bound actor is `DEAD`, `RAGDOLL`,
    /// `DOWNED`, or `IN_COMBAT` so Euphoria / combat physics take over with zero latency.
    pub fn stop_scene_graceful(
        &mut self,
        manager: &mut ManifestManager,
        instance_id: SceneInstanceId,
        world: Option<&WorldSnapshot>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let removed = self.end_scene_internal(manager, instance_id, false, true, world, out_cmds);
        manager.gc_retired();
        removed
    }

    /// Emergency or immediate abort guaranteeing exact outfit/collision/AI/dict cleanup in 1 tick.
    pub fn abort_scene(
        &mut self,
        manager: &mut ManifestManager,
        instance_id: SceneInstanceId,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        self.abort_scene_with_world(manager, instance_id, None, out_cmds)
    }

    /// An unverified cast can release its leases but must never move on abort.
    pub fn abort_scene_with_world(
        &mut self,
        manager: &mut ManifestManager,
        instance_id: SceneInstanceId,
        world: Option<&WorldSnapshot>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        // Only paired exits need the snapshot. Preserve ordinary abort handoff semantics.
        let world = world.filter(|_| self.active.get(&instance_id)
            .is_some_and(|scene| scene.shared_origin_exit.is_some()));
        let removed = self.end_scene_internal(manager, instance_id, true, false, world, out_cmds);
        manager.gc_retired();
        removed
    }

    fn end_scene_internal(
        &mut self,
        manager: &mut ManifestManager,
        instance_id: SceneInstanceId,
        aborted: bool,
        graceful: bool,
        world: Option<&WorldSnapshot>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let Some(mut scene) = self.active.remove(&instance_id) else {
            return false;
        };

        let emergency_flags = ActorStateFlags::DEAD
            | ActorStateFlags::RAGDOLL
            | ActorStateFlags::DOWNED
            | ActorStateFlags::IN_COMBAT;
        let any_actor_emergency = world.is_some_and(|w| {
            scene.role_bindings.values().any(|&h| {
                w.actors.iter().find(|a| a.handle == h).is_some_and(|a| {
                    a.flags.intersects(emergency_flags)
                        || (a.health_norm.is_finite()
                            && scene
                                .actor_health_watermarks
                                .get(&h)
                                .is_some_and(|&wm| (wm - a.health_norm) >= 0.02))
                })
            })
        });
        let allow_graceful_fade = graceful
            && !any_actor_emergency
            && matches!(scene.phase, ScenePhase::Playing)
            && !scene.last_emitted_bclips.is_empty();

        let mut faded_masks: BTreeSet<(EntityHandle, InternedId)> = BTreeSet::new();
        let mut faded_bclips: BTreeSet<(EntityHandle, InternedId, InternedId)> = BTreeSet::new();
        let mut faded_foot_pins: BTreeSet<(EntityHandle, u32)> = BTreeSet::new();
        let mut faded_pelvis_actors: BTreeSet<EntityHandle> = BTreeSet::new();

        if allow_graceful_fade {
            let mut ik_fade_durations: Vec<(EntityHandle, f32)> = Vec::new();
            for layer in scene.last_emitted_bclips.values() {
                // Position references must be cleared when the common shell is released.
                if layer.bone_mask == hash_canonical_str(crate::manifest::SHARED_ORIGIN_MASK) {
                    continue;
                }
                let dur = if layer.blend_out_sec.is_finite() {
                    layer.blend_out_sec.max(0.0)
                } else {
                    0.0
                };
                // The IK layer on top of this base layer fades over the same duration, even when
                // the base layer itself has already blended out by the time the scene ends.
                if dur > 1e-4 && !ik_fade_durations.iter().any(|&(a, _)| a == layer.actor) {
                    ik_fade_durations.push((layer.actor, dur));
                }
                if dur <= 1e-4 || !layer.weight.is_finite() || layer.weight <= 1e-4 || layer.overrides.is_empty() {
                    continue;
                }
                let has_layered_clip = scene
                    .active_clips
                    .iter()
                    .any(|&(a, m, _, _)| a == layer.actor && m == layer.bone_mask);
                if has_layered_clip {
                    faded_masks.insert((layer.actor, layer.bone_mask));
                }
                let mut ik_pins = Vec::new();
                for (&(a, limb_key), &(limb, target_w, pole_w, pin_w)) in &scene.last_emitted_foot_pins {
                    if a == layer.actor && pin_w.is_finite() && pin_w > 1e-4 && !faded_foot_pins.contains(&(a, limb_key)) {
                        faded_foot_pins.insert((a, limb_key));
                        ik_pins.push((limb, target_w, pole_w, pin_w));
                    }
                }
                let pelvis_offset = if !faded_pelvis_actors.contains(&layer.actor) {
                    scene
                        .last_emitted_pelvis_offsets
                        .get(&layer.actor)
                        .copied()
                        .filter(|&(_, w)| w.is_finite() && w > 1e-4)
                        .inspect(|_| {
                            faded_pelvis_actors.insert(layer.actor);
                        })
                } else {
                    None
                };
                faded_bclips.insert((layer.actor, layer.clip_hash, layer.bone_mask));
                // Replace any stale fade on the same `(actor, bone_mask)` cleanly.
                self.fading_releases
                    .retain(|r| !(r.actor == layer.actor && r.bone_mask == layer.bone_mask));
                self.fading_releases.push(FadingPoseRelease {
                    actor: layer.actor,
                    clip_hash: layer.clip_hash,
                    bone_mask: layer.bone_mask,
                    additive: layer.additive,
                    start_weight: layer.weight.clamp(0.0, 1.0),
                    elapsed_sec: 0.0,
                    duration_sec: dur,
                    overrides: layer.overrides.clone(),
                    stop_layered_bone_mask: has_layered_clip.then_some(layer.bone_mask),
                    ik_pins,
                    pelvis_offset,
                });
            }
            // The pre-expression IK layer rides on top of the base pose: fade it over the same
            // duration instead of letting the zero-out below snap it.
            for (actor, dur) in ik_fade_durations {
                let key = (actor, PRE_EXPR_IK_CLIP_HASH, PRE_EXPR_IK_MASK_HASH);
                let Some(ik_overrides) = scene
                    .last_emitted_ik_overrides
                    .get(&actor)
                    .filter(|o| !o.is_empty())
                else {
                    continue;
                };
                if !scene.active_bclips.contains(&key) {
                    continue;
                }
                faded_bclips.insert(key);
                self.fading_releases.push(FadingPoseRelease {
                    actor,
                    clip_hash: PRE_EXPR_IK_CLIP_HASH,
                    bone_mask: PRE_EXPR_IK_MASK_HASH,
                    additive: false,
                    start_weight: 1.0,
                    elapsed_sec: 0.0,
                    duration_sec: dur,
                    overrides: ik_overrides.clone(),
                    stop_layered_bone_mask: None,
                    ik_pins: Vec::new(),
                    pelvis_offset: None,
                });
            }
        }

        if let ScenePhase::Approaching { mover, tasked_partner, .. } = scene.phase {
            if mover.is_valid() {
                out_cmds.push(SceneCommand::CancelNavigation { actor: mover });
            }
            if tasked_partner.is_valid() {
                out_cmds.push(SceneCommand::CancelNavigation { actor: tasked_partner });
            }
        } else if matches!(scene.phase, ScenePhase::Playing) {
            for &(actor, bone_mask, blend_out_sec, _base_rate) in &scene.active_clips {
                if faded_masks.contains(&(actor, bone_mask)) {
                    continue;
                }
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
            for (&(actor, limb_key), &limb) in &scene.active_ik_pins {
                if faded_foot_pins.contains(&(actor, limb_key)) {
                    continue;
                }
                out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world: [0.0; 3],
                    pole_world: [0.0; 3],
                    weight: 0.0,
                });
            }
            for (&(actor, limb_key), &limb) in &scene.grounding_foot_pins {
                if faded_foot_pins.contains(&(actor, limb_key)) {
                    continue;
                }
                out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world: [0.0; 3],
                    pole_world: [0.0; 3],
                    weight: 0.0,
                });
            }
            for (&(actor, _), &limb) in &scene.spatial_graph_hand_pins {
                out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world: [0.0; 3],
                    pole_world: [0.0; 3],
                    weight: 0.0,
                });
            }
        }

        // Restore separated roots before releasing either shell or pair collision.
        if let Some(exit) = scene.shared_origin_exit {
            if !any_actor_emergency && world.is_some_and(|w| exit.still_bound(w) && exit.clear(w, 0.0)) {
                for (actor, pose) in exit.poses {
                    out_cmds.push(SceneCommand::SetActorRootTransform {
                        actor,
                        position: pose.position,
                        rotation: pose.rotation,
                        no_offset: true,
                    });
                }
            }
        }

        for &actor in &scene.kinematic_shell_actors {
            out_cmds.push(SceneCommand::SetKinematicSceneShell {
                actor,
                enabled: false,
                disable_native_ik: false,
            });
        }
        for &actor in &scene.ped_ik_control_actors {
            out_cmds.push(SceneCommand::SetPedIkControl {
                actor,
                disable_leg_ik: false,
                disable_torso_ik: false,
                disable_head_ik: false,
            });
        }
        for (actor, exprs) in scene.active_driver_expressions {
            for expression in exprs {
                out_cmds.push(SceneCommand::SetFacialExpression {
                    actor,
                    expression,
                    weight: 0.0,
                });
            }
        }
        if let Some(fp) = &self.first_person {
            if scene.role_bindings.values().any(|&a| a == fp.actor) {
                let fp_actor = fp.actor;
                self.first_person = None;
                out_cmds.push(SceneCommand::SetFirstPersonHeadVisibility {
                    actor: fp_actor,
                    visible: true,
                    near_clip_m: 0.15,
                });
            }
        }

        if !faded_pelvis_actors.is_empty() {
            scene
                .active_pelvis_offsets
                .retain(|a| !faded_pelvis_actors.contains(a));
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
        for (actor, clip_hash, bone_mask) in scene.active_bclips {
            if faded_bclips.contains(&(actor, clip_hash, bone_mask)) {
                continue;
            }
            out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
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
                let velocities = collect_actor_tracked_velocities(&scene.inertializers, actor);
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
            let still_in_other_scene = self
                .active
                .values()
                .any(|other| other.role_bindings.values().any(|&h| h == actor));
            if !still_in_other_scene && aborted {
                self.active_morph_weights.remove(&actor);
                self.morph_filters.remove(&actor);
            }
            if !scene.preserve_appearance && !still_in_other_scene {
                if let Some(restored_slots) = self.body_swap_planner.restore_actor(actor) {
                    for (_, orig) in restored_slots {
                        out_cmds.push(SceneCommand::SwapVariation {
                            actor,
                            slot: orig.component_id.min(u32::from(u16::MAX)) as u16,
                            drawable: orig.drawable_id,
                            texture: orig.texture_id,
                        });
                    }
                }
            }
            if !scene.preserve_appearance {
                out_cmds.push(SceneCommand::RestoreActorAppearance {
                    actor,
                    scene: instance_id,
                });
            }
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
        spec: &SceneSpec,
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
        let rate_range = node
            .intensity_rate_range
            .or(spec.intensity_rate_range)
            .unwrap_or(DEFAULT_INTENSITY_RATE_RANGE);
        let rate_scale = intensity_rate_scale_for_range(clamped_intensity, rate_range);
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
        pack_id: &str,
        node: Option<&NodeSpec>,
        kf: &KeyframeSpec,
        snapshot: &ManifestSnapshot,
        world: &WorldSnapshot,
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        roles: &BTreeMap<String, EntityHandle>,
        euphoria_actors: &mut BTreeSet<EntityHandle>,
        attached_props: &mut Vec<(EntityHandle, InternedId)>,
        actor_garments: &mut ActorGarmentMap,
        original_worn_garments: &mut BTreeMap<(EntityHandle, GarmentSlot), (i32, i32, f32)>,
        active_garment_variants: &mut BTreeMap<(EntityHandle, GarmentSlot), GarmentVariantSpec>,
        active_garment_refit: &mut BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
        last_composite_wearables: &mut BTreeMap<EntityHandle, WearableFlags>,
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
                    let mut offset_local = Self::param_vec3(&kf.params, "offset").unwrap_or([
                        Self::param_f32(&kf.params, "offset_x", 0.0),
                        Self::param_f32(&kf.params, "offset_y", 0.0),
                        Self::param_f32(&kf.params, "offset_z", 0.0),
                    ]);
                    let mut rotation_local_euler_deg =
                        Self::param_vec3(&kf.params, "rot_deg").unwrap_or([0.0; 3]);
                    let has_explicit_pose = Vec3::from_array(offset_local).length_squared() >= 1e-8
                        || rotation_local_euler_deg
                            .iter()
                            .any(|a| a.is_finite() && a.abs() > 1e-3);
                    if !has_explicit_pose {
                        let actor_snap = world.actors.iter().find(|a| a.handle == actor);
                        let actor_profile = actor_profiles.get(&actor).map(Arc::as_ref);
                        let matched_socket = node
                            .into_iter()
                            .flat_map(|n| n.all_contact_anchors())
                            .filter(|a| a.source_role == kf.role)
                            .filter_map(|a| {
                                let name = a.source_bone.as_deref()?;
                                snapshot.resolve_socket_for_actor(pack_id, name, actor_profile)
                            })
                            .find(|s| {
                                s.prop_model.as_deref() == Some(prop_str)
                                    || s.prop_dimensions_m.is_some()
                            })
                            .or_else(|| {
                                let pack_prefix = format!("{pack_id}:");
                                snapshot
                                    .sockets
                                    .iter()
                                    .find(|(k, s)| {
                                        !pack_id.is_empty()
                                            && k.starts_with(&pack_prefix)
                                            && s.prop_model.as_deref() == Some(prop_str)
                                    })
                                    .or_else(|| {
                                        snapshot
                                            .sockets
                                            .iter()
                                            .find(|(_, s)| s.prop_model.as_deref() == Some(prop_str))
                                    })
                                    .map(|(_, s)| s)
                            });
                        let measured_prop = world
                            .attached_prop_for(actor, bone_id)
                            .or_else(|| match bone_id {
                                SKEL_R_HAND => world.attached_prop_for(actor, PH_R_HAND),
                                SKEL_L_HAND => world.attached_prop_for(actor, PH_L_HAND),
                                _ => None,
                            })
                            .filter(|p| p.radius_m.is_finite() && p.radius_m > 1e-4);
                        if matched_socket.is_some_and(|s| s.prop_dimensions_m.is_some())
                            || measured_prop.is_some()
                        {
                            let side = if bone_id == SKEL_L_HAND
                                || bone_id == PH_L_HAND
                                || bone_name.contains("_L_")
                                || bone_name.ends_with("_L")
                            {
                                HandSide::Left
                            } else {
                                HandSide::Right
                            };
                            let calibrated_hand =
                                actor_snap.and_then(|a| a.calibrated_hand(side == HandSide::Right));
                            let has_four_phalanx_fingers = actor_snap.is_some_and(|a| {
                                world
                                    .pre_ik_bones_for(a)
                                    .iter()
                                    .any(|&(id, _)| id == SKEL_L_FINGER13 || id == SKEL_R_FINGER13)
                            });
                            let prop_geom = build_prop_geometry_for_socket(
                                matched_socket,
                                measured_prop,
                                prop_str,
                            );
                            let grasp_radii =
                                Self::scale_probe_segment_radii(matched_socket, measured_prop);
                            let archetype = matched_socket
                                .and_then(|s| s.grasp_archetype)
                                .unwrap_or(GraspArchetype::CylinderWrap);
                            let req = GraspRequest {
                                side,
                                archetype,
                                prop: prop_geom,
                                hand_scale: 1.0,
                                grip_pressure: 0.78,
                                has_four_phalanx_fingers,
                            };
                            // A prop that is the probe of a corridor contact is seated where its
                            // holding hand stays clear of the opening (same plan as the corridor).
                            let grasp_drives_tip = matched_socket.is_some_and(|s| {
                                s.grasp_archetype.is_some()
                                    && (measured_prop.is_some() || s.prop_dimensions_m.is_some())
                                    && Vec3::from_array(s.offset_local).length_squared() < 1e-8
                            });
                            let probe_contact = node
                                .into_iter()
                                .filter(|_| grasp_drives_tip)
                                .flat_map(|n| n.all_contact_anchors())
                                .filter(|a| {
                                    a.kind == ContactAnchorKind::CorridorAlign
                                        && a.source_role == kf.role
                                })
                                .find(|a| {
                                    a.source_bone
                                        .as_deref()
                                        .and_then(|name| {
                                            snapshot.resolve_socket_for_actor(
                                                pack_id,
                                                name,
                                                actor_profile,
                                            )
                                        })
                                        .zip(matched_socket)
                                        .is_some_and(|(s, m)| std::ptr::eq(s, m))
                                });
                            let planned = probe_contact.as_ref().and_then(|a| {
                                let dst_h = *roles.get(&a.target_role)?;
                                let dst_actor = world.actors.iter().find(|x| x.handle == dst_h)?;
                                let (plan, _, _) = Self::plan_probe_grip_for_contact(
                                    a,
                                    Self::corridor_anchor_target(a, None),
                                    pack_id,
                                    snapshot,
                                    world,
                                    dst_actor,
                                    actor_profiles.get(&dst_h).map(Arc::as_ref),
                                    matched_socket,
                                    measured_prop,
                                    &req,
                                    None,
                                    &grasp_radii,
                                    calibrated_hand,
                                );
                                Some(plan.grasp)
                            });
                            let grasp_out = planned.unwrap_or_else(|| {
                                synthesize_grasp_with_station(
                                    &req,
                                    None,
                                    &grasp_radii,
                                    calibrated_hand,
                                    matched_socket.and_then(|s| s.grip_station_fraction),
                                    matched_socket.and_then(|s| s.tip_station_m),
                                )
                            });
                            let (final_off, final_rot) =
                                if bone_id == PH_L_HAND || bone_id == PH_R_HAND {
                                    (grasp_out.prop_centroid_in_socket_m, grasp_out.prop_rot_in_socket)
                                } else {
                                    (grasp_out.prop_centroid_in_hand_m, grasp_out.prop_rot_in_hand)
                                };
                            let (rx, ry, rz) = final_rot.to_euler(EulerRot::XYZ);
                            offset_local = final_off;
                            rotation_local_euler_deg =
                                [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()];
                        }
                    }
                    // Only emit `AttachProp` once while the prop is already attached to this actor
                    // so looping nodes with a `time_sec = 0.0` attach keyframe never stack duplicate
                    // live props on every loop wrap.
                    if !attached_props.contains(&(actor, prop_hash)) {
                        attached_props.push((actor, prop_hash));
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
            KeyframeKind::GarmentState => {
                let Some(slot) = kf.garment_slot else {
                    return;
                };
                let Some(target_state) = kf.garment_state else {
                    return;
                };
                let actor_snap = world.actors.iter().find(|a| a.handle == actor);
                let archetype_hash = actor_snap
                    .map(|a| a.archetype_hash)
                    .filter(|&h| h != 0);

                // Track `original_worn_drawable` separately from the current variant drawable so
                // chained `Worn -> Open -> Displaced -> Removed -> Worn` transitions always match
                // the original worn garment rule and cleanly restore on return to `Worn`.
                let (orig_drawable, orig_texture, orig_thickness_mm) = *original_worn_garments
                    .entry((actor, slot))
                    .or_insert_with(|| {
                        let explicit_d = kf
                            .params
                            .get("drawable")
                            .and_then(|v| v.as_integer())
                            .map(|v| v as i32);
                        let explicit_t = kf
                            .params
                            .get("texture")
                            .and_then(|v| v.as_integer())
                            .map(|v| v as i32)
                            .unwrap_or(0);
                        let seed_drawable = explicit_d.unwrap_or(0);
                        if let Some(rule) = snapshot
                            .garments
                            .get_rule(archetype_hash, slot, seed_drawable)
                            .or_else(|| snapshot.garments.get_any_rule_for_slot(archetype_hash, slot))
                        {
                            (rule.worn_drawable_id, explicit_t, rule.worn_thickness_mm)
                        } else {
                            (seed_drawable, explicit_t, 0.0)
                        }
                    });

                let base_rule = snapshot
                    .garments
                    .get_rule(archetype_hash, slot, orig_drawable)
                    .or_else(|| snapshot.garments.get_any_rule_for_slot(archetype_hash, slot));

                let (drawable, texture, thickness_mm, action, refit_mode) =
                    if target_state == GarmentState::Worn {
                        active_garment_variants.remove(&(actor, slot));
                        let action = base_rule.map_or(
                            GarmentActionKind::ComponentSwap {
                                item_hash: 0,
                                drawable_id: orig_drawable,
                                texture_id: orig_texture,
                                drop_as_prop: false,
                            },
                            |r| r.effective_worn_action(orig_texture),
                        );
                        let refit = base_rule
                            .and_then(|r| r.worn_refit_mode)
                            .unwrap_or(GarmentRefitMode::Natural);
                        (orig_drawable, orig_texture, orig_thickness_mm, action, refit)
                    } else {
                        let variant = snapshot
                            .garments
                            .lookup(archetype_hash, slot, orig_drawable, target_state)
                            .or_else(|| {
                                snapshot
                                    .garments
                                    .lookup_any_for_slot(archetype_hash, slot, target_state)
                            });
                        if let Some(var) = variant {
                            active_garment_variants.insert((actor, slot), var.clone());
                            let action = var.effective_action(target_state);
                            let refit = var.refit_mode.unwrap_or(GarmentRefitMode::Natural);
                            (var.drawable_id, var.texture_id, var.thickness_mm, action, refit)
                        } else {
                            active_garment_variants.remove(&(actor, slot));
                            let (t_mm, action) = if target_state == GarmentState::Removed {
                                (
                                    0.0,
                                    // `0` = "the categories the backend maps to this slot".
                                    // The stage knows slots, not engine category hashes.
                                    GarmentActionKind::RemoveCategory {
                                        category_hash: 0,
                                        drop_as_prop: false,
                                    },
                                )
                            } else {
                                (
                                    orig_thickness_mm,
                                    GarmentActionKind::ComponentSwap {
                                        item_hash: 0,
                                        drawable_id: orig_drawable,
                                        texture_id: orig_texture,
                                        drop_as_prop: false,
                                    },
                                )
                            };
                            (orig_drawable, orig_texture, t_mm, action, GarmentRefitMode::Natural)
                        }
                    };

                actor_garments
                    .entry(actor)
                    .or_default()
                    .insert(slot, (target_state, drawable, texture, thickness_mm));
                active_garment_refit.insert((actor, slot), refit_mode);

                out_cmds.push(SceneCommand::SetGarmentState {
                    actor,
                    slot: slot.as_u8(),
                    state: target_state.as_u8(),
                    drawable,
                    texture,
                    thickness_mm,
                });
                out_cmds.push(SceneCommand::ApplyGarmentAction {
                    actor,
                    slot_id: slot.as_u8(),
                    state_id: target_state.as_u8(),
                    action,
                    thickness_mm,
                });

                // Evaluate multi-slot composite wearable coverage across all tracked slots for `actor`.
                let prev_flags = last_composite_wearables
                    .get(&actor)
                    .copied()
                    .unwrap_or_else(|| actor_snap.map_or(WearableFlags::empty(), |a| a.wearables));
                let states_map = garment_thickness_map_for_actor(actor_garments, actor);
                let mut variants_map: BTreeMap<GarmentSlot, &GarmentVariantSpec> = BTreeMap::new();
                for (&(a, s), var) in active_garment_variants.iter() {
                    if a == actor {
                        variants_map.insert(s, var);
                    }
                }
                let computed =
                    GarmentRegistry::compute_composite_wearable_flags(&states_map, &variants_map);

                // Preserve wearable flags for slots not managed by `states_map`, while updating
                // every tracked slot + coverage flag cleanly.
                let mut managed_mask = WearableFlags::empty();
                for &s in states_map.keys() {
                    match s {
                        GarmentSlot::Hat => managed_mask |= WearableFlags::HAT,
                        GarmentSlot::Eyewear => managed_mask |= WearableFlags::GLASSES,
                        GarmentSlot::Mask => managed_mask |= WearableFlags::MASK,
                        GarmentSlot::Outerwear => {
                            managed_mask |= WearableFlags::JACKET | WearableFlags::EXPOSED_TORSO;
                        }
                        GarmentSlot::Top | GarmentSlot::UnderTop => {
                            managed_mask |= WearableFlags::EXPOSED_TORSO;
                        }
                        GarmentSlot::Bottom | GarmentSlot::UnderBottom => {
                            managed_mask |= WearableFlags::EXPOSED_LOWER;
                        }
                        GarmentSlot::Gloves => managed_mask |= WearableFlags::GLOVES,
                        GarmentSlot::Footwear | GarmentSlot::Accessory => {}
                    }
                }
                let preserved = WearableFlags::from_bits_retain(
                    prev_flags.bits() & !managed_mask.bits(),
                );
                let next_flags = preserved | computed;
                last_composite_wearables.insert(actor, next_flags);

                for (wearable, equipped) in
                    GarmentRegistry::diff_composite_wearable_flags(prev_flags, next_flags)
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
        preserve_appearance: bool,
        node: &NodeSpec,
        pack_id: &str,
        ov: Option<&PartialOverrideSpec>,
        snapshot: &ManifestSnapshot,
        world: &WorldSnapshot,
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        elapsed_sec: f32,
        fired: &mut BTreeSet<usize>,
        fired_override: &mut BTreeSet<usize>,
        roles: &BTreeMap<String, EntityHandle>,
        euphoria_actors: &mut BTreeSet<EntityHandle>,
        attached_props: &mut Vec<(EntityHandle, InternedId)>,
        actor_garments: &mut ActorGarmentMap,
        original_worn_garments: &mut BTreeMap<(EntityHandle, GarmentSlot), (i32, i32, f32)>,
        active_garment_variants: &mut BTreeMap<(EntityHandle, GarmentSlot), GarmentVariantSpec>,
        active_garment_refit: &mut BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
        last_composite_wearables: &mut BTreeMap<EntityHandle, WearableFlags>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        for (idx, kf) in node.keyframes.iter().enumerate() {
            if fired.contains(&idx) || elapsed_sec < kf.time_sec {
                continue;
            }
            fired.insert(idx);
            if preserve_appearance
                && matches!(kf.kind, KeyframeKind::VariationSwap | KeyframeKind::GarmentState)
            {
                continue;
            }
            Self::emit_single_keyframe(
                scene_id,
                pack_id,
                Some(node),
                kf,
                snapshot,
                world,
                actor_profiles,
                roles,
                euphoria_actors,
                attached_props,
                actor_garments,
                original_worn_garments,
                active_garment_variants,
                active_garment_refit,
                last_composite_wearables,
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
                        pack_id,
                        Some(node),
                        kf,
                        snapshot,
                        world,
                        actor_profiles,
                        roles,
                        euphoria_actors,
                        attached_props,
                        actor_garments,
                        original_worn_garments,
                        active_garment_variants,
                        active_garment_refit,
                        last_composite_wearables,
                        out_cmds,
                    );
                }
            }
        }
    }

    fn emit_cloth_colliders(
        posture: PostureState,
        roles: &BTreeMap<String, EntityHandle>,
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        actor_garments: &ActorGarmentMap,
        active_garment_refit: &BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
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
                posture,
                bones: world.bones_for(actor_snap).to_vec(),
                ik_pins_applied: Vec::new(),
                pelvis_offset_m: [0.0; 3],
            };
            let profile = actor_profiles.get(&actor).map(Arc::as_ref);
            let refit_mode = effective_refit_for_actor(active_garment_refit, actor, profile);
            let thickness_map = garment_thickness_map_for_actor(actor_garments, actor);
            let vol = resolve_body_volume_for_actor(
                &rig,
                actor_snap.skeleton,
                profile,
                refit_mode,
                (!thickness_map.is_empty()).then_some(&thickness_map),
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
        scene_id: SceneInstanceId,
        node: &NodeSpec,
        ov: Option<&PartialOverrideSpec>,
        snapshot: &ManifestSnapshot,
        pack_id: Option<&str>,
        elapsed_sec: f32,
        total_elapsed_sec: f32,
        delta_sec: f32,
        has_outgoing_edge: bool,
        roles: &BTreeMap<String, EntityHandle>,
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        world: &WorldSnapshot,
        clips: &BclipLibrary,
        pinned: Option<&SharedPair>,
        paired_fit: &mut Option<crate::shared_fit::FitSample>,
        active_bclips: &mut Vec<(EntityHandle, InternedId, InternedId)>,
        attached_props: &mut Vec<(EntityHandle, InternedId)>,
        prev_bclip_times: &mut BTreeMap<(EntityHandle, InternedId), f32>,
        fired_bclip_markers: &mut Vec<FiredBclipMarker>,
        inertializers: &mut BTreeMap<(EntityHandle, InternedId), ActorInertializer>,
        prev_bclip_poses: &mut BTreeMap<(EntityHandle, InternedId), Vec<BonePoseOverride>>,
        last_emitted_bclips: &mut BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer>,
        outgoing_bclip_crossfade: &mut Option<OutgoingBclipCrossfade>,
        phase_warp_profile: PhaseWarpProfile,
        intensity: f32,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> f32 {
        if let Some(cf) = outgoing_bclip_crossfade.as_mut() {
            if delta_sec.is_finite() && delta_sec > 0.0 {
                cf.elapsed_sec += delta_sec;
            }
        }
        let mut claimed_crossfade_keys: BTreeSet<(EntityHandle, InternedId)> = BTreeSet::new();
        let mut max_crossfade_dur = outgoing_bclip_crossfade
            .as_ref()
            .map_or(0.0f32, |cf| cf.duration_sec);

        *paired_fit = node.paired_hands.as_ref().map(|_| crate::shared_fit::FitSample {
            time: elapsed_sec * node.clips.first().map_or(1.0, |c| c.rate),
            status: crate::shared_fit::FitStatus::LayerUnavailable,
        });
        let pair = shared_samples(node, pinned, roles, world, Some(actor_profiles));
        if pinned.is_some() && pair.is_none() {
            return 0.0;
        }
        let mut emitted = [None; 2];
        let mut emit_clip = |clip: &ClipSpec| {
            let Some(bclip_path) = &clip.bclip_path else {
                return;
            };
            let pair = pair.map(|[a, b]| if clip.role == node.clips[0].role { [a, b] } else { [b, a] });
            let bclip = if let Some([own, _]) = pair {
                own.clip
            } else if let Some(clip) = clips.get_for_pack(pack_id, bclip_path) {
                clip.as_ref()
            } else {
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
            let clip_looping = node.looping && bclip.header.flags.contains(BclipFlags::LOOPING);
            let raw_time = elapsed_sec * clip.rate;
            let sample_time = if pinned.is_some() && elapsed_sec >= node.duration_sec {
                // Header milliseconds may round up relative to the manifest duration.
                dur
            } else if phase_warp_profile != PhaseWarpProfile::Linear && dur > 0.0 {
                let raw_phase = raw_time / dur;
                let u = if !raw_phase.is_finite() {
                    0.0
                } else if clip_looping {
                    raw_phase.rem_euclid(1.0)
                } else {
                    raw_phase.clamp(0.0, 1.0)
                };
                warp_phase(u, phase_warp_profile, intensity) * dur
            } else {
                raw_time
            };
            let mut sampled = bclip.sample_with_looping(sample_time, clip_looping);
            let clip_hash = if clip.anim_clip.is_empty() {
                hash_canonical_str(bclip_path)
            } else {
                joaat(&clip.anim_clip) as u64
            };
            let target_actor = world.actors.iter().find(|a| a.handle == actor);
            let mut entry_guard = None;
            if clip.bone_mask == crate::manifest::SHARED_ORIGIN_MASK {
                let Some(reference) = PairReference::read(bclip) else { return };
                if let Some([own, other]) = pair {
                    entry_guard = crate::shared_fit::fit(&mut sampled.bone_poses, own, other, sample_time, clip_looping)
                        .map(|guard| (guard, reference.heading));
                }
                reference.localize(&mut sampled.bone_poses);
            } else if let Some(src_mm) = bclip.header.source_pelvis_height_mm() {
                if let Some(target_actor) = target_actor {
                    let target_pelvis_mm = actor_profiles
                        .get(&actor)
                        .map_or(target_actor.skeleton.pelvis_height_mm, |p| {
                            p.effective_metrics.pelvis_height_mm
                        });
                    for ov in &mut sampled.bone_poses {
                        if ov.bone_id == SKEL_PELVIS {
                            if let Some(t) = ov.local_translation.as_mut() {
                                *t = scale_pelvis_translation_for_metrics(
                                    *t,
                                    Some(src_mm),
                                    target_pelvis_mm,
                                );
                            }
                        }
                    }
                }
            }
            let actor_root = target_actor.map_or(TransformPod::IDENTITY, |a| a.root);

            // Wire `Bclip::markers` (AudioCue, PropAttach, Event, Hit, Parry) at sample crossings.
            let prev_t = prev_bclip_times.get(&(actor, clip_hash)).copied();
            fire_crossed_bclip_markers(
                actor,
                scene_id,
                actor_root.position,
                &bclip.markers,
                prev_t,
                sampled.time_sec,
                clip_looping,
                Some(attached_props),
                fired_bclip_markers,
                out_cmds,
            );
            if let Some(sample) = paired_fit.as_mut() {
                sample.time = sampled.time_sec;
            }
            prev_bclip_times.insert((actor, clip_hash), sampled.time_sec);

            // Integrate root motion over clip time `[prev_t, sampled.time_sec]` so root speed
            // follows clip time & playback rate rather than tick FPS.
            if let Some(rm) =
                bclip.integrate_root_motion_interval(prev_t, sampled.time_sec, clip_looping)
                    .filter(|_| clip.bone_mask != crate::manifest::SHARED_ORIGIN_MASK)
            {
                if let Some(next_root) = integrate_root_motion_delta(actor_root, rm) {
                    out_cmds.push(SceneCommand::SetActorRootTransform {
                        actor,
                        position: next_root.position,
                        rotation: next_root.rotation,
                        no_offset: true,
                    });
                }
            }

            let mask_spec = resolve_bone_mask(snapshot, pack_id, &clip.bone_mask);
            let filtered_overrides = filter_pose_overrides_by_mask(sampled.bone_poses, mask_spec);
            let bone_mask = hash_canonical_str(&clip.bone_mask);
            let additive = bclip.header.flags.contains(BclipFlags::ADDITIVE)
                || mask_spec.is_some_and(|m| m.mode == BoneMaskMode::Additive);
            let layer_key = bclip_layer_key(bone_mask, additive);
            let inertializer = inertializers.entry((actor, layer_key)).or_default();
            let mut inertialized_overrides = if pair.is_some() && node.inertialize_half_life_sec.is_none() {
                inertializer.apply_with_upper_body_half_life(&filtered_overrides, delta_sec, Some(0.36))
            } else {
                inertializer.apply_and_advance(&filtered_overrides, delta_sec)
            };

            if inertializer.is_active() {
                if let Some((guard, heading)) = entry_guard {
                    guard.constrain(&mut inertialized_overrides, heading);
                }
            }

            if let Some([own, _]) = pair.filter(|_| {
                node.posture_for_role(&clip.role) == Some(PostureState::Standing)
            }) {
                crate::shared_fit::clear_floor(&mut inertialized_overrides, own.metrics);
            }

            // Hold full weight at the end of a non-looping node that transitions into a successor
            // stage so the pose never dips toward the game's base pose before the edge fires.
            // A shared take has no successor. Its final frame must remain visible
            // until the next dispatch releases both layers together.
            let effective_blend_out_sec = if pair.is_some() || (!node.looping && has_outgoing_edge) {
                0.0
            } else {
                clip.blend_out_sec
            };

            let (blended_overrides, weight) = if let Some(cf) = outgoing_bclip_crossfade.as_ref() {
                if let Some(out_layer) = cf
                    .layers
                    .get(&(actor, bone_mask))
                    .filter(|l| l.additive == additive)
                {
                    claimed_crossfade_keys.insert((actor, bone_mask));
                    let cf_dur = cf.duration_sec.max(clip.blend_in_sec);
                    max_crossfade_dur = max_crossfade_dur.max(cf_dur);
                    let alpha = if cf_dur > 1e-4 {
                        smootherstep01(cf.elapsed_sec / cf_dur)
                    } else {
                        1.0
                    };
                    let pose = if alpha < 1.0 - 1e-5 {
                        blend_bone_pose_overrides(
                            &out_layer.overrides,
                            &inertialized_overrides,
                            alpha,
                        )
                    } else {
                        inertialized_overrides
                    };
                    let w_in_node = compute_clip_blend_weight(
                        total_elapsed_sec,
                        elapsed_sec,
                        Some(node.duration_sec),
                        0.0,
                        effective_blend_out_sec,
                        node.looping,
                    );
                    let w = (out_layer.weight * (1.0 - alpha) + w_in_node * alpha).clamp(0.0, 1.0);
                    (pose, w)
                } else {
                    let w = compute_clip_blend_weight(
                        total_elapsed_sec,
                        elapsed_sec,
                        Some(node.duration_sec),
                        clip.blend_in_sec,
                        effective_blend_out_sec,
                        node.looping,
                    );
                    (inertialized_overrides, w)
                }
            } else {
                let w = compute_clip_blend_weight(
                    total_elapsed_sec,
                    elapsed_sec,
                    Some(node.duration_sec),
                    clip.blend_in_sec,
                    effective_blend_out_sec,
                    node.looping,
                );
                (inertialized_overrides, w)
            };

            let weight = if pair.is_some() && elapsed_sec >= node.duration_sec {
                1.0
            } else {
                weight
            };
            // A partially weighted layer mixes with an unknown native pose.
            // Wait until both actors have full authority over their chains.
            if let (Some(hands), Some([own, _])) = (&node.paired_hands, pair.filter(|_| weight == 1.0)) {
                let index = usize::from(clip.role != hands.role);
                if let (Some((side, offset)), Some(reference)) =
                    (hands.marker(&clip.role), PairReference::read(own.clip))
                {
                    emitted[index] = Some((out_cmds.len(), sampled.time_sec, crate::shared_fit::HandFrame {
                        metrics: own.metrics, origin: reference.xy, heading: reference.heading,
                        side, offset: Vec3::from_array(offset),
                    }));
                }
            }
            prev_bclip_poses.insert((actor, layer_key), blended_overrides.clone());
            if !active_bclips.contains(&(actor, clip_hash, bone_mask)) {
                active_bclips.push((actor, clip_hash, bone_mask));
            }
            last_emitted_bclips.insert(
                (actor, bone_mask),
                EmittedBclipLayer {
                    actor,
                    clip_hash,
                    bone_mask,
                    additive,
                    weight,
                    blend_out_sec: clip.blend_out_sec,
                    overrides: blended_overrides.clone(),
                },
            );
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

        let mut paired_contact = 0.0;
        // Marker events can separate these commands. Fit only this frame's pair,
        // then mirror the accepted rotations into both existing history buffers.
        if let (Some(hands), Some(sample), [Some((i, time, a)), Some((j, other_time, b))]) =
            (&node.paired_hands, paired_fit, emitted)
        {
            if let Ok([SceneCommand::ApplyBonePoseOverrides { actor: ha, bone_mask: ma, overrides: pa, .. },
                       SceneCommand::ApplyBonePoseOverrides { actor: hb, bone_mask: mb, overrides: pb, .. }])
                = out_cmds.get_disjoint_mut([i, j])
            {
                let fitted = (ha != hb && time == other_time)
                    .then(|| crate::shared_fit::fit_hands(hands, time, [a, b], pa, pb, &mut sample.status))
                    .flatten();
                if let Some(weight) = fitted {
                    paired_contact = weight;
                    for (actor, mask, poses) in [(*ha, *ma, pa), (*hb, *mb, pb)] {
                        if let Some(layer) = last_emitted_bclips.get_mut(&(actor, mask)) {
                            layer.overrides.copy_from_slice(poses);
                        }
                        if let Some(prev) = prev_bclip_poses.get_mut(&(actor, bclip_layer_key(mask, false))) {
                            prev.copy_from_slice(poses);
                        }
                    }
                }
            }
        }

        // Fade out any outgoing layers from the previous stage not replaced by an incoming clip.
        let mut clear_crossfade = false;
        if let Some(cf) = outgoing_bclip_crossfade.as_ref() {
            for (&(actor, bone_mask), out_layer) in &cf.layers {
                if claimed_crossfade_keys.contains(&(actor, bone_mask)) {
                    continue;
                }
                let cf_dur = cf.duration_sec.max(out_layer.blend_out_sec);
                max_crossfade_dur = max_crossfade_dur.max(cf_dur);
                let alpha = if cf_dur > 1e-4 {
                    smootherstep01(cf.elapsed_sec / cf_dur)
                } else {
                    1.0
                };
                let rem_w = (out_layer.weight * (1.0 - alpha)).clamp(0.0, 1.0);
                if rem_w > 1e-4 {
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash: out_layer.clip_hash,
                        bone_mask,
                        additive: out_layer.additive,
                        weight: rem_w,
                        overrides: out_layer.overrides.clone(),
                    });
                } else {
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash: out_layer.clip_hash,
                        bone_mask,
                        additive: out_layer.additive,
                        weight: 0.0,
                        overrides: Vec::new(),
                    });
                }
            }
            if cf.elapsed_sec >= max_crossfade_dur {
                clear_crossfade = true;
            }
        }
        if clear_crossfade {
            *outgoing_bclip_crossfade = None;
        }
        paired_contact
    }

    /// Emit natural resting finger curls (`__backlot_relaxed_hands`) for any actor hand driven by a
    /// non-additive `.bclip` (`SKEL_{L,R}_Hand`) that has no authored finger tracks and no active
    /// prop grasp or body-wrap finger override on this tick.
    fn emit_relaxed_hand_defaults(
        world: &WorldSnapshot,
        last_emitted_bclips: &BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer>,
        active_bclips: &mut Vec<(EntityHandle, InternedId, InternedId)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let mut claimed_hands: BTreeSet<(EntityHandle, bool)> = BTreeSet::new();
        for cmd in out_cmds.iter() {
            if let SceneCommand::ApplyBonePoseOverrides {
                actor,
                weight,
                overrides,
                ..
            } = cmd
            {
                if *weight > 1e-4 {
                    for ov in overrides {
                        if let Some(side) = finger_bone_hand_side(ov.bone_id) {
                            claimed_hands.insert((*actor, matches!(side, HandSide::Left)));
                        }
                    }
                }
            }
        }

        let mut actor_hands: BTreeMap<EntityHandle, (f32, f32)> = BTreeMap::new();
        for layer in last_emitted_bclips.values() {
            if layer.additive || layer.weight <= 1e-4 {
                continue;
            }
            let has_l = layer.overrides.iter().any(|ov| ov.bone_id == SKEL_L_HAND)
                && layer.overrides.iter().any(|ov| ov.bone_id == SKEL_L_FOREARM);
            let has_r = layer.overrides.iter().any(|ov| ov.bone_id == SKEL_R_HAND)
                && layer.overrides.iter().any(|ov| ov.bone_id == SKEL_R_FOREARM);
            if has_l || has_r {
                let entry = actor_hands.entry(layer.actor).or_insert((0.0, 0.0));
                if has_l {
                    entry.0 = entry.0.max(layer.weight);
                }
                if has_r {
                    entry.1 = entry.1.max(layer.weight);
                }
            }
        }

        let relaxed_clip_hash = hash_canonical_str("__backlot_relaxed_hands:clip");
        let relaxed_mask_hash = hash_canonical_str("__backlot_relaxed_hands");
        let mut emitted_actors: BTreeSet<EntityHandle> = BTreeSet::new();

        for (actor, (w_l, w_r)) in actor_hands {
            let need_l = w_l > 1e-4 && !claimed_hands.contains(&(actor, true));
            let need_r = w_r > 1e-4 && !claimed_hands.contains(&(actor, false));
            if !need_l && !need_r {
                continue;
            }
            let has_four_phalanx = world
                .actors
                .iter()
                .find(|a| a.handle == actor)
                .is_some_and(|a| {
                    world
                        .bones_for(a)
                        .iter()
                        .any(|&(id, _)| id == SKEL_L_FINGER13 || id == SKEL_R_FINGER13)
                });
            let mut overrides = Vec::with_capacity(38);
            if need_l {
                overrides.extend(synthesize_relaxed_hand_overrides(
                    HandSide::Left,
                    has_four_phalanx,
                ));
            }
            if need_r {
                overrides.extend(synthesize_relaxed_hand_overrides(
                    HandSide::Right,
                    has_four_phalanx,
                ));
            }
            let eff_w = if need_l && need_r {
                w_l.max(w_r)
            } else if need_l {
                w_l
            } else {
                w_r
            };
            let layer_key = (actor, relaxed_clip_hash, relaxed_mask_hash);
            if !active_bclips.contains(&layer_key) {
                active_bclips.push(layer_key);
            }
            emitted_actors.insert(actor);
            out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash: relaxed_clip_hash,
                bone_mask: relaxed_mask_hash,
                additive: false,
                weight: eff_w.clamp(0.0, 1.0),
                overrides,
            });
        }

        // Fade out `__backlot_relaxed_hands` immediately for any actor whose hands were newly
        // claimed by a prop grasp or body-contact finger wrap.
        active_bclips.retain(|&(actor, clip_h, mask_h)| {
            if clip_h == relaxed_clip_hash
                && mask_h == relaxed_mask_hash
                && !emitted_actors.contains(&actor)
            {
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash: relaxed_clip_hash,
                    bone_mask: relaxed_mask_hash,
                    additive: false,
                    weight: 0.0,
                    overrides: Vec::new(),
                });
                false
            } else {
                true
            }
        });
    }

    /// Whether the commands already emitted this tick move `actor`'s hip joints away from the
    /// animated pose: an active `SetPelvisOffset`, or an active `SetSixDofEffector` sourced on the
    /// axial chain (pelvis, spine, neck or head), all of which the full-body solve resolves by
    /// translating or rotating the pelvis. The last command per channel wins, matching how
    /// consumers apply them. Allocation-free (scans the tick's command slice in reverse).
    fn tick_cmds_move_actor_hips(cmds: &[SceneCommand], actor: EntityHandle) -> bool {
        const AXIAL: [u16; 7] = [
            SKEL_PELVIS,
            SKEL_SPINE0,
            SKEL_SPINE1,
            SKEL_SPINE2,
            SKEL_SPINE3,
            SKEL_NECK_1,
            SKEL_HEAD,
        ];
        let mut seen = [false; AXIAL.len()];
        let mut offset_seen = false;
        for cmd in cmds.iter().rev() {
            match cmd {
                SceneCommand::SetPelvisOffset {
                    actor: a,
                    delta_world,
                    weight,
                } if *a == actor && !offset_seen => {
                    offset_seen = true;
                    if weight.is_finite()
                        && *weight > 1e-4
                        && delta_world.iter().any(|v| v.is_finite() && v.abs() > 1e-5)
                    {
                        return true;
                    }
                }
                SceneCommand::SetSixDofEffector {
                    actor: a,
                    source_bone_id,
                    position_weight,
                    orientation_weight,
                    ..
                } if *a == actor => {
                    let Some(slot) = AXIAL.iter().position(|b| b == source_bone_id) else {
                        continue;
                    };
                    if seen[slot] {
                        continue;
                    }
                    seen[slot] = true;
                    let active = |w: f32| w.is_finite() && w > 1e-4;
                    if active(*position_weight) || active(*orientation_weight) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_level0_grounding_and_ik_control(
        canonical: Option<&CanonicalClips<'_>>,
        node: &NodeSpec,
        ov: Option<&PartialOverrideSpec>,
        snapshot: &ManifestSnapshot,
        pack_id: Option<&str>,
        elapsed_sec: f32,
        delta_sec: f32,
        pair_align_active: bool,
        staged_surface_height_m: f32,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        clips: Option<&BclipLibrary>,
        ground_probes: Option<&BTreeMap<EntityHandle, [Option<WorldProbeHit>; 4]>>,
        foot_lock_cache: &mut FootLockCache,
        active_ik_pins: &BTreeMap<(EntityHandle, u32), LimbSlot>,
        scene_cmds_start: usize,
        active_pelvis_offsets: &mut BTreeSet<EntityHandle>,
        grounding_states: &mut BTreeMap<EntityHandle, ActorGroundingState>,
        grounding_foot_pins: &mut BTreeMap<(EntityHandle, u32), LimbSlot>,
        last_emitted_foot_pins: &mut EmittedFootPinMap,
        last_emitted_pelvis_offsets: &mut BTreeMap<EntityHandle, ([f32; 3], f32)>,
        kinematic_shell_actors: &BTreeSet<EntityHandle>,
        ped_ik_control_actors: &mut BTreeSet<EntityHandle>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if world.actors.is_empty() {
            return;
        }
        let eff_clips = Self::resolve_effective_clips(node, ov);
        let mut next_ground_pins: BTreeMap<(EntityHandle, u32), LimbSlot> = BTreeMap::new();

        for (role, &actor_h) in roles {
            let Some(actor_snap) = world.actors.iter().find(|a| a.handle == actor_h) else {
                continue;
            };
            let role_posture_spec = node.role_posture_spec(role);
            let posture = node.posture_for_role(role).unwrap_or(PostureState::Standing);
            let bones = world.pre_ik_bones_for(actor_snap);
            let actor_probes = ground_probes.and_then(|m| m.get(&actor_h));

            // Compute cached auto `foot_lock` alphas if role has an active `.bclip`.
            let mut curve_alphas = None;
            let mut curve_blend_in_sec = 0.0f32;
            let mut role_masks = Vec::new();
            for clip in &eff_clips {
                if clip.role != *role {
                    continue;
                }
                let mask = resolve_bone_mask(snapshot, pack_id, &clip.bone_mask);
                role_masks.push(mask);
                if curve_alphas.is_none() {
                    if let (Some(bclip_path), Some(lib)) = (&clip.bclip_path, clips) {
                        if let Some(bclip) = lib.get_for_pack(pack_id, bclip_path) {
                            let curve = foot_lock_cache.get_or_extract(
                                bclip,
                                actor_snap.skeleton,
                                Some(posture),
                            );
                            let looping =
                                node.looping && bclip.header.flags.contains(BclipFlags::LOOPING);
                            curve_alphas = Some(curve.sample(elapsed_sec * clip.rate, looping));
                            curve_blend_in_sec = if clip.blend_in_sec.is_finite() {
                                clip.blend_in_sec.max(0.0)
                            } else {
                                0.0
                            };
                        }
                    }
                }
            }

            let l_owned_by_l2 =
                active_ik_pins.contains_key(&(actor_h, LimbSlot::LeftFoot as u32));
            let r_owned_by_l2 =
                active_ik_pins.contains_key(&(actor_h, LimbSlot::RightFoot as u32));
            let role_owns_legs = should_disable_native_leg_ik(&role_masks, false);
            let l_was_pinned =
                grounding_foot_pins.contains_key(&(actor_h, LimbSlot::LeftFoot as u32));
            let r_was_pinned =
                grounding_foot_pins.contains_key(&(actor_h, LimbSlot::RightFoot as u32));
            let hips_driven = Self::tick_cmds_move_actor_hips(
                out_cmds.get(scene_cmds_start..).unwrap_or(&[]),
                actor_h,
            );

            let mut l0_active_foot = false;
            // A reference pair owns even planted feet and pelvis height. Retain IK arbitration.
            let authored = eff_clips.iter().any(|c| {
                c.role == *role && c.bone_mask == crate::manifest::SHARED_ORIGIN_MASK
            });
            if !authored && (actor_probes.is_some() || !bones.is_empty()) {
                let state = grounding_states.entry(actor_h).or_default();
                let effective_curve_alphas = if pair_align_active {
                    // Never lock boots to pre-alignment world coords while `PairAlignBlend` is
                    // smoothly orienting/gliding actors into Stage-2 face-to-face alignment.
                    state.blend_in_completed = false;
                    Some((0.0, 0.0))
                } else if let Some((al, ar)) = curve_alphas {
                    if curve_blend_in_sec > 1e-4 {
                        let safe_elapsed = if elapsed_sec.is_finite() {
                            elapsed_sec.max(0.0)
                        } else {
                            0.0
                        };
                        if !l_was_pinned && !r_was_pinned && safe_elapsed < curve_blend_in_sec {
                            state.blend_in_completed = false;
                        }
                        if state.blend_in_completed {
                            Some((al, ar))
                        } else if safe_elapsed < curve_blend_in_sec {
                            Some((0.0, 0.0))
                        } else {
                            let latch_ramp =
                                smootherstep01((safe_elapsed - curve_blend_in_sec) / 0.05)
                                    .clamp(0.15, 1.0);
                            if latch_ramp >= 1.0 - 1e-4 {
                                state.blend_in_completed = true;
                            }
                            Some((al * latch_ramp, ar * latch_ramp))
                        }
                    } else {
                        Some((al, ar))
                    }
                } else {
                    None
                };
                // Use the same fresh clip frame as Stage 1. The pre-IK snapshot
                // can still carry the previous tick's solved ankle rotation.
                let feet = canonical
                    .and_then(|clips| clips.pelvis(actor_snap, roles, out_cmds))
                    .and_then(|frame| {
                        let parent = actor_snap.root.rotation_quat() * frame.pelvis_rotation?;
                        Some(frame.feet_relative.map(|foot| foot.map(|q| parent * q)))
                    })
                    .unwrap_or_default();
                let sol = state.solve_with_foot_rotations(
                    actor_snap,
                    bones,
                    posture,
                    effective_curve_alphas,
                    actor_probes,
                    Some(world),
                    delta_sec,
                    feet,
                );
                let kneel_sol = (posture == PostureState::Kneeling)
                    .then(|| world.world_perception.terrain_for(actor_h))
                    .flatten()
                    .map(|tp| solve_kneeling_terrain_adaptation(actor_snap, bones, tp))
                    .filter(|ks| ks.valid);

                let lf_anim = bones
                    .iter()
                    .find_map(|&(id, tf)| (id == SKEL_L_FOOT).then_some(tf.position_vec3()));
                let rf_anim = bones
                    .iter()
                    .find_map(|&(id, tf)| (id == SKEL_R_FOOT).then_some(tf.position_vec3()));

                // Hip hold: when this tick already moves the actor's hips (pelvis offset or a
                // pelvis/spine/neck/head-sourced effector), every foot the clip's foot-lock curve
                // marks as planted is pinned NOW, even while blend-in or pair alignment still
                // defers the world latch. The hold target is the latched plant when latched, else
                // the animated foot, so the pin cancels only the hip-induced swing and never
                // locks the foot to stale pre-blend coordinates.
                let (hold_l, hold_r) = match (hips_driven, curve_alphas) {
                    (true, Some((al, ar))) => {
                        let elig = sol.posture_foot_lock_eligibility.clamp(0.0, 1.0);
                        let hold = |a: f32| {
                            let w = if a.is_finite() { a.clamp(0.0, 1.0) * elig } else { 0.0 };
                            if w > 0.05 {
                                w
                            } else {
                                0.0
                            }
                        };
                        (hold(al), hold(ar))
                    }
                    _ => (0.0, 0.0),
                };
                let approach = |limb: LimbSlot, goal, latched: bool, was_pinned: bool| {
                    if canonical.is_none() || !was_pinned || latched || pair_align_active
                        || state.blend_in_completed || actor_probes.is_some() || kneel_sol.is_some()
                    {
                        return goal;
                    }
                    let planted = match (curve_alphas, limb) {
                        (Some((l, _)), LimbSlot::LeftFoot) => l,
                        (Some((_, r)), LimbSlot::RightFoot) => r,
                        _ => 0.0,
                    };
                    if planted > 0.05 {
                        if let Some((_, prev, _, _)) = last_emitted_foot_pins.get(&(actor_h, limb as u32)) {
                            return approach_plant(goal, *prev, delta_sec, curve_blend_in_sec - elapsed_sec);
                        }
                    }
                    goal
                };
                let left_target = match sol.left_foot_target {
                    Some((t, p, w)) => Some((t, p, w.max(hold_l))),
                    None if hold_l > 0.0 && kneel_sol.is_none() => {
                        Some((sol.left_foot_hold.0, sol.left_foot_hold.1, hold_l))
                    }
                    None => None,
                };
                let right_target = match sol.right_foot_target {
                    Some((t, p, w)) => Some((t, p, w.max(hold_r))),
                    None if hold_r > 0.0 && kneel_sol.is_none() => {
                        Some((sol.right_foot_hold.0, sol.right_foot_hold.1, hold_r))
                    }
                    None => None,
                };

                let left_target = left_target.map(|(t, p, w)| {
                    (approach(LimbSlot::LeftFoot, t, state.latch_l.latched, l_was_pinned), p, w)
                });
                let right_target = right_target.map(|(t, p, w)| {
                    (approach(LimbSlot::RightFoot, t, state.latch_r.latched, r_was_pinned), p, w)
                });
                if !l_owned_by_l2 {
                    if let Some((mut target_world, mut pole_world, weight)) = left_target {
                        if let Some(ks) = kneel_sol.as_ref() {
                            if let Some(l_shin) = ks.left_shin_target {
                                target_world = l_shin;
                            }
                            if let Some(l_knee) = ks.left_knee_target {
                                pole_world = l_knee;
                            }
                        }
                        let l_needs_lock = actor_probes.is_some()
                            || l_was_pinned
                            || hold_l > 0.0
                            || kneel_sol.is_some()
                            || (curve_alphas.is_some() && role_owns_legs);
                        let emit_l = if l_needs_lock {
                            weight > 1e-4
                        } else {
                            sol.left_anti_clip_pushback_m > 1e-4
                        };
                        if emit_l {
                            next_ground_pins
                                .insert((actor_h, LimbSlot::LeftFoot as u32), LimbSlot::LeftFoot);
                            last_emitted_foot_pins.insert(
                                (actor_h, LimbSlot::LeftFoot as u32),
                                (LimbSlot::LeftFoot, target_world, pole_world, weight),
                            );
                            l0_active_foot = true;
                            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                                actor: actor_h,
                                limb: LimbSlot::LeftFoot,
                                target_world,
                                pole_world,
                                weight,
                            });
                        }
                    } else if let Some(ks) = kneel_sol.as_ref() {
                        if let Some(l_shin) = ks.left_shin_target {
                            let pole_world = ks.left_knee_target.unwrap_or(l_shin);
                            next_ground_pins
                                .insert((actor_h, LimbSlot::LeftFoot as u32), LimbSlot::LeftFoot);
                            last_emitted_foot_pins.insert(
                                (actor_h, LimbSlot::LeftFoot as u32),
                                (LimbSlot::LeftFoot, l_shin, pole_world, 0.85),
                            );
                            l0_active_foot = true;
                            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                                actor: actor_h,
                                limb: LimbSlot::LeftFoot,
                                target_world: l_shin,
                                pole_world,
                                weight: 0.85,
                            });
                        }
                    }
                }
                if !r_owned_by_l2 {
                    if let Some((mut target_world, mut pole_world, weight)) = right_target {
                        if let Some(ks) = kneel_sol.as_ref() {
                            if let Some(r_shin) = ks.right_shin_target {
                                target_world = r_shin;
                            }
                            if let Some(r_knee) = ks.right_knee_target {
                                pole_world = r_knee;
                            }
                        }
                        let r_needs_lock = actor_probes.is_some()
                            || r_was_pinned
                            || hold_r > 0.0
                            || kneel_sol.is_some()
                            || (curve_alphas.is_some() && role_owns_legs);
                        let emit_r = if r_needs_lock {
                            weight > 1e-4
                        } else {
                            sol.right_anti_clip_pushback_m > 1e-4
                        };
                        if emit_r {
                            next_ground_pins
                                .insert((actor_h, LimbSlot::RightFoot as u32), LimbSlot::RightFoot);
                            last_emitted_foot_pins.insert(
                                (actor_h, LimbSlot::RightFoot as u32),
                                (LimbSlot::RightFoot, target_world, pole_world, weight),
                            );
                            l0_active_foot = true;
                            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                                actor: actor_h,
                                limb: LimbSlot::RightFoot,
                                target_world,
                                pole_world,
                                weight,
                            });
                        }
                    } else if let Some(ks) = kneel_sol.as_ref() {
                        if let Some(r_shin) = ks.right_shin_target {
                            let pole_world = ks.right_knee_target.unwrap_or(r_shin);
                            next_ground_pins
                                .insert((actor_h, LimbSlot::RightFoot as u32), LimbSlot::RightFoot);
                            last_emitted_foot_pins.insert(
                                (actor_h, LimbSlot::RightFoot as u32),
                                (LimbSlot::RightFoot, r_shin, pole_world, 0.85),
                            );
                            l0_active_foot = true;
                            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                                actor: actor_h,
                                limb: LimbSlot::RightFoot,
                                target_world: r_shin,
                                pole_world,
                                weight: 0.85,
                            });
                        }
                    }
                }
                let _ = (lf_anim, rf_anim);
                let mut combined_pelvis_delta = sol.pelvis_delta_world;
                if let Some(ks) = kneel_sol.as_ref() {
                    combined_pelvis_delta[2] =
                        (combined_pelvis_delta[2] + ks.pelvis_offset_z_m).clamp(-0.35, 0.35);
                }
                if (actor_probes.is_some() || kneel_sol.is_some())
                    && combined_pelvis_delta[2].abs() > 0.001
                {
                    Self::merge_pelvis_offset_cmd(
                        out_cmds,
                        scene_cmds_start,
                        active_pelvis_offsets,
                        Some(last_emitted_pelvis_offsets),
                        actor_h,
                        combined_pelvis_delta,
                        1.0,
                        0.35,
                        (-0.35, 0.35),
                    );
                }
                // Per-role anchor-surface support (`schema_version = 2` `[postures.<role>]` or
                // legacy `posture_in` when `staged_surface_height_m > 0.01`): only apply surface
                // pelvis support to roles whose slot is NOT `AdjacentFloor`, and merge cleanly
                // with any terrain/kneeling pelvis offset rather than clobbering it.
                let role_surface_h = match role_posture_spec {
                    Some(rps) if rps.anchor_slot == crate::manifest::AnchorSlotKind::AdjacentFloor => {
                        0.0
                    }
                    Some(rps) => {
                        let off = if rps.surface_offset_m.is_finite() {
                            rps.surface_offset_m
                        } else {
                            0.0
                        };
                        (staged_surface_height_m + off).max(0.0)
                    }
                    None => staged_surface_height_m,
                };
                if role_surface_h > 0.01
                    && matches!(
                        posture,
                        PostureState::Seated
                            | PostureState::Prone
                            | PostureState::Supine
                            | PostureState::AllFours
                            | PostureState::SideLying
                            | PostureState::Elevated
                    )
                {
                    let support = compute_posture_surface_support(
                        posture,
                        actor_snap.skeleton,
                        role_surface_h,
                    );
                    if support.surface_pelvis_delta_z_m.abs() > 1e-4 {
                        let add_z = support.surface_pelvis_delta_z_m.clamp(-0.35, 0.80);
                        Self::merge_pelvis_offset_cmd(
                            out_cmds,
                            scene_cmds_start,
                            active_pelvis_offsets,
                            Some(last_emitted_pelvis_offsets),
                            actor_h,
                            [0.0, 0.0, add_z],
                            1.0,
                            0.35,
                            (-0.35, 0.85),
                        );
                    }
                }
            }

            // Emit native RAGE IK arbitration: keep native leg IK enabled for upper-body masks,
            // disable when Backlot owns full-body legs, active foot pins, or Candidate B1 shell.
            let in_shell = kinematic_shell_actors.contains(&actor_h);
            let has_foot_pins = l_owned_by_l2 || r_owned_by_l2 || l0_active_foot;
            let disable_leg_ik = in_shell || should_disable_native_leg_ik(&role_masks, has_foot_pins);
            let disable_torso_ik = in_shell
                || node.all_contact_anchors().next().is_some()
                || !node.effectors.is_empty();
            let disable_head_ik = in_shell
                || node.effectors.iter().any(|e| {
                    e.source_role == *role
                        && (e.source_bone.contains("Head") || e.source_bone.contains("Neck"))
                });
            ped_ik_control_actors.insert(actor_h);
            out_cmds.push(SceneCommand::SetPedIkControl {
                actor: actor_h,
                disable_leg_ik,
                disable_torso_ik,
                disable_head_ik,
            });
        }

        for (&(actor, limb_key), &limb) in grounding_foot_pins.iter() {
            if !next_ground_pins.contains_key(&(actor, limb_key))
                && !active_ik_pins.contains_key(&(actor, limb_key))
            {
                last_emitted_foot_pins.remove(&(actor, limb_key));
                out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world: [0.0; 3],
                    pole_world: [0.0; 3],
                    weight: 0.0,
                });
            }
        }
        *grounding_foot_pins = next_ground_pins;
    }

    /// Epic #34 Phase 2: Collect all active arm/leg/pelvis IK goals emitted for the current scene
    /// tick, solve the coupled multi-actor island pre-expression via
    /// [`solve_scene_island_with_leg_frame`], and emit a single `PRE_EXPR_IK_CLIP_HASH` Stage-1
    /// `ApplyBonePoseOverrides` layer per solved actor (zero forearm axial twist, `.yed`-native
    /// pronation on `SKEL_*_Hand.rx`, ergonomic outward/downward elbow pole with torso/OBB clearance).
    #[allow(clippy::too_many_arguments)]
    fn emit_pre_expression_island_ik(
        diagnostics: &mut Vec<SceneArmDiagnostics>,
        grip_plans: &BTreeMap<ProbeGripKey, ProbeGripClearance>,
        selections: &BTreeMap<usize, CorridorSelection>,
        canonical: Option<CanonicalClips<'_>>,
        roles: &BTreeMap<String, EntityHandle>,
        last_emitted_bclips: &BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer>,
        world: &WorldSnapshot,
        scene_ik_cmds_start: usize,
        island_cache: &mut IslandTemporalCache,
        active_bclips: &mut Vec<(EntityHandle, InternedId, InternedId)>,
        last_emitted_ik_overrides: &mut BTreeMap<EntityHandle, Vec<BonePoseOverride>>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Option<(u64, EntityHandle, bool, f32)> {
        let mut player_arm_solve = None;
        let mut bound_set: BTreeSet<EntityHandle> = BTreeSet::new();
        for &h in roles.values() {
            if h.is_valid() {
                bound_set.insert(h);
            }
        }
        if bound_set.is_empty() || world.actors.is_empty() {
            island_cache.clear();
            return None;
        }

        let mut arm_6dof = BTreeMap::new();
        let mut arm_pins: BTreeMap<(EntityHandle, bool), IslandLimbGoal> = BTreeMap::new();
        let mut leg_pins: BTreeMap<(EntityHandle, bool), IslandLimbGoal> = BTreeMap::new();
        let mut pelvis_offs: BTreeMap<EntityHandle, IslandLimbGoal> = BTreeMap::new();

        for (index, cmd) in out_cmds.iter().enumerate().skip(scene_ik_cmds_start) {
            match cmd {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    source_offset_local,
                    source_rot_local,
                    target_world,
                    target_rot,
                    position_weight,
                    orientation_weight,
                    align_mode,
                } if bound_set.contains(actor)
                    && (*source_bone_id == SKEL_L_HAND || *source_bone_id == SKEL_R_HAND) =>
                {
                    let is_left = *source_bone_id == SKEL_L_HAND;
                    if *position_weight > 1e-4 || *orientation_weight > 1e-4 {
                        let mode = match *align_mode {
                            0 => EffectorAlignMode::PositionOnly,
                            1 => EffectorAlignMode::AlignNormal,
                            _ => EffectorAlignMode::Full6DoF,
                        };
                        let sr = Quat::from_array(*source_rot_local);
                        let src_rot = if sr.is_finite() && sr.length_squared() > 1e-6 {
                            sr.normalize()
                        } else {
                            Quat::IDENTITY
                        };
                        let tgt_rot = target_rot
                            .map(Quat::from_array)
                            .filter(|q| q.is_finite() && q.length_squared() > 1e-6)
                            .map(|q| q.normalize());
                        let goal = IslandLimbGoal::Arm6DoF {
                            actor: *actor,
                            is_left,
                            source_offset_local: Vec3::from_array(*source_offset_local),
                            source_rot_local: src_rot,
                            target_world: Vec3::from_array(*target_world),
                            target_rot_world: tgt_rot,
                            align_mode: mode,
                            position_weight: *position_weight,
                            orientation_weight: *orientation_weight,
                        };
                        arm_6dof.insert((*actor, is_left), (goal, index));
                    } else {
                        arm_6dof.remove(&(*actor, is_left));
                    }
                }
                SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world,
                    pole_world,
                    weight,
                } if bound_set.contains(actor) => {
                    let pole_v = Vec3::from_array(*pole_world);
                    let pole_hint = (pole_v.is_finite() && pole_v.length_squared() > 1e-4)
                        .then_some(pole_v);
                    match limb {
                        LimbSlot::LeftHand | LimbSlot::RightHand => {
                            let is_left = *limb == LimbSlot::LeftHand;
                            if *weight > 1e-4 {
                                arm_pins.insert(
                                    (*actor, is_left),
                                    IslandLimbGoal::ArmPin {
                                        actor: *actor,
                                        is_left,
                                        target_world: Vec3::from_array(*target_world),
                                        pole_hint_world: None,
                                        weight: *weight,
                                    },
                                );
                            } else {
                                arm_pins.remove(&(*actor, is_left));
                            }
                        }
                        LimbSlot::LeftFoot | LimbSlot::RightFoot => {
                            let is_left = *limb == LimbSlot::LeftFoot;
                            if *weight > 1e-4 {
                                leg_pins.insert(
                                    (*actor, is_left),
                                    IslandLimbGoal::LegPin {
                                        actor: *actor,
                                        is_left,
                                        target_world: Vec3::from_array(*target_world),
                                        pole_hint_world: pole_hint,
                                        weight: *weight,
                                    },
                                );
                            } else {
                                leg_pins.remove(&(*actor, is_left));
                            }
                        }
                    }
                }
                SceneCommand::SetPelvisOffset {
                    actor,
                    delta_world,
                    weight,
                } if bound_set.contains(actor) => {
                    if *weight > 1e-4 {
                        pelvis_offs.insert(
                            *actor,
                            IslandLimbGoal::PelvisOffset {
                                actor: *actor,
                                delta_world: Vec3::from_array(*delta_world),
                                weight: *weight,
                            },
                        );
                    } else {
                        pelvis_offs.remove(actor);
                    }
                }
                _ => {}
            }
        }

        let mut goals: Vec<IslandLimbGoal> =
            Vec::with_capacity(arm_6dof.len() + arm_pins.len() + leg_pins.len() + pelvis_offs.len());
        for &actor in &bound_set {
            if actor.gen == 0 || diagnostics.len() == diagnostics.capacity() {
                continue;
            }
            let requested = [true, false].map(|left| {
                let key = (actor, left);
                match arm_6dof.get(&key) {
                    Some((IslandLimbGoal::Arm6DoF { position_weight, .. }, _)) => *position_weight > 1e-4,
                    _ => arm_pins.contains_key(&key),
                }
            });
            diagnostics.push(SceneArmDiagnostics {
                tick: world.tick, actor, requested, arms: [None; 2],
            });
        }
        goals.extend(pelvis_offs.into_values());
        goals.extend(arm_6dof.values().map(|&(goal, _)| goal));
        goals.extend(arm_pins.into_values());
        goals.extend(leg_pins.into_values());

        let mut solved_actors: BTreeSet<EntityHandle> = BTreeSet::new();
        if !goals.is_empty() {
            let mut actor_inputs: Vec<IslandActorInput<'_>> = Vec::with_capacity(bound_set.len());
            for &h in &bound_set {
                let Some(a_snap) = world.actors.iter().find(|a| a.handle == h) else {
                    continue;
                };
                let (base_ovs, base_w): (&[BonePoseOverride], f32) =
                    Self::select_island_base_layer(last_emitted_bclips, h)
                        .map_or((&[], 1.0), |l| (l.overrides.as_slice(), l.weight));
                actor_inputs.push(IslandActorInput {
                    actor: a_snap,
                    base_local_overrides: base_ovs,
                    base_weight: base_w,
                    live_bones: world.pre_ik_bones_for(a_snap),
                });
            }

            // Real frame time (not the scene playback-scaled delta): the pole slew limit and
            // temporal damping bound how fast the elbow visibly moves on screen. Clamped to
            // `[1/240, 1/15] s` (paused / hitching frames) inside the solver as well.
            let island_dt_sec = if world.delta_sec.is_finite() {
                world.delta_sec.clamp(
                    crate::island_solver::ISLAND_MIN_DT_SEC,
                    crate::island_solver::ISLAND_MAX_DT_SEC,
                )
            } else {
                1.0 / 60.0
            };
            let solutions = solve_scene_island_with_leg_frame(
                &actor_inputs,
                &goals,
                &world.world_perception.obstacles,
                island_cache,
                island_dt_sec,
                |actor, left| {
                    let (_, command) = arm_6dof.get(&(actor, left))?;
                    let key = selected_grip_key(selections, *command)?;
                    let grip = grip_plans.get(&key)?;
                    let hand = if left { SKEL_L_HAND } else { SKEL_R_HAND };
                    (key.0 == actor && grip.source_bone_id == hand
                        && grip.last_hand_entry_clearance_m.is_finite())
                        .then_some(grip)
                },
                |input| canonical.as_ref()?.pelvis(input.actor, roles, out_cmds),
            );
            for sol in solutions {
                if sol.overrides.is_empty() {
                    continue;
                }
                solved_actors.insert(sol.actor);
                let key = (sol.actor, PRE_EXPR_IK_CLIP_HASH, PRE_EXPR_IK_MASK_HASH);
                if !active_bclips.contains(&key) {
                    active_bclips.push(key);
                }
                let remembered = last_emitted_ik_overrides.entry(sol.actor).or_default();
                remembered.clear();
                remembered.extend_from_slice(&sol.overrides);
                if let Some(row) = diagnostics.iter_mut().find(|r| r.actor == sol.actor) {
                    row.arms = sol.arms;
                }
                if sol.actor == world.player_handle && sol.actor.is_valid() && sol.actor.gen != 0 {
                    player_arm_solve = sol.solved_right_arm.map(|(clamped, twist)| {
                        (world.tick, sol.actor, clamped, twist)
                    });
                }
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor: sol.actor,
                    clip_hash: PRE_EXPR_IK_CLIP_HASH,
                    bone_mask: PRE_EXPR_IK_MASK_HASH,
                    additive: false,
                    weight: 1.0,
                    overrides: sol.overrides,
                });
            }
        } else {
            island_cache.clear();
        }

        // Release any stale `PRE_EXPR_IK_CLIP_HASH` layer for actors whose IK goals disengaged.
        active_bclips.retain(|&(actor, clip_h, mask_h)| {
            if clip_h == PRE_EXPR_IK_CLIP_HASH
                && mask_h == PRE_EXPR_IK_MASK_HASH
                && bound_set.contains(&actor)
                && !solved_actors.contains(&actor)
            {
                if let Some(buf) = last_emitted_ik_overrides.get_mut(&actor) {
                    buf.clear();
                }
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash: PRE_EXPR_IK_CLIP_HASH,
                    bone_mask: PRE_EXPR_IK_MASK_HASH,
                    additive: false,
                    weight: 0.0,
                    overrides: Vec::new(),
                });
                false
            } else {
                true
            }
        });
        player_arm_solve
    }

    /// The non-additive open-loop `.bclip` layer the island solver treats as `actor`'s base pose.
    /// Several such layers can be live for one actor (a full-body base plus masked overlays, one
    /// per bone mask), and "first match" picked whichever mask hash happened to sort first.
    /// Prefer the layer that owns the pelvis/root track, then the one driving the most bones;
    /// remaining ties keep map order, so the choice is stable from tick to tick.
    fn select_island_base_layer(
        last_emitted_bclips: &BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer>,
        actor: EntityHandle,
    ) -> Option<&EmittedBclipLayer> {
        let mut best: Option<(&EmittedBclipLayer, (bool, usize))> = None;
        for layer in last_emitted_bclips.values() {
            if layer.actor != actor
                || layer.additive
                || is_closed_loop_procedural_clip_hash(layer.clip_hash)
                || is_pre_expr_ik_clip_hash(layer.clip_hash)
                || layer.overrides.is_empty()
            {
                continue;
            }
            let owns_root = layer
                .overrides
                .iter()
                .any(|o| o.bone_id == SKEL_PELVIS || o.bone_id == backlot_bridge::bones::SKEL_ROOT);
            let rank = (owns_root, layer.overrides.len());
            if best.is_none_or(|(_, best_rank)| rank > best_rank) {
                best = Some((layer, rank));
            }
        }
        best.map(|(layer, _)| layer)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_reactive_and_spring_overrides(
        spec: &SceneSpec,
        node: &NodeSpec,
        paired_contact: f32,
        contact_rules: &[ContactRuleSpec],
        snapshot: &ManifestSnapshot,
        pack_id: Option<&str>,
        roles: &BTreeMap<String, EntityHandle>,
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        actor_garments: &ActorGarmentMap,
        active_garment_refit: &BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
        local_sdfs: Option<&LocalSdfLibrary>,
        world: &WorldSnapshot,
        corridor_telemetry: &BTreeMap<String, CorridorContactTelemetry>,
        corridor_owners: &BTreeMap<String, (EntityHandle, EntityHandle, CorridorBodyRegion, u16)>,
        prev_world_bones: &BTreeMap<EntityHandle, Vec<(u16, TransformPod)>>,
        prev_actor_roots: &BTreeMap<EntityHandle, Vec3>,
        last_emitted_bclips: &BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer>,
        leases: &EntityLeaseRegistry,
        delta_sec: f32,
        spring_bone_scale: f32,
        ctx: &dyn ActorContextView,
        driver_runtime: &mut ContactDriverRuntime,
        spring_runtimes: &mut BTreeMap<EntityHandle, ActorSpringBoneRuntime>,
        breathing_states: &mut BTreeMap<EntityHandle, BreathingPhaseState>,
        micro_life_states: &mut BTreeMap<EntityHandle, ActorMicroLifeState>,
        material_feedback_states: &mut BTreeMap<EntityHandle, ActorMaterialFeedbackState>,
        last_material_feedback: &mut BTreeMap<EntityHandle, ActorMaterialFeedbackSample>,
        active_bclips: &mut Vec<(EntityHandle, InternedId, InternedId)>,
        scene_cmds_start: usize,
        active_pelvis_offsets: &mut BTreeSet<EntityHandle>,
        last_emitted_pelvis_offsets: &mut BTreeMap<EntityHandle, ([f32; 3], f32)>,
        prev_pair_penetrations: &mut BTreeMap<
            (EntityHandle, EntityHandle, &'static str, &'static str),
            f32,
        >,
        active_driver_expressions: &mut BTreeMap<EntityHandle, BTreeSet<InternedId>>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let node_posture = node.primary_posture();
        let any_actor_springs = !snapshot.spring_bones.is_empty()
            || actor_profiles.values().any(|p| !p.spring_bones.is_empty());
        let has_forbid_pushout = roles.len() >= 2
            && contact_rules
                .iter()
                .any(|r| r.mode == ContactRuleMode::Forbid);
        let need_pairwise = roles.len() >= 2
            && (!snapshot.contact_drivers.is_empty() || any_actor_springs || has_forbid_pushout);

        let mut per_actor_part_contacts: BTreeMap<EntityHandle, BTreeMap<String, (f32, f32)>> =
            BTreeMap::new();
        let mut global_part_contacts: BTreeMap<String, (f32, f32)> = BTreeMap::new();
        let mut collision_impulses: BTreeMap<EntityHandle, Vec<(u16, Vec3)>> = BTreeMap::new();
        let mut overlap_pushout_deltas: BTreeMap<EntityHandle, Vec3> = BTreeMap::new();
        let mut next_pair_penetrations: BTreeMap<
            (EntityHandle, EntityHandle, &'static str, &'static str),
            f32,
        > = BTreeMap::new();

        if need_pairwise && !world.actors.is_empty() {
            let mut volumes: Vec<(EntityHandle, &ActorSnapshot, ActorBodyVolume)> = Vec::new();
            for (role, &actor_h) in roles {
                let Some(actor_snap) = world.actors.iter().find(|a| a.handle == actor_h) else {
                    continue;
                };
                let bones = world.bones_for(actor_snap);
                let bone_vec = if !bones.is_empty() {
                    bones.to_vec()
                } else {
                    prev_world_bones
                        .get(&actor_h)
                        .cloned()
                        .unwrap_or_default()
                };
                let rig = ActorRigPose {
                    role: role.clone(),
                    actor: actor_h,
                    root: actor_snap.root,
                    posture: node_posture,
                    bones: bone_vec,
                    ik_pins_applied: Vec::new(),
                    pelvis_offset_m: [0.0; 3],
                };
                let profile = actor_profiles.get(&actor_h).map(Arc::as_ref);
                let refit_mode = effective_refit_for_actor(active_garment_refit, actor_h, profile);
                let thickness_map = garment_thickness_map_for_actor(actor_garments, actor_h);
                let vol = resolve_body_volume_for_actor(
                    &rig,
                    actor_snap.skeleton,
                    profile,
                    refit_mode,
                    (!thickness_map.is_empty()).then_some(&thickness_map),
                );
                volumes.push((actor_h, actor_snap, vol));
            }

            let find_sdf_for = |actor_h: EntityHandle, part: &str| {
                let lib = local_sdfs?;
                let profile = actor_profiles.get(&actor_h).map(Arc::as_ref);
                if let Some(path) = profile.and_then(|p| p.resolve_sdf_path(part)) {
                    if let Some(g) = lib.get_for_pack(pack_id, path) {
                        return Some(g);
                    }
                }
                for sock in snapshot.sockets.values() {
                    if sock.proxy_part.as_deref() == Some(part) {
                        if let Some(path) = sock.sdf_path.as_deref() {
                            if let Some(g) = lib.get_for_pack(pack_id, path) {
                                return Some(g);
                            }
                        }
                    }
                }
                None
            };

            let push_part_impulse = |impulses: &mut BTreeMap<EntityHandle, Vec<(u16, Vec3)>>,
                                     actor_h: EntityHandle,
                                     part: &str,
                                     imp: Vec3| {
                let entry = impulses.entry(actor_h).or_default();
                entry.push((part_name_to_bone_id(part), imp));
                if let Some(profile) = actor_profiles.get(&actor_h) {
                    let aux_roles: &[&str] = match part {
                        "chest" => &[AUX_ROLE_CHEST_L, AUX_ROLE_CHEST_R],
                        "l_breast" => &[AUX_ROLE_CHEST_L],
                        "r_breast" => &[AUX_ROLE_CHEST_R],
                        "pelvis" => &[AUX_ROLE_GLUTE_L, AUX_ROLE_GLUTE_R],
                        "l_glute" => &[AUX_ROLE_GLUTE_L],
                        "r_glute" => &[AUX_ROLE_GLUTE_R],
                        "belly" => &[AUX_ROLE_BELLY],
                        _ => &[],
                    };
                    for aux in aux_roles {
                        for bone_name in profile.resolve_aux_bones(aux) {
                            entry.push((resolve_bone_id(bone_name), imp));
                        }
                    }
                }
            };

            let mut expected_contacts = Vec::new();
            if !contact_rules.is_empty() {
                for i in 0..volumes.len() {
                    for j in (i + 1)..volumes.len() {
                        apply_contact_rules_to_expected(
                            contact_rules,
                            &volumes[i].2.role,
                            &volumes[j].2.role,
                            &mut expected_contacts,
                        );
                    }
                }
            }

            for i in 0..volumes.len() {
                for j in (i + 1)..volumes.len() {
                    let (actor_a, snap_a, ref vol_a) = volumes[i];
                    let (actor_b, snap_b, ref vol_b) = volumes[j];
                    let samples = check_actor_pair_penetrations(vol_a, vol_b, &expected_contacts);
                    for sample in samples {
                        let mut depth_mm = sample.depth_mm;
                        let mut normal = Vec3::from_array(sample.normal);

                        // High-precision `.bsdf` refinement when a local SDF grid is bound.
                        let broad = VolumePairContact {
                            signed_distance_m: -sample.depth_mm / 1000.0,
                            penetration_mm: sample.depth_mm,
                            witness_a: sample.witness_a,
                            witness_b: sample.witness_b,
                            normal: sample.normal,
                        };
                        if has_forbid_pushout
                            && !sample.expected
                            && depth_mm > 8.0
                            && matches!(
                                sample.part_a.as_str(),
                                "pelvis" | "belly" | "chest" | "l_breast" | "r_breast" | "l_glute" | "r_glute"
                            )
                            && matches!(
                                sample.part_b.as_str(),
                                "pelvis" | "belly" | "chest" | "l_breast" | "r_breast" | "l_glute" | "r_glute"
                            )
                        {
                            let (pa, pb) = compute_bidirectional_yield_pushout(&broad, 0.5, 0.5, 5.0);
                            *overlap_pushout_deltas.entry(actor_a).or_insert(Vec3::ZERO) +=
                                Vec3::new(pa.x, pa.y, 0.0);
                            *overlap_pushout_deltas.entry(actor_b).or_insert(Vec3::ZERO) +=
                                Vec3::new(pb.x, pb.y, 0.0);
                        }
                        if let Some(sdf) = find_sdf_for(actor_b, &sample.part_b) {
                            let bid = if sdf.header.parent_bone_id != 0 {
                                sdf.header.parent_bone_id
                            } else {
                                part_name_to_bone_id(&sample.part_b)
                            };
                            let bone_tf = world
                                .bones_for(snap_b)
                                .iter()
                                .find_map(|&(id, tf)| (id == bid).then_some(tf))
                                .unwrap_or(snap_b.root);
                            if let Some(refined) = refine_contact_with_local_sdf(
                                Some(&broad),
                                sdf,
                                bone_tf,
                                Vec3::from_array(sample.witness_a),
                            ) {
                                depth_mm = refined.penetration_mm;
                                normal = Vec3::from_array(refined.normal);
                            }
                        } else if let Some(sdf) = find_sdf_for(actor_a, &sample.part_a) {
                            let bid = if sdf.header.parent_bone_id != 0 {
                                sdf.header.parent_bone_id
                            } else {
                                part_name_to_bone_id(&sample.part_a)
                            };
                            let bone_tf = world
                                .bones_for(snap_a)
                                .iter()
                                .find_map(|&(id, tf)| (id == bid).then_some(tf))
                                .unwrap_or(snap_a.root);
                            if let Some(refined) = refine_contact_with_local_sdf(
                                Some(&broad),
                                sdf,
                                bone_tf,
                                Vec3::from_array(sample.witness_b),
                            ) {
                                depth_mm = refined.penetration_mm;
                                normal = -Vec3::from_array(refined.normal);
                            }
                        }

                        if !depth_mm.is_finite() || depth_mm <= 1e-3 {
                            continue;
                        }
                        let norm_depth = (depth_mm / 30.0).clamp(0.0, 1.0);
                        let key_ab = format!("{}:{}", sample.part_a, sample.part_b);
                        let key_ba = format!("{}:{}", sample.part_b, sample.part_a);
                        let upsert_contact = |map: &mut BTreeMap<String, (f32, f32)>, key: String| {
                            map.entry(key)
                                .and_modify(|v| {
                                    v.0 = v.0.max(depth_mm);
                                    v.1 = v.1.max(norm_depth);
                                })
                                .or_insert((depth_mm, norm_depth));
                        };
                        for (target_actor, p_self) in
                            [(actor_a, &sample.part_a), (actor_b, &sample.part_b)]
                        {
                            let map = per_actor_part_contacts.entry(target_actor).or_default();
                            upsert_contact(map, key_ab.clone());
                            upsert_contact(map, key_ba.clone());
                            upsert_contact(map, p_self.clone());
                        }
                        upsert_contact(&mut global_part_contacts, key_ab);
                        upsert_contact(&mut global_part_contacts, key_ba);
                        upsert_contact(&mut global_part_contacts, sample.part_a.clone());
                        upsert_contact(&mut global_part_contacts, sample.part_b.clone());

                        // Pairwise impact collision impulse on penetration increase.
                        let part_a_static = crate::body_proxy::CANONICAL_BODY_PROXY_PARTS
                            .iter()
                            .copied()
                            .find(|&p| p == sample.part_a.as_str())
                            .unwrap_or("chest");
                        let part_b_static = crate::body_proxy::CANONICAL_BODY_PROXY_PARTS
                            .iter()
                            .copied()
                            .find(|&p| p == sample.part_b.as_str())
                            .unwrap_or("chest");
                        let pair_key = (actor_a, actor_b, part_a_static, part_b_static);
                        let prev_mm = prev_pair_penetrations.get(&pair_key).copied().unwrap_or(0.0);
                        next_pair_penetrations.insert(pair_key, depth_mm);
                        let delta_mm = (depth_mm - prev_mm).max(0.0);
                        if delta_mm > 0.15 && delta_sec.is_finite() && delta_sec > 1e-4 {
                            let speed_mps = ((delta_mm / 1000.0) / delta_sec).min(4.0);
                            let n_unit = normal.try_normalize().unwrap_or(Vec3::NEG_Y);
                            let imp = n_unit * speed_mps;
                            push_part_impulse(&mut collision_impulses, actor_a, part_a_static, imp);
                            push_part_impulse(
                                &mut collision_impulses,
                                actor_b,
                                part_b_static,
                                -imp,
                            );
                        }
                    }
                }
            }
        }
        *prev_pair_penetrations = next_pair_penetrations;
        for (actor_h, raw_push) in overlap_pushout_deltas {
            if !raw_push.is_finite() || raw_push.length_squared() <= 1e-8 {
                continue;
            }
            let capped = raw_push.clamp_length_max(0.08);
            Self::merge_pelvis_offset_cmd(
                out_cmds,
                scene_cmds_start,
                active_pelvis_offsets,
                Some(last_emitted_pelvis_offsets),
                actor_h,
                [capped.x, capped.y, 0.0],
                1.0,
                0.35,
                (-0.35, 0.85),
            );
        }

        // Corridor axial-velocity recoil & peak-depth staggered impact waves scoped strictly to
        // the corridor owner (`dst_h`) AND the corridor's anatomical body region (`HeadFace`,
        // `PelvisLower`, `TorsoChest`, `Limb`, `Generic`) so pelvic corridors never inflate facial
        // cheeks, mouth corridors never bounce glutes, and the initiator's own face stays clean.
        for (corridor_key, tel) in corridor_telemetry {
            let owners = corridor_owners.get(corridor_key).copied();
            let vel_mps = if tel.smoothed_axial_vel_mps.is_finite()
                && tel.smoothed_axial_vel_mps.abs() > 1e-4
            {
                tel.smoothed_axial_vel_mps
            } else if tel.axial_velocity_mps.is_finite() {
                tel.axial_velocity_mps
            } else {
                0.0
            };

            let (region, dst_bone_id, target_actors): (
                CorridorBodyRegion,
                u16,
                Vec<(EntityHandle, bool)>,
            ) = if let Some((src_h, dst_h, reg, bid)) = owners {
                let actors = if src_h == dst_h {
                    vec![(dst_h, true)]
                } else {
                    vec![(dst_h, true), (src_h, false)]
                };
                (reg, bid, actors)
            } else {
                (
                    CorridorBodyRegion::Generic,
                    SKEL_PELVIS,
                    roles.values().copied().map(|h| (h, true)).collect(),
                )
            };

            if tel.entry_contact && vel_mps.abs() > 0.05 {
                let recoil_mag = (vel_mps * 0.35).clamp(-3.0, 3.0);
                let imp = Vec3::new(0.0, recoil_mag, 0.0);
                let cheek_lat = (vel_mps * 0.25).clamp(-1.5, 1.5);
                for &(actor_h, is_corridor_owner) in &target_actors {
                    let entry = collision_impulses.entry(actor_h).or_default();
                    if is_corridor_owner {
                        match region {
                            CorridorBodyRegion::HeadFace => {
                                entry.push((SKEL_NECK_1, imp * 0.35));
                                entry.push((SKEL_SPINE3, imp * 0.20));
                                entry.push((
                                    resolve_bone_id("@role:face.cheek_l"),
                                    Vec3::new(cheek_lat, recoil_mag * 0.25, 0.0),
                                ));
                                entry.push((
                                    resolve_bone_id("@role:face.cheek_r"),
                                    Vec3::new(-cheek_lat, recoil_mag * 0.25, 0.0),
                                ));
                                entry.push((
                                    resolve_bone_id("@role:face.lip_lower"),
                                    Vec3::new(0.0, recoil_mag * 0.30, -cheek_lat.abs() * 0.35),
                                ));
                                entry.push((
                                    resolve_bone_id("@role:face.lip_upper"),
                                    Vec3::new(0.0, recoil_mag * 0.25, cheek_lat.abs() * 0.25),
                                ));
                                entry.push((
                                    resolve_bone_id("@role:face.jaw"),
                                    Vec3::new(0.0, 0.0, -cheek_lat.abs() * 0.30),
                                ));
                            }
                            CorridorBodyRegion::PelvisLower => {
                                entry.push((SKEL_PELVIS, imp));
                                entry.push((SKEL_SPINE3, imp * 0.35));
                                if let Some(profile) = actor_profiles.get(&actor_h) {
                                    for aux in [AUX_ROLE_GLUTE_L, AUX_ROLE_GLUTE_R, AUX_ROLE_BELLY]
                                    {
                                        for bone_name in profile.resolve_aux_bones(aux) {
                                            entry.push((resolve_bone_id(bone_name), imp));
                                        }
                                    }
                                    for aux in [AUX_ROLE_CHEST_L, AUX_ROLE_CHEST_R] {
                                        for bone_name in profile.resolve_aux_bones(aux) {
                                            entry.push((resolve_bone_id(bone_name), imp * 0.35));
                                        }
                                    }
                                }
                            }
                            CorridorBodyRegion::TorsoChest => {
                                entry.push((SKEL_SPINE3, imp * 0.85));
                                if let Some(profile) = actor_profiles.get(&actor_h) {
                                    for aux in [AUX_ROLE_CHEST_L, AUX_ROLE_CHEST_R, AUX_ROLE_BELLY]
                                    {
                                        for bone_name in profile.resolve_aux_bones(aux) {
                                            entry.push((resolve_bone_id(bone_name), imp));
                                        }
                                    }
                                }
                            }
                            CorridorBodyRegion::Limb | CorridorBodyRegion::Generic => {
                                entry.push((dst_bone_id, imp * 0.60));
                            }
                        }
                    } else {
                        // Gentle inertial counter-recoil on the initiator's pelvis/chest only.
                        entry.push((SKEL_PELVIS, -imp * 0.25));
                        entry.push((SKEL_SPINE3, -imp * 0.15));
                    }
                }
            }

            // Peak-depth / stroke-apex staggered bilateral soft-tissue impact wave (`0 ms` primary,
            // `+20 ms` opposite side, `+35..45 ms` downstream secondary tissue), strictly region-scoped.
            if tel.impact_impulse.is_finite() && tel.impact_impulse > 1e-3 {
                let strength = (tel.impact_impulse * 2.2).clamp(0.0, 3.0);
                for &(actor_h, is_corridor_owner) in &target_actors {
                    if !is_corridor_owner {
                        continue;
                    }
                    let rt = spring_runtimes.entry(actor_h).or_insert_with(|| {
                        let mut r = ActorSpringBoneRuntime::new();
                        r.scale = spring_bone_scale;
                        r
                    });
                    let entry = collision_impulses.entry(actor_h).or_default();
                    let primary_imp = Vec3::new(strength * 0.35, strength * 0.85, strength * 0.25);
                    let opposite_imp = Vec3::new(-strength * 0.32, strength * 0.80, strength * 0.22);
                    let downstream_imp = Vec3::new(0.0, strength * 0.50, -strength * 0.35);

                    match region {
                        CorridorBodyRegion::HeadFace => {
                            entry.push((resolve_bone_id("@role:face.cheek_l"), primary_imp * 0.45));
                            rt.push_delayed_impulse(
                                resolve_bone_id("@role:face.cheek_r"),
                                0.020,
                                opposite_imp * 0.45,
                            );
                            rt.push_delayed_impulse(
                                resolve_bone_id("@role:face.lip_lower"),
                                0.045,
                                downstream_imp * 0.40,
                            );
                        }
                        CorridorBodyRegion::PelvisLower => {
                            if let Some(profile) = actor_profiles.get(&actor_h) {
                                for bone_name in profile.resolve_aux_bones(AUX_ROLE_GLUTE_L) {
                                    entry.push((resolve_bone_id(bone_name), primary_imp));
                                }
                                for bone_name in profile.resolve_aux_bones(AUX_ROLE_GLUTE_R) {
                                    rt.push_delayed_impulse(
                                        resolve_bone_id(bone_name),
                                        0.020,
                                        opposite_imp,
                                    );
                                }
                                for bone_name in profile.resolve_aux_bones(AUX_ROLE_BELLY) {
                                    rt.push_delayed_impulse(
                                        resolve_bone_id(bone_name),
                                        0.035,
                                        downstream_imp,
                                    );
                                }
                                for bone_name in profile.resolve_aux_bones(AUX_ROLE_CHEST_L) {
                                    rt.push_delayed_impulse(
                                        resolve_bone_id(bone_name),
                                        0.045,
                                        primary_imp * 0.55,
                                    );
                                }
                                for bone_name in profile.resolve_aux_bones(AUX_ROLE_CHEST_R) {
                                    rt.push_delayed_impulse(
                                        resolve_bone_id(bone_name),
                                        0.060,
                                        opposite_imp * 0.55,
                                    );
                                }
                            } else {
                                entry.push((SKEL_PELVIS, primary_imp * 0.50));
                            }
                        }
                        CorridorBodyRegion::TorsoChest => {
                            if let Some(profile) = actor_profiles.get(&actor_h) {
                                for bone_name in profile.resolve_aux_bones(AUX_ROLE_CHEST_L) {
                                    entry.push((resolve_bone_id(bone_name), primary_imp * 0.85));
                                }
                                for bone_name in profile.resolve_aux_bones(AUX_ROLE_CHEST_R) {
                                    rt.push_delayed_impulse(
                                        resolve_bone_id(bone_name),
                                        0.020,
                                        opposite_imp * 0.85,
                                    );
                                }
                                for bone_name in profile.resolve_aux_bones(AUX_ROLE_BELLY) {
                                    rt.push_delayed_impulse(
                                        resolve_bone_id(bone_name),
                                        0.035,
                                        downstream_imp * 0.70,
                                    );
                                }
                            } else {
                                entry.push((SKEL_SPINE3, primary_imp * 0.50));
                            }
                        }
                        CorridorBodyRegion::Limb | CorridorBodyRegion::Generic => {
                            entry.push((dst_bone_id, primary_imp * 0.45));
                        }
                    }
                }
            }
        }

        // Role-scoped ContactDriverRuntime evaluation (separating bone overrides from facial
        // expression weights and skipping idle zero-override emissions).
        if !snapshot.contact_drivers.is_empty() {
            let driver_clip_hash = hash_canonical_str("__backlot_reactive_drivers:clip");
            let driver_mask_hash = hash_canonical_str("__backlot_reactive_drivers");
            for (role_name, &actor) in roles {
                let contacts = per_actor_part_contacts
                    .get(&actor)
                    .unwrap_or(&global_part_contacts);
                let eval = driver_runtime.evaluate_for_role(
                    Some(role_name.as_str()),
                    &snapshot.contact_drivers,
                    corridor_telemetry,
                    contacts,
                    delta_sec,
                );
                if !eval.bone_overrides.is_empty() {
                    if !active_bclips.contains(&(actor, driver_clip_hash, driver_mask_hash)) {
                        active_bclips.push((actor, driver_clip_hash, driver_mask_hash));
                    }
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash: driver_clip_hash,
                        bone_mask: driver_mask_hash,
                        additive: true,
                        weight: 1.0,
                        overrides: eval.bone_overrides,
                    });
                }

                let mut next_exprs = BTreeSet::new();
                for (expr_name, weight) in eval.expression_weights {
                    let expr_hash = hash_canonical_str(&expr_name);
                    next_exprs.insert(expr_hash);
                    out_cmds.push(SceneCommand::SetFacialExpression {
                        actor,
                        expression: expr_hash,
                        weight: weight.clamp(0.0, 1.0),
                    });
                }
                if let Some(prev_exprs) = active_driver_expressions.get(&actor) {
                    for &old_expr in prev_exprs {
                        if !next_exprs.contains(&old_expr) {
                            out_cmds.push(SceneCommand::SetFacialExpression {
                                actor,
                                expression: old_expr,
                                weight: 0.0,
                            });
                        }
                    }
                }
                if next_exprs.is_empty() {
                    active_driver_expressions.remove(&actor);
                } else {
                    active_driver_expressions.insert(actor, next_exprs);
                }
            }
        }

        // Decouple phase-continuous procedural breathing from `snapshot.spring_bones`, expand
        // `@role:aux.*` spring channels per actor with `GarmentRefitMode` attenuation, enforce
        // strict role scoping (`target_role` and head/face corridor ownership), and feed real
        // collision & corridor recoil impulses.
        let spring_clip_hash = hash_canonical_str("__backlot_spring_bones:clip");
        let spring_mask_hash = hash_canonical_str("__backlot_spring_bones");
        let facial_corridor_actors: BTreeSet<EntityHandle> = corridor_owners
            .values()
            .filter_map(|&(_, dst_h, region, _)| {
                (region == CorridorBodyRegion::HeadFace).then_some(dst_h)
            })
            .collect();
        for (role_name, &actor) in roles {
            let actor_owns_head_corridor = facial_corridor_actors.contains(&actor);
            let role_filtered_springs: Vec<SpringBoneSpec> = snapshot
                .spring_bones
                .iter()
                .filter(|s| {
                    if !s.matches_role(Some(role_name.as_str())) {
                        return false;
                    }
                    if s.target_role.is_none() && is_facial_bone_name(&s.bone) {
                        return actor_owns_head_corridor;
                    }
                    true
                })
                .cloned()
                .collect();
            let profile = actor_profiles.get(&actor).map(Arc::as_ref);
            let refit_mode = effective_refit_for_actor(active_garment_refit, actor, profile);
            let mut resolved_springs = if let Some(p) = profile {
                p.resolve_spring_bones(&role_filtered_springs, refit_mode)
            } else {
                role_filtered_springs
            };
            resolved_springs.retain(|s| {
                s.matches_role(Some(role_name.as_str()))
                    && (s.target_role.is_some()
                        || actor_owns_head_corridor
                        || !is_facial_bone_name(&s.bone))
            });

            let mut combined_overrides = if !resolved_springs.is_empty() && spring_bone_scale > 1e-4
            {
                let current_poses = world
                    .actors
                    .iter()
                    .find(|a| a.handle == actor)
                    .map(|a| world.bones_for(a))
                    .filter(|b| !b.is_empty())
                    .or_else(|| prev_world_bones.get(&actor).map(Vec::as_slice))
                    .unwrap_or(&[]);
                let impulses = collision_impulses
                    .get(&actor)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let rt = spring_runtimes.entry(actor).or_insert_with(|| {
                    let mut r = ActorSpringBoneRuntime::new();
                    r.scale = spring_bone_scale;
                    r
                });
                rt.scale = spring_bone_scale;
                rt.step(&resolved_springs, current_poses, impulses, delta_sec)
            } else {
                Vec::new()
            };

            let stamina = ctx.core_meter(actor, CoreMeter::Stamina).unwrap_or(0.5);
            let stress = ctx.core_meter(actor, CoreMeter::Stress).unwrap_or(0.5);
            let engagement = ctx.core_meter(actor, CoreMeter::Engagement).unwrap_or(0.5);
            let safe_dt = if delta_sec.is_finite() && delta_sec > 1e-6 {
                delta_sec.min(0.25)
            } else {
                1.0 / 60.0
            };
            let _ = breathing_states
                .entry(actor)
                .or_default()
                .step(safe_dt, stamina, stress, engagement);
            // Only this tick's admitted, fully weighted pair can claim the arm.
            // Advance every generator normally and attenuate before custom springs merge.
            let side = node.paired_hands.as_ref()
                .and_then(|hands| hands.marker(role_name))
                .map(|(side, _)| side);
            let mut breathing = breathing_states
                .entry(actor)
                .or_default()
                .step(0.0, stamina, stress, engagement);
            crate::shared_fit::yield_automatic_motion(side, paired_contact, &mut breathing);
            combined_overrides.extend(breathing);
            let dedup_overrides = merge_additive_overrides_dedup(combined_overrides);

            if !dedup_overrides.is_empty() {
                if !active_bclips.contains(&(actor, spring_clip_hash, spring_mask_hash)) {
                    active_bclips.push((actor, spring_clip_hash, spring_mask_hash));
                }
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash: spring_clip_hash,
                    bone_mask: spring_mask_hash,
                    additive: true,
                    weight: 1.0,
                    overrides: dedup_overrides,
                });
            }

            // Dedicated living micro-life layer (`__backlot_micro_life`):
            // FullChainBreathingState (spine1 + clavicles + counter-stabilized neck) +
            // GazeArbiter (saccades, VOR, Trutoiu blinks, Neog eyelid-follow), yielding
            // cleanly to active `GazeAndSpeech` leases, head corridors, and authored facial tracks.
            let own_snap = world.actors.iter().find(|a| a.handle == actor);
            let own_speed_mps = own_snap
                .and_then(|a| {
                    prev_actor_roots.get(&actor).map(|prev_p| {
                        let d = a.root.position_vec3().distance(*prev_p);
                        if d.is_finite() {
                            (d / safe_dt).clamp(0.0, 4.0)
                        } else {
                            0.0
                        }
                    })
                })
                .unwrap_or(0.0);

            let partner_sig = roles
                .values()
                .find(|&&other_h| other_h != actor)
                .and_then(|other_h| {
                    micro_life_states.get(other_h).map(|om| {
                        let p_speed = world
                            .actors
                            .iter()
                            .find(|a| a.handle == *other_h)
                            .and_then(|oa| {
                                prev_actor_roots.get(other_h).map(|op| {
                                    (oa.root.position_vec3().distance(*op) / safe_dt).clamp(0.0, 4.0)
                                })
                            })
                            .unwrap_or(0.0);
                        PartnerAffectSignals {
                            speed_mps: p_speed,
                            cadence_hz: if p_speed > 0.05 { 1.2 } else { 0.0 },
                            is_paused: p_speed < 0.02,
                            arousal: om.affect.arousal,
                            breathing_phase_rad: om.full_breathing.phase_rad,
                            contact_pressure: if per_actor_part_contacts.contains_key(&actor) {
                                0.55
                            } else {
                                0.0
                            },
                        }
                    })
                });
            let micro = micro_life_states
                .entry(actor)
                .or_insert_with(|| ActorMicroLifeState::for_actor(actor));
            micro.affect.step_coupled(
                own_speed_mps,
                if own_speed_mps > 0.05 { 1.2 } else { 0.0 },
                stamina,
                stress,
                engagement,
                partner_sig,
                safe_dt,
            );
            let mut active_region_mask = 0u32;
            let mut corridor_speed_boost = 0.0_f32;
            for (key, tel) in corridor_telemetry {
                // A measured miss or vetoed exit can have substantial velocity,
                // but it supplies neither a touched region nor friction heat.
                if !tel.entry_contact && !tel.is_sliding {
                    continue;
                }
                if let Some(&(a_h, b_h, region, _)) = corridor_owners.get(key) {
                    if a_h == actor || b_h == actor {
                        active_region_mask |= deform_region_mask_for_corridor_region(region);
                        corridor_speed_boost = corridor_speed_boost.max(tel.axial_velocity_mps.abs());
                    }
                }
            }
            if let Some(parts) = per_actor_part_contacts.get(&actor) {
                for part_name in parts.keys() {
                    active_region_mask |= deform_region_mask_for_part(part_name);
                }
            }
            let contact_friction_power = (own_speed_mps + corridor_speed_boost)
                .clamp(0.0, 2.0)
                * if active_region_mask != 0 { 1.0 } else { 0.25 };
            let mf_spec = profile.map_or_else(MaterialFeedbackSpec::default, |p| p.material_feedback);
            let mf_sample = material_feedback_states
                .entry(actor)
                .or_default()
                .step(
                    &micro.affect,
                    contact_friction_power,
                    active_region_mask,
                    0.0,
                    &mf_spec,
                    safe_dt,
                );
            last_material_feedback.insert(actor, mf_sample);
            let mut breath_buf = Vec::with_capacity(6);
            let _foley = micro.full_breathing.step_into(
                &micro.affect,
                partner_sig,
                own_speed_mps,
                0.25,
                safe_dt,
                &mut breath_buf,
            );
            // Keep SKEL_Spine2/Spine3 exclusively on `__backlot_spring_bones` (no double stacking)
            // and yield SKEL_Neck_1 stabilization if actor owns a head/face corridor aim layer.
            breath_buf.retain(|o| {
                o.bone_id != SKEL_SPINE2
                    && o.bone_id != SKEL_SPINE3
                    && (!actor_owns_head_corridor || o.bone_id != SKEL_NECK_1)
            });

            crate::shared_fit::yield_automatic_motion(side, paired_contact, &mut breath_buf);
            let mut micro_overrides = breath_buf;
            let actor_in_corridor = corridor_owners
                .values()
                .any(|&(a, b, _, _)| a == actor || b == actor)
                || (corridor_owners.is_empty() && !corridor_telemetry.is_empty());
            let pelvis_locked =
                roles.len() >= 2 || actor_in_corridor || actor_owns_head_corridor;
            let contact_lock_factor =
                if per_actor_part_contacts.contains_key(&actor) || actor_in_corridor {
                    0.85
                } else {
                    0.0
                };
            let mut anti_loop_buf = Vec::with_capacity(2);
            let _anti_loop = micro.anti_loop.step_into(
                &micro.affect,
                contact_lock_factor,
                pelvis_locked,
                safe_dt,
                &mut anti_loop_buf,
            );
            crate::shared_fit::yield_automatic_motion(side, paired_contact, &mut anti_loop_buf);
            micro_overrides.extend(anti_loop_buf);
            let has_authored_facial = actor_owns_head_corridor
                || last_emitted_bclips.iter().any(|((a_h, _), layer)| {
                    *a_h == actor
                        && layer.weight > 1e-3
                        && layer.overrides.iter().any(|ov| {
                            ov.bone_id == resolve_bone_id("FACIAL_L_Eye")
                                || ov.bone_id == resolve_bone_id("FACIAL_R_Eye")
                                || ov.bone_id == resolve_bone_id("FACIAL_C_Jaw")
                        })
                });
            if let Some(actor_snap) = own_snap {
                let explicit_gaze_handle = spec
                    .roles
                    .iter()
                    .find(|r| r.slot == *role_name)
                    .and_then(|r| r.gaze_target.as_deref())
                    .and_then(|target_slot| roles.get(target_slot).copied())
                    .filter(|&h| h != actor);
                let corridor_partner_handle = corridor_owners.values().find_map(|&(a, b, _, _)| {
                    if a == actor && b != actor {
                        Some(b)
                    } else if b == actor && a != actor {
                        Some(a)
                    } else {
                        None
                    }
                });
                let nearest_partner_handle = roles
                    .values()
                    .copied()
                    .filter(|&other_h| other_h != actor)
                    .min_by(|&a, &b| {
                        let da = world
                            .actors
                            .iter()
                            .find(|x| x.handle == a)
                            .map_or(f32::INFINITY, |x| {
                                actor_snap.root.position_vec3().distance_squared(x.root.position_vec3())
                            });
                        let db = world
                            .actors
                            .iter()
                            .find(|x| x.handle == b)
                            .map_or(f32::INFINITY, |x| {
                                actor_snap.root.position_vec3().distance_squared(x.root.position_vec3())
                            });
                        da.total_cmp(&db)
                    });
                let partner_actor = explicit_gaze_handle
                    .or(corridor_partner_handle)
                    .or(nearest_partner_handle)
                    .and_then(|other_h| world.actors.iter().find(|a| a.handle == other_h));
                if let Some(partner_snap) = partner_actor {
                    let head_id = resolve_bone_id("SKEL_Head");
                    let head_world = world
                        .bones_for(actor_snap)
                        .iter()
                        .find_map(|&(id, tf)| (id == head_id).then_some(tf))
                        .unwrap_or_else(|| {
                            TransformPod::from_glam(
                                lookup_actor_bone_world_pos(world, actor_snap, "SKEL_Head"),
                                actor_snap.root.rotation_quat(),
                            )
                        });
                    let p_head_rot = lookup_actor_bone_world_rot(world, partner_snap, "SKEL_Head");
                    let p_head_pos = lookup_actor_bone_world_pos(world, partner_snap, "SKEL_Head");
                    let landmarks = SocialGazeLandmarks {
                        left_eye_world: p_head_pos + p_head_rot * Vec3::new(0.032, -0.08, 0.04),
                        right_eye_world: p_head_pos + p_head_rot * Vec3::new(-0.032, -0.08, 0.04),
                        mouth_or_contact_world: p_head_pos
                            + p_head_rot * Vec3::new(0.0, -0.08, -0.04),
                        glance_away_world: None,
                    };
                    let mut gaze_buf = Vec::with_capacity(6);
                    let gaze_out = micro.gaze.step_into(
                        actor,
                        head_world,
                        &landmarks,
                        &micro.affect,
                        Some(leases),
                        has_authored_facial,
                        safe_dt,
                        &mut gaze_buf,
                    );
                    if !gaze_out.yielded {
                        micro_overrides.extend(gaze_buf);
                    }
                }
            }

            let dedup_micro = merge_additive_overrides_dedup(micro_overrides);
            if !dedup_micro.is_empty() {
                let micro_clip_hash = hash_canonical_str("__backlot_micro_life:clip");
                let micro_mask_hash = hash_canonical_str("__backlot_micro_life");
                if !active_bclips.contains(&(actor, micro_clip_hash, micro_mask_hash)) {
                    active_bclips.push((actor, micro_clip_hash, micro_mask_hash));
                }
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash: micro_clip_hash,
                    bone_mask: micro_mask_hash,
                    additive: true,
                    weight: 1.0,
                    overrides: dedup_micro,
                });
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

    /// Reconcile an additive world-space pelvis offset into the current scene tick's command
    /// slice (`out_cmds[scene_cmds_start..]`), guaranteeing at most ONE `SetPelvisOffset` per actor
    /// per tick with zero intra-tick overwrite clobbering, zero zero-then-reemit thrash, and zero
    /// cross-tick runaway accumulation.
    #[allow(clippy::too_many_arguments)]
    fn merge_pelvis_offset_cmd(
        out_cmds: &mut Vec<SceneCommand>,
        scene_cmds_start: usize,
        active_pelvis_offsets: &mut BTreeSet<EntityHandle>,
        last_emitted_pelvis_offsets: Option<&mut BTreeMap<EntityHandle, ([f32; 3], f32)>>,
        actor_h: EntityHandle,
        add_delta: [f32; 3],
        add_weight: f32,
        clamp_xy: f32,
        clamp_z: (f32, f32),
    ) {
        if !add_delta.iter().all(|v| v.is_finite()) || !add_weight.is_finite() || add_weight <= 1e-4 {
            return;
        }
        let mut final_val = (
            [
                add_delta[0].clamp(-clamp_xy, clamp_xy),
                add_delta[1].clamp(-clamp_xy, clamp_xy),
                add_delta[2].clamp(clamp_z.0, clamp_z.1),
            ],
            add_weight.clamp(0.0, 1.0),
        );
        let mut updated = false;
        for cmd in out_cmds[scene_cmds_start..].iter_mut().rev() {
            if let SceneCommand::SetPelvisOffset {
                actor,
                delta_world,
                weight,
            } = cmd
            {
                if *actor == actor_h {
                    if *weight <= 1e-4 {
                        // Replace a mid-tick zero-clear in place so steady-state scenes emit zero
                        // spurious zero-then-reemit `SetPelvisOffset` pairs.
                        *delta_world = final_val.0;
                        *weight = final_val.1;
                    } else {
                        // Consumers apply `delta * weight`: merge the pre-weighted contributions
                        // and carry the sum at weight 1.0.
                        let w_old = (*weight).clamp(0.0, 1.0);
                        delta_world[0] = (delta_world[0] * w_old + add_delta[0] * final_val.1)
                            .clamp(-clamp_xy, clamp_xy);
                        delta_world[1] = (delta_world[1] * w_old + add_delta[1] * final_val.1)
                            .clamp(-clamp_xy, clamp_xy);
                        delta_world[2] = (delta_world[2] * w_old + add_delta[2] * final_val.1)
                            .clamp(clamp_z.0, clamp_z.1);
                        *weight = 1.0;
                    }
                    final_val = (*delta_world, *weight);
                    updated = true;
                    break;
                }
            }
        }
        if !updated {
            out_cmds.push(SceneCommand::SetPelvisOffset {
                actor: actor_h,
                delta_world: final_val.0,
                weight: final_val.1,
            });
        }
        active_pelvis_offsets.insert(actor_h);
        if let Some(last_map) = last_emitted_pelvis_offsets {
            last_map.insert(actor_h, final_val);
        }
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
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        actor_garments: &ActorGarmentMap,
        world: &WorldSnapshot,
        warp_protected_actors: &BTreeSet<EntityHandle>,
        active_pelvis_offsets: &mut BTreeSet<EntityHandle>,
        last_emitted_pelvis_offsets: &mut BTreeMap<EntityHandle, ([f32; 3], f32)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let mut desired: BTreeMap<EntityHandle, ([f32; 3], f32)> = BTreeMap::new();

        if !world.actors.is_empty() {
            for anchor in node.all_contact_anchors() {
                if anchor.kind == ContactAnchorKind::CorridorAlign {
                    continue;
                }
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
                                &anchor,
                                pack_id,
                                snapshot,
                                contact_rules,
                                actor_profiles,
                                actor_garments,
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
                    let dst_profile = actor_profiles.get(&dst_actor.handle).map(Arc::as_ref);
                    let effective_bone = pin.target_bone.as_deref().map(|n| {
                        snapshot
                            .resolve_socket_for_actor(pack_id, n, dst_profile)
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
            last_emitted_pelvis_offsets.insert(actor, (delta_world, weight));
        }
        for &prev_actor in active_pelvis_offsets.iter() {
            if !desired.contains_key(&prev_actor) && !warp_protected_actors.contains(&prev_actor) {
                out_cmds.push(SceneCommand::SetPelvisOffset {
                    actor: prev_actor,
                    delta_world: [0.0; 3],
                    weight: 0.0,
                });
                last_emitted_pelvis_offsets.remove(&prev_actor);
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
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        actor_garments: &ActorGarmentMap,
        active_garment_refit: &BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
        local_sdfs: Option<&LocalSdfLibrary>,
        body_swap_planner: &BodySwapPlanner,
        world: &WorldSnapshot,
        nudges: Option<&AlignmentNudgeStore>,
        active_deform_buffer: &mut ActorDeformBuffer,
        active_bclips: &mut Vec<(EntityHandle, InternedId, InternedId)>,
        contact_friction_states: &mut BTreeMap<(EntityHandle, String), LuGreFrictionState>,
        active_auto_transition: Option<&ActiveAutoTransition>,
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
                let raw_target_world = Self::resolve_pin_target(
                    pin,
                    limb,
                    pack_id,
                    snapshot,
                    contact_rules,
                    scene_hash,
                    anchor_id,
                    src_actor,
                    roles,
                    actor_profiles,
                    actor_garments,
                    world,
                    nudges,
                );
                let target_world = active_auto_transition
                    .and_then(|tr| {
                        tr.override_pin_target(src_h, limb, Vec3::from_array(raw_target_world))
                    })
                    .map_or(raw_target_world, |v| v.to_array());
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
                let dst_profile = dst_actor
                    .and_then(|d| actor_profiles.get(&d.handle))
                    .map(Arc::as_ref);
                let resolved_socket = pin
                    .target_bone
                    .as_deref()
                    .and_then(|n| snapshot.resolve_socket_for_actor(pack_id, n, dst_profile));
                let effective_target_bone = resolved_socket
                    .map(|s| s.parent_bone.as_str())
                    .or(pin.target_bone.as_deref());
                let pole_push_world = dst_actor.map_or(Vec3::ZERO, |dst| {
                    let dst_skel = dst_profile.map_or(dst.skeleton, |p| p.effective_metrics);
                    src_rot
                        * compute_pole_pushout_offset_for_pair_m(
                            limb,
                            src_actor.skeleton,
                            dst_skel,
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
                        let dst_skel = dst_profile.map_or(dst.skeleton, |p| p.effective_metrics);
                        let directional = dst_profile.map_or_else(
                            || DirectionalBodyMetricsMm::from_skeleton_metrics(dst.skeleton),
                            |p| p.directional_mm,
                        );
                        let refit_mode =
                            effective_refit_for_actor(active_garment_refit, dst.handle, dst_profile);
                        let refit_params = dst_profile.map_or_else(
                            || refit_mode.default_params(),
                            |p| p.effective_refit(refit_mode),
                        );
                        let t_map = garment_thickness_map_for_actor(actor_garments, dst.handle);
                        let torso_mm =
                            GarmentRegistry::active_thickness_mm_for_part(&t_map, "chest");
                        let lower_mm =
                            GarmentRegistry::active_thickness_mm_for_part(&t_map, "pelvis");
                        let mut partner_ellipsoids = build_actor_torso_ellipsoids_with_directional(
                            dst.root,
                            dst_skel,
                            world.bones_for(dst),
                            directional,
                            refit_params,
                            torso_mm,
                            lower_mm,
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
                        let mut torso_cleared_pole = push_limb_pole_out_of_torso(
                            upper_world,
                            Vec3::from_array(target_world),
                            initial_pole,
                            upper_len,
                            lower_len,
                            limb_radius_m,
                            &partner_ellipsoids,
                        );
                        if !world.world_perception.obstacles.is_empty() {
                            let bias_pole = compute_obstacle_avoidance_pole_bias(
                                upper_world,
                                Vec3::from_array(target_world),
                                torso_cleared_pole,
                                &world.world_perception.obstacles,
                            );
                            let chest_world = find_src_pos(SKEL_SPINE3)
                                .unwrap_or(upper_world + Vec3::new(0.0, 0.0, 0.05));
                            torso_cleared_pole = Vec3::from_array(
                                refine_limb_pin_with_interaction_mesh(
                                    chest_world,
                                    upper_world,
                                    bias_pole,
                                    Vec3::from_array(target_world),
                                    upper_len,
                                    lower_len,
                                    limb_radius_m,
                                    &world.world_perception.obstacles,
                                ),
                            );
                        }
                        torso_cleared_pole.to_array()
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

                // Unified multi-part contact synthesis (`hand_body_wrap`, `limb_capsule_wrap`,
                // `surface_press`, `surface_slide`, `orifice_seal`) + Tier 2 `SurfaceIndent`.
                if let (Some(archetype), Some(dst)) =
                    (resolved_socket.and_then(|s| s.contact_archetype), dst_actor)
                {
                    let dst_role_name = pin.target_role.as_deref().unwrap_or("");
                    let dst_vol = build_actor_body_volume(
                        dst_role_name,
                        dst,
                        node.posture_for_role(dst_role_name)
                            .unwrap_or_else(|| node.primary_posture()),
                        dst_profile,
                        actor_garments,
                        active_garment_refit,
                        None,
                        world,
                    );
                    let target_part = resolved_socket
                        .and_then(|s| s.proxy_part.as_deref())
                        .unwrap_or_else(|| target_bone_to_proxy_parts(effective_target_bone)[0]);
                    let sdf_opt = resolve_target_sdf_for_actor(
                        local_sdfs,
                        (!pack_id.is_empty()).then_some(pack_id),
                        dst_profile,
                        resolved_socket,
                        target_part,
                    );
                    let target_surface = match sdf_opt {
                        Some(grid) => {
                            let target_bone = effective_target_bone.unwrap_or("SKEL_Pelvis");
                            let bone_world = TransformPod::from_glam(
                                lookup_actor_bone_world_pos(world, dst, target_bone),
                                lookup_actor_bone_world_rot(world, dst, target_bone),
                            );
                            SurfaceWrapTarget::LocalSdf {
                                grid,
                                bone_world,
                                parent_scale: 1.0,
                            }
                        }
                        None => SurfaceWrapTarget::BodyVolume(&dst_vol),
                    };
                    let end_bone_name = match limb {
                        LimbSlot::LeftHand => "SKEL_L_Hand",
                        LimbSlot::RightHand => "SKEL_R_Hand",
                        LimbSlot::LeftFoot => "SKEL_L_Foot",
                        LimbSlot::RightFoot => "SKEL_R_Foot",
                    };
                    let eff_rot = lookup_actor_bone_world_rot(world, src_actor, end_bone_name);
                    let parent_bone_name = match limb {
                        LimbSlot::LeftHand => "SKEL_L_Forearm",
                        LimbSlot::RightHand => "SKEL_R_Forearm",
                        LimbSlot::LeftFoot => "SKEL_L_Calf",
                        LimbSlot::RightFoot => "SKEL_R_Calf",
                    };
                    let parent_rot = lookup_actor_bone_world_rot(world, src_actor, parent_bone_name);
                    let mut synth_in = ContactSynthInput::new(
                        archetype,
                        TransformPod::from_glam(Vec3::from_array(target_world), eff_rot),
                        target_surface,
                    );
                    synth_in.effector_parent_rot_world = Some(parent_rot);
                    synth_in.hand_side = match limb {
                        LimbSlot::LeftHand => Some(HandSide::Left),
                        LimbSlot::RightHand => Some(HandSide::Right),
                        _ => None,
                    };
                    synth_in.source_limb = Some(limb);
                    synth_in.source_bones = src_bones;
                    synth_in.source_skeleton = Some(src_actor.skeleton);
                    synth_in.target_part_name = Some(target_part);
                    synth_in.pressure = weight;
                    synth_in.max_squish_m = resolved_socket
                        .and_then(|s| s.max_squish_mm)
                        .map_or(0.012, |mm| (mm / 1000.0).max(0.0));
                    synth_in.dt = if world.delta_sec.is_finite() && world.delta_sec > 1e-6 {
                        world.delta_sec
                    } else {
                        1.0 / 60.0
                    };

                    let fric_key = (
                        src_h,
                        pin.target_bone
                            .as_deref()
                            .unwrap_or(target_part)
                            .to_string(),
                    );
                    let fric_state = contact_friction_states.entry(fric_key).or_default();
                    let mut synth_out = ContactSynthOutput::default();
                    synthesize_body_contact_into(&synth_in, Some(fric_state), &mut synth_out);

                    if !synth_out.bone_overrides.is_empty() {
                        let synth_clip_hash = hash_canonical_str("__backlot_contact_synth:clip");
                        let synth_mask_hash = hash_canonical_str("__backlot_contact_synth");
                        let layer_key = (src_h, synth_clip_hash, synth_mask_hash);
                        if !active_bclips.contains(&layer_key) {
                            active_bclips.push(layer_key);
                        }
                        out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                            actor: src_h,
                            clip_hash: synth_clip_hash,
                            bone_mask: synth_mask_hash,
                            additive: false,
                            weight: weight.clamp(0.0, 1.0),
                            overrides: synth_out.bone_overrides,
                        });
                    }
                    if !synth_out.surface_contacts.is_empty() {
                        let dst_tier1 = Self::tier1_deform_region_mask_for_actor(
                            dst_profile,
                            body_swap_planner.record_for(dst.handle),
                        );
                        let dst_cov = if dst_tier1 == 0 {
                            DeformTierCoverage::vanilla()
                        } else {
                            DeformTierCoverage::from_region_mask(dst_tier1)
                        };
                        if let Some(dst_slot) =
                            active_deform_buffer.register_actor(dst.handle, dst_tier1)
                        {
                            for sc in &synth_out.surface_contacts {
                                sc.emit_deform_fields(active_deform_buffer, dst_slot, dst_cov);
                            }
                        }
                    }
                }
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

    /// Reconcile the full tick's emitted 6-DoF effectors (`node.effectors` + corridors +
    /// `DirectTouch` + `XpbdTether`) against the previous tick's active set, emitting a zero-weight
    /// `SetSixDofEffector` ONLY for effectors that genuinely disengaged this tick.
    fn reconcile_active_effectors(
        active_effectors: &mut BTreeSet<(EntityHandle, u16)>,
        tick_effectors: &BTreeSet<(EntityHandle, u16)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        for &(actor, source_bone_id) in active_effectors.iter() {
            if !tick_effectors.contains(&(actor, source_bone_id)) {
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
        active_effectors.clear();
        active_effectors.extend(tick_effectors.iter().copied());
    }

    fn emit_node_effectors(
        ctx: &EffectorEmitCtx<'_>,
        tick_effectors: &mut BTreeSet<(EntityHandle, u16)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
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
                    let src_profile = ctx.actor_profiles.get(&src_h).map(Arc::as_ref);
                    let src_bone_id = ctx
                        .snapshot
                        .resolve_socket_for_actor(ctx.pack_id, &eff.source_bone, src_profile)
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

                let src_profile = ctx.actor_profiles.get(&src_h).map(Arc::as_ref);
                let (src_pos_world, resolved_src_bone, _) = resolve_actor_bone_or_socket_for_actor(
                    src_actor,
                    &eff.source_bone,
                    ctx.pack_id,
                    ctx.snapshot,
                    src_profile,
                    ctx.actor_garments.get(&src_h),
                    ctx.world,
                );
                let (source_bone_id, source_offset_local, source_rot_local) =
                    if let Some(sock) = ctx.snapshot.resolve_socket_for_actor(
                        ctx.pack_id,
                        &eff.source_bone,
                        src_profile,
                    ) {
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
                        let dst_profile =
                            ctx.actor_profiles.get(&dst_actor.handle).map(Arc::as_ref);
                        let dst_rot = dst_actor.root.rotation_quat();
                        let target_name = eff.target_bone.as_deref().unwrap_or("");
                        let (anchor_world, resolved_dst_bone, _) = if target_name.is_empty() {
                            (
                                dst_actor.root.position_vec3(),
                                None,
                                None,
                            )
                        } else {
                            resolve_actor_bone_or_socket_for_actor(
                                dst_actor,
                                target_name,
                                ctx.pack_id,
                                ctx.snapshot,
                                dst_profile,
                                ctx.actor_garments.get(&dst_actor.handle),
                                ctx.world,
                            )
                        };
                        let dst_bone_rot = if let Some(sock) = ctx
                            .snapshot
                            .resolve_socket_for_actor(ctx.pack_id, target_name, dst_profile)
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
                            .resolve_socket_for_actor(ctx.pack_id, target_name, dst_profile)
                            .map_or_else(
                                || resolve_bone_id(resolved_dst_bone.unwrap_or(target_name)),
                                |s| resolve_bone_id(&s.parent_bone),
                            );

                        // As with source ownership in manifest validation, reserve
                        // the paired arm for the entire node, including blend ramps.
                        // Check the resolved socket parent, not its semantic alias.
                        let paired_target = ctx.node.paired_hands.as_ref()
                            .and_then(|hands| hands.marker(eff.target_role.as_deref()?))
                            .is_some_and(|(side, _)| crate::shared_fit::drives_arm(side, dst_bone_id));
                        let final_target = if !paired_target
                            && !explicit_targets.contains(&(dst_actor.handle, dst_bone_id))
                            && dst_yield > 1e-4
                            && src_yield + dst_yield > 1e-6
                        {
                            let delta = raw_target_world - src_pos_world;
                            let (src_delta, dst_delta) =
                                split_delta_by_yield(delta, src_yield, dst_yield);
                            if dst_delta.length_squared() > 1e-8 && pos_w > 1e-4 {
                                let dst_key = (dst_actor.handle, dst_bone_id);
                                if tick_effectors.insert(dst_key) {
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

                tick_effectors.insert((src_h, source_bone_id));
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
    }

    fn tier1_deform_region_mask_for_actor(
        profile: Option<&ResolvedBodyProfile>,
        swap_record: Option<&ActorBodySwapRecord>,
    ) -> u32 {
        let mut mask = 0u32;
        if let Some(p) = profile {
            for (role, bones) in &p.aux_bones {
                if bones.is_empty() {
                    continue;
                }
                let lower = role.to_ascii_lowercase();
                if role == AUX_ROLE_GLUTE_L
                    || role == AUX_ROLE_GLUTE_R
                    || role == AUX_ROLE_GENITAL_CHAIN
                    || lower.contains("pelvis")
                {
                    mask |= DEFORM_REGION_PELVIS_LOWER;
                }
                if role == AUX_ROLE_CHEST_L || role == AUX_ROLE_CHEST_R {
                    mask |= DEFORM_REGION_TORSO_CHEST;
                }
                if role == AUX_ROLE_BELLY {
                    mask |= DEFORM_REGION_BELLY;
                }
                if lower.starts_with("@role:face.")
                    || lower.contains("facial")
                    || lower.contains("jaw")
                    || lower.contains("lip")
                {
                    mask |= DEFORM_REGION_HEAD_FACE;
                }
            }
        }
        if let Some(rec) = swap_record {
            for slot in rec.active_swaps.keys() {
                match slot {
                    BodySwapSlot::UpperTorso | BodySwapSlot::UnderTorso => {
                        mask |= DEFORM_REGION_TORSO_CHEST | DEFORM_REGION_BELLY;
                    }
                    BodySwapSlot::LowerBody | BodySwapSlot::UnderLower => {
                        mask |= DEFORM_REGION_PELVIS_LOWER;
                    }
                    BodySwapSlot::FullBody => {
                        mask |= DEFORM_REGION_TORSO_CHEST
                            | DEFORM_REGION_BELLY
                            | DEFORM_REGION_PELVIS_LOWER;
                    }
                    BodySwapSlot::Hands | BodySwapSlot::Feet => {}
                }
            }
        }
        mask
    }

    fn scale_probe_segment_radii(
        probe_socket: Option<&SocketSpec>,
        measured_prop: Option<&AttachedPropSnapshot>,
    ) -> Vec<f32> {
        let mut radii: Vec<f32> = probe_socket
            .map(|s| s.segment_radii_m.clone())
            .unwrap_or_default();
        if let Some(measured) = measured_prop {
            if !radii.is_empty() {
                let authored_max = radii
                    .iter()
                    .copied()
                    .filter(|r| r.is_finite() && *r > 1e-4)
                    .fold(0.0_f32, f32::max);
                if authored_max > 1e-4 {
                    let prop_scale = (measured.radius_m / authored_max).clamp(0.4, 2.5);
                    for r in &mut radii {
                        if r.is_finite() && *r > 0.0 {
                            *r *= prop_scale;
                        }
                    }
                }
            }
        }
        radii
    }

    /// Target socket/bone a corridor anchor currently feeds: the arbitrated candidate when one
    /// was selected, else the anchor's first candidate (allocation-free).
    fn corridor_anchor_target<'a>(
        anchor: &'a ContactAnchorSpec,
        selected: Option<&'a str>,
    ) -> &'a str {
        selected
            .or_else(|| {
                anchor
                    .target_bone
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                anchor
                    .candidate_target_bones
                    .iter()
                    .map(|c| c.trim())
                    .find(|c| !c.is_empty())
            })
            .unwrap_or("SKEL_Pelvis")
    }

    /// Plan the grasp of a held probe for corridor contact `anchor` feeding `target_name`, so the
    /// hand's leading edge stays clear of the opening at the contact's deepest allowed insertion
    /// ([`plan_grasp_for_insertion`]). Returns the plan, whether its standoff was measured on the
    /// target, and the static-input fingerprint the plan stays valid for.
    #[allow(clippy::too_many_arguments)]
    fn plan_probe_grip_for_contact(
        anchor: &ContactAnchorSpec,
        target_name: &str,
        pack_id: &str,
        snapshot: &ManifestSnapshot,
        world: &WorldSnapshot,
        dst_actor: &ActorSnapshot,
        dst_profile: Option<&ResolvedBodyProfile>,
        probe_socket: Option<&SocketSpec>,
        measured_prop: Option<&AttachedPropSnapshot>,
        grasp_req: &GraspRequest,
        explicit_prop_pose_in_hand: Option<([f32; 3], Quat)>,
        grasp_radii: &[f32],
        calibrated_hand: Option<&crate::grasp::CalibratedHandGeometry>,
    ) -> (InsertionGripPlan, bool, [f32; 8]) {
        let corridor_socket = snapshot.resolve_socket_for_actor(pack_id, target_name, dst_profile);
        let ctx = CorridorDepthContext {
            anchor,
            corridor_socket,
            runtime_opening_radius_m: dst_profile
                .and_then(|p| p.resolve_runtime_socket(target_name))
                .map(|rs| rs.opening_radius_m),
            parent_scale: corridor_parent_scale(dst_actor.skeleton),
            probe_radii_base_to_tip_m: grasp_radii,
            probe_length_m: corridor_probe_length_m(measured_prop, probe_socket),
        };
        let relief = corridor_socket
            .and_then(|s| s.anchor_landmark.as_deref())
            .and_then(|lm| measured_entry_surface_relief_m(world, dst_actor, dst_profile, lm));
        let (demand, standoff_measured) = insertion_demand_for_contact(&ctx, relief);
        let plan = plan_grasp_for_insertion(
            grasp_req,
            explicit_prop_pose_in_hand,
            grasp_radii,
            calibrated_hand,
            probe_socket.and_then(|s| s.grip_station_fraction),
            probe_socket.and_then(|s| s.tip_station_m),
            demand,
        );
        let fingerprint = probe_grip_fingerprint(
            grasp_req.prop.length_m,
            grasp_req.prop.radius_m,
            grasp_req.side == HandSide::Right,
            grasp_req.has_four_phalanx_fingers,
            explicit_prop_pose_in_hand.is_some(),
            anchor,
            corridor_socket,
        );
        (plan, standoff_measured, fingerprint)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node_corridors(
        spec: &SceneSpec,
        node: &NodeSpec,
        pack_id: &str,
        total_elapsed_sec: f32,
        elapsed_sec: f32,
        pair_align_active: bool,
        pair_align_duration_sec: f32,
        snapshot: &ManifestSnapshot,
        roles: &BTreeMap<String, EntityHandle>,
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        actor_garments: &ActorGarmentMap,
        active_garment_refit: &BTreeMap<(EntityHandle, GarmentSlot), GarmentRefitMode>,
        local_sdfs: Option<&LocalSdfLibrary>,
        world: &WorldSnapshot,
        body_swap_planner: &BodySwapPlanner,
        active_ik_pins: &BTreeMap<(EntityHandle, u32), LimbSlot>,
        active_deform_buffer: &mut ActorDeformBuffer,
        active_morph_weights: &mut BTreeMap<EntityHandle, BodyMorphWeights>,
        scene_cmds_start: usize,
        active_pelvis_offsets: &mut BTreeSet<EntityHandle>,
        last_emitted_pelvis_offsets: &mut BTreeMap<EntityHandle, ([f32; 3], f32)>,
        active_effectors: &mut BTreeSet<(EntityHandle, u16)>,
        tick_effectors: &mut BTreeSet<(EntityHandle, u16)>,
        active_bclips: &mut Vec<(EntityHandle, InternedId, InternedId)>,
        active_corridor_layers: &mut BTreeSet<(EntityHandle, InternedId, InternedId)>,
        spatial_graph_hand_pins: &mut BTreeMap<(EntityHandle, u32), LimbSlot>,
        corridor_telemetry: &mut BTreeMap<String, CorridorContactTelemetry>,
        corridor_pair_telemetry: &mut BTreeMap<
            (EntityHandle, EntityHandle, String),
            CorridorContactTelemetry,
        >,
        corridor_owners: &mut BTreeMap<
            String,
            (EntityHandle, EntityHandle, CorridorBodyRegion, u16),
        >,
        corridor_selected_targets: &mut BTreeMap<usize, CorridorSelection>,
        prev_corridor_depths: &mut BTreeMap<(EntityHandle, EntityHandle, String), f32>,
        corridor_hysteresis: &mut BTreeMap<
            (EntityHandle, EntityHandle, String),
            CorridorHistory,
        >,
        soft_tissue_state: &mut AnatomicalSoftTissueState,
        contact_friction_states: &mut BTreeMap<(EntityHandle, String), LuGreFrictionState>,
        com_pelvis_bias_xy: &mut BTreeMap<EntityHandle, [f32; 2]>,
        spatial_graph_state: &mut SpatialGraphSceneState,
        scene_id: SceneInstanceId,
        seated_prop_offsets: &mut BTreeMap<(EntityHandle, InternedId), [f32; 3]>,
        probe_grip_plans: &mut BTreeMap<ProbeGripKey, ProbeGripClearance>,
        last_emitted_bclips: &BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer>,
        island_cache: &IslandTemporalCache,
        pre_ik_hint: Option<&MicroSolvePreIkHint>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        for selection in corridor_selected_targets.values_mut() {
            selection.grip_command = None;
        }
        let corridor_anchors: Vec<(usize, std::borrow::Cow<'_, ContactAnchorSpec>)> = node
            .all_contact_anchors()
            .enumerate()
            .filter(|(_, a)| a.kind == ContactAnchorKind::CorridorAlign)
            .collect();

        let mut next_telemetry: BTreeMap<String, CorridorContactTelemetry> = BTreeMap::new();
        let mut next_pair_telemetry: BTreeMap<
            (EntityHandle, EntityHandle, String),
            CorridorContactTelemetry,
        > = BTreeMap::new();
        let mut next_owners: BTreeMap<
            String,
            (EntityHandle, EntityHandle, CorridorBodyRegion, u16),
        > = BTreeMap::new();
        let mut next_corridor_layers: BTreeSet<(EntityHandle, InternedId, InternedId)> =
            BTreeSet::new();
        let mut desired_pelvis_deltas: BTreeMap<EntityHandle, Vec3> = BTreeMap::new();

        // Coupled N-actor Spatial Constraint & Biomechanical Utility Graph pre-pass:
        // replaces isolated scalar crouch / 16-deg abduction heuristics with simultaneous multi-actor
        // pelvis/spine/lumbar/thigh/pole/free-hand+finger accommodation.
        let mut graph_pelvis_deltas: BTreeMap<EntityHandle, Vec3> = BTreeMap::new();
        let mut graph_edge_preds: BTreeMap<usize, SpatialEdgePrediction> = BTreeMap::new();
        let mut next_spatial_hand_pins: BTreeMap<(EntityHandle, u32), LimbSlot> = BTreeMap::new();

        if corridor_anchors.is_empty() {
            spatial_graph_state.reset();
        } else {
            let mut actor_idx_by_handle: BTreeMap<EntityHandle, usize> = BTreeMap::new();
            let mut graph_actors_meta: Vec<(&String, &ActorSnapshot)> = Vec::with_capacity(roles.len());
            for (role_slot, &actor_h) in roles {
                if actor_idx_by_handle.contains_key(&actor_h) {
                    continue;
                }
                if let Some(a_snap) = world.actors.iter().find(|a| a.handle == actor_h) {
                    actor_idx_by_handle.insert(actor_h, graph_actors_meta.len());
                    graph_actors_meta.push((role_slot, a_snap));
                }
            }

            let mut owned_hands_by_actor: BTreeMap<EntityHandle, [bool; 2]> = BTreeMap::new();
            for &(_, actor_snap) in &graph_actors_meta {
                let h = actor_snap.handle;
                owned_hands_by_actor.insert(
                    h,
                    [
                        active_ik_pins.contains_key(&(h, LimbSlot::LeftHand as u32)),
                        active_ik_pins.contains_key(&(h, LimbSlot::RightHand as u32)),
                    ],
                );
            }

            let node_posture = node.primary_posture();
            let mut spatial_edges: Vec<SpatialCorridorEdge> =
                Vec::with_capacity(corridor_anchors.len());

            for &(anchor_idx, ref anchor) in &corridor_anchors {
                let (Some(&src_h), Some(&dst_h)) = (
                    roles.get(&anchor.source_role),
                    roles.get(&anchor.target_role),
                ) else {
                    continue;
                };
                let (Some(&src_idx), Some(&dst_idx)) = (
                    actor_idx_by_handle.get(&src_h),
                    actor_idx_by_handle.get(&dst_h),
                ) else {
                    continue;
                };
                let src_actor = graph_actors_meta[src_idx].1;
                let dst_actor = graph_actors_meta[dst_idx].1;

                let src_name = anchor.source_bone.as_deref().unwrap_or("SKEL_Pelvis");
                let cands = anchor.resolved_target_candidates();
                let dst_name = if cands.len() > 1 {
                    corridor_selected_targets
                        .get(&anchor_idx)
                        .map(|s| s.name.as_str())
                        .or_else(|| cands.first().copied())
                        .unwrap_or("SKEL_Pelvis")
                } else {
                    cands.first().copied().unwrap_or("SKEL_Pelvis")
                };
                let src_profile = actor_profiles.get(&src_h).map(Arc::as_ref);
                let dst_profile = actor_profiles.get(&dst_h).map(Arc::as_ref);
                let (probe_pos_0, resolved_src_b, _) =
                    resolve_actor_pre_ik_bone_or_socket_for_actor(
                        src_actor,
                        src_name,
                        pack_id,
                        snapshot,
                        src_profile,
                        actor_garments.get(&src_h),
                        world,
                    );
                let probe_sock_0 = snapshot.resolve_socket_for_actor(pack_id, src_name, src_profile);
                let src_bone_name_0 = resolved_src_b.unwrap_or(src_name);
                let src_id_0 = resolve_bone_id(src_bone_name_0);
                if src_id_0 == SKEL_L_HAND {
                    if let Some(flags) = owned_hands_by_actor.get_mut(&src_h) {
                        flags[0] = true;
                    }
                } else if src_id_0 == SKEL_R_HAND {
                    if let Some(flags) = owned_hands_by_actor.get_mut(&src_h) {
                        flags[1] = true;
                    }
                }
                let probe_rot_0 = probe_sock_0.map_or_else(
                    || lookup_actor_pre_ik_bone_world_rot(world, src_actor, src_bone_name_0),
                    |s| {
                        (lookup_actor_pre_ik_bone_world_rot(world, src_actor, src_bone_name_0)
                            * euler_deg_to_quat(s.rotation_deg))
                        .normalize()
                    },
                );

                let (corr_base_0, resolved_dst_b, _) =
                    resolve_actor_pre_ik_bone_or_socket_for_actor(
                        dst_actor,
                        dst_name,
                        pack_id,
                        snapshot,
                        dst_profile,
                        actor_garments.get(&dst_h),
                        world,
                    );
                let dst_rot_0 = resolved_dst_b.map_or(dst_actor.root.rotation_quat(), |b| {
                    lookup_actor_pre_ik_bone_world_rot(world, dst_actor, b)
                });
                let corr_sock_0 = snapshot.resolve_socket_for_actor(pack_id, dst_name, dst_profile);
                let corr_landmark_0 = corr_sock_0.and_then(|s| s.anchor_landmark.as_deref());
                let lm_0 = corr_landmark_0.map(|lm| {
                    resolve_semantic_landmark_pre_ik_with_profile(
                        world,
                        dst_actor,
                        lm,
                        dst_profile,
                        corr_base_0,
                        dst_rot_0,
                    )
                });
                let mut corr_pos_0 = lm_0.as_ref().map_or(corr_base_0, |lf| lf.position_world);
                let anchor_off_0 = Vec3::from_array(anchor.offset_local);
                if lm_0.is_none() && anchor_off_0.is_finite() {
                    corr_pos_0 += dst_actor.root.rotation_quat() * anchor_off_0;
                }
                let corr_base_rot_0 = lm_0.as_ref().map_or(dst_rot_0, |lf| lf.rotation_world);
                let corr_rot_0 = corr_sock_0.map_or(corr_base_rot_0, |s| {
                    (corr_base_rot_0 * euler_deg_to_quat(s.rotation_deg)).normalize()
                });
                let inward_0 = (corr_rot_0 * Vec3::Y).normalize_or(Vec3::Y);

                let dst_bone_name_0 = resolved_dst_b.unwrap_or(dst_name);
                let dst_id_0 = resolve_bone_id(dst_bone_name_0);
                let region_0 = classify_corridor_body_region(
                    corr_sock_0.and_then(|s| s.proxy_part.as_deref()),
                    dst_bone_name_0,
                );
                let edge_garment_blocked = node.foreplay_only
                    || actor_garments.get(&dst_h).is_some_and(|slots| {
                        let is_worn = |slot: GarmentSlot| {
                            slots
                                .get(&slot)
                                .is_some_and(|&(st, _, _, _)| st == GarmentState::Worn)
                        };
                        match region_0 {
                            CorridorBodyRegion::PelvisLower => {
                                is_worn(GarmentSlot::Bottom) || is_worn(GarmentSlot::UnderBottom)
                            }
                            CorridorBodyRegion::HeadFace => is_worn(GarmentSlot::Mask),
                            CorridorBodyRegion::TorsoChest => {
                                is_worn(GarmentSlot::Top)
                                    || is_worn(GarmentSlot::UnderTop)
                                    || is_worn(GarmentSlot::Outerwear)
                            }
                            CorridorBodyRegion::Limb | CorridorBodyRegion::Generic => false,
                        }
                    });
                let (c_blend_in, c_blend_out) = node
                    .clips
                    .iter()
                    .find(|c| c.role == anchor.source_role)
                    .map_or((0.0, 0.0), |c| (c.blend_in_sec, c.blend_out_sec));
                let c_clip_w = compute_clip_blend_weight(
                    total_elapsed_sec,
                    elapsed_sec,
                    Some(node.duration_sec),
                    c_blend_in,
                    c_blend_out,
                    node.looping,
                );
                let c_align_gate = if pair_align_active {
                    0.0
                } else if pair_align_duration_sec > 1e-4 && c_blend_in > 1e-4 {
                    let post_align = (total_elapsed_sec - pair_align_duration_sec).max(0.0);
                    smootherstep01((post_align / c_blend_in).clamp(0.0, 1.0))
                } else {
                    1.0
                };
                let horiz_sep = Vec2::new(
                    src_actor.root.position[0] - dst_actor.root.position[0],
                    src_actor.root.position[1] - dst_actor.root.position[1],
                )
                .length();
                let gate_weight = if edge_garment_blocked
                    || (region_0 == CorridorBodyRegion::PelvisLower && horiz_sep >= 0.70)
                {
                    0.0
                } else {
                    (c_clip_w * c_align_gate).clamp(0.0, 1.0)
                };
                let derived_0 = corr_sock_0
                    .and_then(|s| s.biomechanics)
                    .map(|b| b.to_derived_tuning());
                let aim_deg_0 = anchor
                    .max_cone_deg
                    .or_else(|| derived_0.map(|d| d.aim_angle_deg))
                    .unwrap_or(25.0);
                let hold_aim_deg_0 = corr_sock_0
                    .and_then(|s| s.hold_aim_angle_deg)
                    .or_else(|| derived_0.map(|d| d.hold_aim_angle_deg))
                    .unwrap_or(aim_deg_0 + 12.0)
                    .max(aim_deg_0 + 1.0);
                let probe_r_0 = probe_sock_0
                    .and_then(|s| s.entry_radius_m)
                    .unwrap_or(0.02);
                let entry_r_0 = corr_sock_0
                    .and_then(|s| s.entry_radius_m)
                    .unwrap_or(0.03);

                let mut probe_tip_0 = probe_pos_0;
                if let Some(s) = probe_sock_0 {
                    if let Some(dims) = s.prop_dimensions_m {
                        if Vec3::from_array(s.offset_local).length() < 1e-4 {
                            let prop_len = dims[0].max(dims[1]).max(dims[2]);
                            let planned_grip = probe_grip_plans
                                .get(&(
                                    src_h,
                                    dst_h,
                                    hash_canonical_str(src_name),
                                    hash_canonical_str(dst_name),
                                ))
                                .and_then(|p| p.station_fraction);
                            let grip = planned_grip
                                .or(s.grip_station_fraction)
                                .unwrap_or(0.42)
                                .clamp(0.0, 1.0);
                            let raw_to_corr = corr_pos_0 - probe_pos_0;
                            let tip_dir = if raw_to_corr.dot(inward_0) > 0.0 {
                                raw_to_corr.normalize_or(inward_0)
                            } else {
                                inward_0
                            };
                            probe_tip_0 += tip_dir * (prop_len * (1.0 - grip));
                        }
                    }
                }
                let probe_base_0 =
                    lookup_actor_pre_ik_bone_world_pos(world, src_actor, src_bone_name_0);
                let probe_axis_0 = probe_sock_0
                    .and_then(|s| {
                        s.rotation_deg
                            .iter()
                            .any(|a| a.is_finite() && a.abs() > 1e-3)
                            .then(|| (probe_rot_0 * Vec3::Y).normalize_or(Vec3::Y))
                    })
                    .or_else(|| (probe_tip_0 - probe_base_0).try_normalize())
                    .unwrap_or(inward_0);

                spatial_edges.push(SpatialCorridorEdge {
                    edge_id: anchor_idx,
                    src_actor_idx: src_idx,
                    dst_actor_idx: dst_idx,
                    kind: OrificeCorridorKind::classify(corr_landmark_0, dst_name, dst_id_0),
                    src_bone_id: src_id_0,
                    dst_bone_id: dst_id_0,
                    probe_tip_pre_ik_world: probe_tip_0,
                    probe_axis_pre_ik_world: probe_axis_0,
                    orifice_entry_pre_ik_world: corr_pos_0,
                    orifice_inward_tangent_world: inward_0,
                    hold_aim_angle_deg: hold_aim_deg_0,
                    probe_radius_m: probe_r_0,
                    entry_radius_m: entry_r_0,
                    gate_weight,
                });
            }

            let compute_max_crouch = |role_spec: Option<&RoleSpec>,
                                      posture: PostureState,
                                      actor: &ActorSnapshot|
             -> f32 {
                let allow = role_spec.is_none_or(|r| r.allow_pelvis_compensation);
                if !allow || !matches!(posture, PostureState::Standing | PostureState::Wall) {
                    return 0.0;
                }
                let max_flex = role_spec.map_or(45.0, |r| r.max_knee_flex_deg);
                let safe_flex_deg = (max_flex - 8.0).clamp(0.0, 82.0);
                let total_drop = Self::max_pelvis_drop_from_knee_m(actor.skeleton, safe_flex_deg);
                let pre_bones = world.pre_ik_bones_for(actor);
                let current_knee_flex_deg = [
                    (SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_FOOT),
                    (SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_FOOT),
                ]
                .into_iter()
                .filter_map(|(u, m, e)| {
                    let pu = pre_bones.iter().find(|&&(id, _)| id == u)?.1.position_vec3();
                    let pm = pre_bones.iter().find(|&&(id, _)| id == m)?.1.position_vec3();
                    let pe = pre_bones.iter().find(|&&(id, _)| id == e)?.1.position_vec3();
                    Some(
                        (pm - pu)
                            .normalize_or(Vec3::NEG_Z)
                            .angle_between((pe - pm).normalize_or(Vec3::NEG_Z))
                            .to_degrees(),
                    )
                })
                .fold(0.0_f32, f32::max);
                let consumed_drop =
                    Self::max_pelvis_drop_from_knee_m(actor.skeleton, current_knee_flex_deg);
                (total_drop - consumed_drop).clamp(0.0, 0.08)
            };

            let mut spatial_inputs: Vec<SpatialActorInput<'_>> =
                Vec::with_capacity(graph_actors_meta.len());
            for &(role_slot, actor_snap) in &graph_actors_meta {
                let actor_h = actor_snap.handle;
                let profile = actor_profiles.get(&actor_h).map(Arc::as_ref);
                let role_spec = spec.roles.iter().find(|r| r.slot == *role_slot);
                let pre_bones = world.pre_ik_bones_for(actor_snap);
                let vol = build_actor_body_volume_pre_ik(
                    role_slot,
                    actor_snap,
                    node_posture,
                    profile,
                    actor_garments,
                    active_garment_refit,
                    Some(pre_bones),
                    world,
                );
                let max_drop_m = compute_max_crouch(role_spec, node_posture, actor_snap);
                let allow_pelvis_compensation =
                    role_spec.is_none_or(|r| r.allow_pelvis_compensation);
                let max_knee_flex_deg = role_spec.map_or(45.0, |r| r.max_knee_flex_deg);
                spatial_inputs.push(SpatialActorInput {
                    actor: actor_h,
                    skeleton: actor_snap.skeleton,
                    posture: node_posture,
                    root: actor_snap.root,
                    ground_z: actor_snap.root.position[2],
                    allow_pelvis_compensation,
                    max_knee_flex_deg,
                    max_pelvis_drop_m: max_drop_m,
                    pre_ik_bones: pre_bones,
                    body_volume: vol,
                    corridor_owned_hands: owned_hands_by_actor
                        .get(&actor_h)
                        .copied()
                        .unwrap_or([false, false]),
                });
            }

            let dt_graph = if world.delta_sec.is_finite() && world.delta_sec > 1e-6 {
                world.delta_sec.clamp(1.0 / 240.0, 0.25)
            } else {
                1.0 / 60.0
            };
            let graph_out = solve_multi_actor_spatial_graph(
                &spatial_inputs,
                &spatial_edges,
                dt_graph,
                &SpatialGraphConfig::default(),
                spatial_graph_state,
            );

            for pred in graph_out.edges {
                graph_edge_preds.insert(pred.edge_id, pred);
            }

            let sg_clip_hash = hash_canonical_str("__backlot_spatial_graph:clip");
            let sg_mask_hash = hash_canonical_str("__backlot_spatial_graph");
            let sg_fingers_clip_hash = hash_canonical_str("__backlot_spatial_graph_fingers:clip");
            let sg_fingers_mask_hash = hash_canonical_str("__backlot_spatial_graph_fingers");

            for sol in graph_out.actors {
                if sol.pelvis_delta_world.is_finite() {
                    graph_pelvis_deltas.insert(sol.actor, sol.pelvis_delta_world);
                    if sol.pelvis_delta_world.length_squared() > 1e-8 {
                        *desired_pelvis_deltas.entry(sol.actor).or_insert(Vec3::ZERO) +=
                            sol.pelvis_delta_world;
                    }
                }
                if !sol.pose_overrides.is_empty() {
                    let layer_key = (sol.actor, sg_clip_hash, sg_mask_hash);
                    if !active_bclips.contains(&layer_key) {
                        active_bclips.push(layer_key);
                    }
                    next_corridor_layers.insert(layer_key);
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor: sol.actor,
                        clip_hash: sg_clip_hash,
                        bone_mask: sg_mask_hash,
                        additive: true,
                        weight: 1.0,
                        overrides: sol.pose_overrides,
                    });
                }

                let mut max_fh_weight = 0.0_f32;
                for fh in sol.free_hand_contacts.into_iter().flatten() {
                    max_fh_weight = max_fh_weight.max(fh.weight);
                    let target_profile = actor_profiles.get(&fh.target_actor).map(Arc::as_ref);
                    let target_t1_mask = Self::tier1_deform_region_mask_for_actor(
                        target_profile,
                        body_swap_planner.record_for(fh.target_actor),
                    );
                    let target_t1_cov = if target_t1_mask == 0 {
                        DeformTierCoverage::vanilla()
                    } else {
                        DeformTierCoverage::from_region_mask(target_t1_mask)
                    };
                    if fh.contact_intent.indent_depth_m > 1e-4 {
                        if let Some(target_slot) =
                            active_deform_buffer.register_actor(fh.target_actor, target_t1_mask)
                        {
                            fh.contact_intent.emit_deform_fields(
                                active_deform_buffer,
                                target_slot,
                                target_t1_cov,
                            );
                        }
                    }
                    if let Some(wrist_tgt) = fh.wrist_pin_target_world {
                        if fh.wrist_pin_weight > 1e-4
                            && !active_ik_pins.contains_key(&(sol.actor, fh.limb as u32))
                        {
                            next_spatial_hand_pins.insert((sol.actor, fh.limb as u32), fh.limb);
                            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                                actor: sol.actor,
                                limb: fh.limb,
                                target_world: wrist_tgt.to_array(),
                                pole_world: fh.pole_world.to_array(),
                                weight: fh.wrist_pin_weight,
                            });
                        }
                    }
                }
                if !sol.finger_overrides.is_empty() && max_fh_weight > 1e-4 {
                    let layer_key = (sol.actor, sg_fingers_clip_hash, sg_fingers_mask_hash);
                    if !active_bclips.contains(&layer_key) {
                        active_bclips.push(layer_key);
                    }
                    next_corridor_layers.insert(layer_key);
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor: sol.actor,
                        clip_hash: sg_fingers_clip_hash,
                        bone_mask: sg_fingers_mask_hash,
                        additive: false,
                        weight: max_fh_weight.clamp(0.0, 1.0),
                        overrides: sol.finger_overrides,
                    });
                }
            }
        }

        for (&(actor_h, limb_key), &limb) in spatial_graph_hand_pins.iter() {
            if !next_spatial_hand_pins.contains_key(&(actor_h, limb_key)) {
                out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                    actor: actor_h,
                    limb,
                    target_world: [0.0; 3],
                    pole_world: [0.0; 3],
                    weight: 0.0,
                });
            }
        }
        *spatial_graph_hand_pins = next_spatial_hand_pins;

        struct CorridorEffectorRelease {
            offset_local: [f32; 3],
            rot_local: [f32; 4],
            tip_world: [f32; 3],
        }
        let mut corridor_candidate_effectors: BTreeMap<(EntityHandle, u16), CorridorEffectorRelease> =
            BTreeMap::new();
        let mut emitted_corridor_effectors: BTreeSet<(EntityHandle, u16)> = BTreeSet::new();

        for (anchor_idx, anchor) in corridor_anchors {
            let (Some(&src_h), Some(&dst_h)) = (
                roles.get(&anchor.source_role),
                roles.get(&anchor.target_role),
            ) else {
                continue;
            };
            let (Some(src_actor), Some(dst_actor)) = (
                world.actors.iter().find(|a| a.handle == src_h),
                world.actors.iter().find(|a| a.handle == dst_h),
            ) else {
                continue;
            };

            let src_pelvis_delta = graph_pelvis_deltas
                .get(&src_h)
                .copied()
                .unwrap_or(Vec3::ZERO);
            let dst_pelvis_delta = graph_pelvis_deltas
                .get(&dst_h)
                .copied()
                .unwrap_or(Vec3::ZERO);
            let edge_pred = graph_edge_preds.get(&anchor_idx).copied();
            let probe_pred_delta =
                edge_pred.map_or(src_pelvis_delta, |p| p.predicted_probe_delta_world);
            let orifice_pred_delta =
                edge_pred.map_or(dst_pelvis_delta, |p| p.predicted_orifice_delta_world);

            let src_name = anchor.source_bone.as_deref().unwrap_or("SKEL_Pelvis");
            let src_profile = actor_profiles.get(&src_h).map(Arc::as_ref);
            let dst_profile = actor_profiles.get(&dst_h).map(Arc::as_ref);

            // Keep the exact local point, including procedural garment
            // thickness, for both authored FK and the live source transform.
            let (mut probe_tip_pos, resolved_src_bone, _, mut source_offset_local) =
                resolve_actor_bone_or_socket_internal(
                    src_actor,
                    src_name,
                    pack_id,
                    snapshot,
                    src_profile,
                    actor_garments.get(&src_h),
                    world,
                    true,
                );
            probe_tip_pos += probe_pred_delta;
            let probe_socket = snapshot.resolve_socket_for_actor(pack_id, src_name, src_profile);
            let probe_bone_name = resolved_src_bone.unwrap_or(src_name);
            let source_bone_id = resolve_bone_id(probe_bone_name);
            let mut probe_base_pos =
                lookup_actor_pre_ik_bone_world_pos(world, src_actor, probe_bone_name);
            let mut probe_parent_rot =
                lookup_actor_pre_ik_bone_world_rot(world, src_actor, probe_bone_name);
            let mut source_rot_local = probe_socket.map_or([0.0, 0.0, 0.0, 1.0], |s| {
                euler_deg_to_quat(s.rotation_deg).to_array()
            });
            // Epic #34 Phase 2 open-loop corridor probe protection: evaluate the actor's
            // open-loop base `.bclip` FK pose (with exact `base_layer.weight`) continuously
            // whenever a base `.bclip` is active, so animated drinking/stroke trajectories never
            // freeze via Stage-1 `PRE_EXPR_IK` feedback and never snap when IK ramps in/out!
            let has_open_loop_base_bclip = if let Some(base_layer) =
                last_emitted_bclips.values().find(|l| {
                    l.actor == src_h
                        && !l.additive
                        && !is_closed_loop_procedural_clip_hash(l.clip_hash)
                        && !is_pre_expr_ik_clip_hash(l.clip_hash)
                        && !l.overrides.is_empty()
                }) {
                if let Some((open_pos, open_rot)) = eval_open_loop_bone_world_cached(
                    src_actor,
                    &base_layer.overrides,
                    base_layer.weight,
                    world.pre_ik_bones_for(src_actor),
                    source_bone_id,
                    Some(island_cache),
                ) {
                    probe_base_pos = open_pos;
                    probe_parent_rot = open_rot;
                    probe_tip_pos = open_pos
                        + open_rot * Vec3::from_array(source_offset_local)
                        + probe_pred_delta;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            probe_base_pos += src_pelvis_delta;
            let mut probe_base_rot = probe_socket.map_or(probe_parent_rot, |s| {
                (probe_parent_rot * euler_deg_to_quat(s.rotation_deg)).normalize()
            });
            let mut probe_axis_world = probe_socket.and_then(|s| {
                s.rotation_deg
                    .iter()
                    .any(|a| a.is_finite() && a.abs() > 1e-3)
                    .then(|| (probe_base_rot * Vec3::Y).normalize_or(Vec3::Y))
            });

            let measured_prop = world
                .attached_prop_for(src_h, source_bone_id)
                .or_else(|| match source_bone_id {
                    SKEL_R_HAND => world.attached_prop_for(src_h, backlot_bridge::bones::PH_R_HAND),
                    SKEL_L_HAND => world.attached_prop_for(src_h, backlot_bridge::bones::PH_L_HAND),
                    _ => None,
                })
                .filter(|p| p.radius_m.is_finite() && p.radius_m > 1e-4);

            // Engine-agnostic algorithmic grasp synthesis (`cylinder_wrap`, `pinch_neck`,
            // `handle_grip`, `palm_cup`): synthesize natural multi-finger curls and derive exact
            // calibrated prop tip frame when manual offsets are omitted.
            let grasp_archetype = probe_socket.and_then(|s| s.grasp_archetype).or_else(|| {
                measured_prop
                    .filter(|_| source_bone_id == SKEL_L_HAND || source_bone_id == SKEL_R_HAND)
                    .map(|_| GraspArchetype::CylinderWrap)
            });
            if let Some(archetype) = grasp_archetype {
                let prop_geom = build_prop_geometry_for_socket(
                    probe_socket,
                    measured_prop,
                    probe_socket
                        .and_then(|s| s.prop_model.as_deref())
                        .unwrap_or(""),
                );
                let side = if source_bone_id == SKEL_L_HAND
                    || probe_bone_name.contains("_L_")
                    || probe_bone_name.ends_with("_L")
                {
                    HandSide::Left
                } else {
                    HandSide::Right
                };
                let src_bones = world.pre_ik_bones_for(src_actor);
                let has_four_phalanx_fingers = src_bones
                    .iter()
                    .any(|&(id, _)| id == SKEL_L_FINGER13 || id == SKEL_R_FINGER13);
                let explicit_prop_attach = node.keyframes.iter().find_map(|kf| {
                    if kf.kind != KeyframeKind::PropAttach || kf.role != anchor.source_role {
                        return None;
                    }
                    if kf.params.get("detach").and_then(|v| v.as_bool()).unwrap_or(false) {
                        return None;
                    }
                    let off = Self::param_vec3(&kf.params, "offset").unwrap_or([
                        Self::param_f32(&kf.params, "offset_x", 0.0),
                        Self::param_f32(&kf.params, "offset_y", 0.0),
                        Self::param_f32(&kf.params, "offset_z", 0.0),
                    ]);
                    let rot_deg = Self::param_vec3(&kf.params, "rot_deg").unwrap_or([0.0; 3]);
                    let off_v = Vec3::from_array(off);
                    let q = euler_deg_to_quat(rot_deg);
                    let prop_hash = kf
                        .params
                        .get("prop")
                        .and_then(|v| v.as_str())
                        .filter(|p| !p.is_empty())
                        .map(hash_canonical_str);
                    let bone_id = kf
                        .params
                        .get("bone")
                        .and_then(|v| v.as_str())
                        .filter(|b| !b.trim().is_empty())
                        .map_or(SKEL_R_HAND, resolve_bone_id);
                    (off_v.is_finite()
                        && q.is_finite()
                        && (off_v.length_squared() > 1e-8
                            || rot_deg.iter().any(|a| a.is_finite() && a.abs() > 1e-3)))
                    .then_some((off, q, rot_deg, prop_hash, bone_id))
                });
                let explicit_prop_pose_in_hand =
                    explicit_prop_attach.map(|(off, q, ..)| (off, q));
                let grasp_radii = Self::scale_probe_segment_radii(probe_socket, measured_prop);
                let calibrated_hand = src_actor.calibrated_hand(side == HandSide::Right);
                let grasp_req = GraspRequest {
                    side,
                    archetype,
                    prop: prop_geom,
                    hand_scale: 1.0,
                    grip_pressure: 0.78,
                    has_four_phalanx_fingers,
                };
                // Hand clearance: the grip station is planned once per contact engagement so the
                // hand's leading edge stays in front of the opening at the deepest insertion the
                // contact allows; each tick re-solves the fingers at that fixed station.
                let grip_target = Self::corridor_anchor_target(
                    &anchor,
                    corridor_selected_targets.get(&anchor_idx).map(|s| s.name.as_str()),
                );
                let grip_key: ProbeGripKey = (
                    src_h,
                    dst_h,
                    hash_canonical_str(src_name),
                    hash_canonical_str(grip_target),
                );
                let grip_fingerprint = probe_grip_fingerprint(
                    grasp_req.prop.length_m,
                    grasp_req.prop.radius_m,
                    side == HandSide::Right,
                    has_four_phalanx_fingers,
                    explicit_prop_pose_in_hand.is_some(),
                    &anchor,
                    snapshot.resolve_socket_for_actor(pack_id, grip_target, dst_profile),
                );
                // Only when the solved prop tip *is* the probe tip (no authored tip offset) does
                // the grasp decide how much prop is in front of the hand.
                let grasp_drives_tip = probe_socket.and_then(|s| s.grasp_archetype).is_some()
                    && (measured_prop.is_some()
                        || probe_socket.is_some_and(|s| s.prop_dimensions_m.is_some()))
                    && Vec3::from_array(source_offset_local).length_squared() < 1e-8;
                let cached_station = probe_grip_plans
                    .get(&grip_key)
                    .filter(|p| p.matches(&grip_fingerprint))
                    .map(|p| p.station_fraction);
                let grasp_out = if !grasp_drives_tip {
                    synthesize_grasp_with_station(
                        &grasp_req,
                        explicit_prop_pose_in_hand,
                        &grasp_radii,
                        calibrated_hand,
                        probe_socket.and_then(|s| s.grip_station_fraction),
                        probe_socket.and_then(|s| s.tip_station_m),
                    )
                } else if let Some(station) = cached_station {
                    synthesize_grasp_with_station(
                        &grasp_req,
                        explicit_prop_pose_in_hand,
                        &grasp_radii,
                        calibrated_hand,
                        station.or_else(|| probe_socket.and_then(|s| s.grip_station_fraction)),
                        probe_socket.and_then(|s| s.tip_station_m),
                    )
                } else {
                    let (plan, standoff_measured, fingerprint) = Self::plan_probe_grip_for_contact(
                        &anchor,
                        grip_target,
                        pack_id,
                        snapshot,
                        world,
                        dst_actor,
                        dst_profile,
                        probe_socket,
                        measured_prop,
                        &grasp_req,
                        explicit_prop_pose_in_hand,
                        &grasp_radii,
                        calibrated_hand,
                    );
                    probe_grip_plans.insert(
                        grip_key,
                        ProbeGripClearance::from_plan(&plan, standoff_measured, fingerprint),
                    );
                    plan.grasp
                };
                // Authored-grip-first contract (Epic #34 Pillar 3.4):
                // If the actor's authored `.bclip` already drives fingers on `side`, preserve
                // the artist-authored finger pose verbatim whenever clear of the prop SDF, and
                // apply ONLY local outward SDF clamping (<= 15 deg) to penetrating digits.
                // Fall back to full procedural grasp synthesis only on fingerless `.bclip`s.
                let mut authored_finger_overrides: Vec<BonePoseOverride> = Vec::new();
                for layer in last_emitted_bclips.values() {
                    if layer.actor != src_h
                        || layer.additive
                        || layer.weight <= 1e-3
                        || is_closed_loop_procedural_clip_hash(layer.clip_hash)
                        || is_pre_expr_ik_clip_hash(layer.clip_hash)
                    {
                        continue;
                    }
                    for ov in &layer.overrides {
                        if finger_bone_hand_side(ov.bone_id) == Some(side) {
                            if let Some(existing) = authored_finger_overrides
                                .iter_mut()
                                .find(|e| e.bone_id == ov.bone_id)
                            {
                                *existing = *ov;
                            } else {
                                authored_finger_overrides.push(*ov);
                            }
                        }
                    }
                }
                let effective_finger_overrides =
                    if has_authored_finger_tracks(&authored_finger_overrides, side) {
                        let (clamped, _, _) = clamp_authored_fingers_to_prop_sdf(
                            &grasp_req,
                            grasp_out.prop_centroid_in_hand_m,
                            grasp_out.prop_rot_in_hand,
                            &grasp_radii,
                            calibrated_hand,
                            &authored_finger_overrides,
                        );
                        clamped
                    } else {
                        grasp_out.finger_overrides
                    };
                if !effective_finger_overrides.is_empty() {
                    let (src_blend_in, src_blend_out) = node
                        .clips
                        .iter()
                        .find(|c| c.role == anchor.source_role)
                        .map_or((0.0, 0.0), |c| (c.blend_in_sec, c.blend_out_sec));
                    let grasp_weight = compute_clip_blend_weight(
                        total_elapsed_sec,
                        elapsed_sec,
                        Some(node.duration_sec),
                        src_blend_in,
                        src_blend_out,
                        node.looping,
                    );
                    let grasp_clip_hash = hash_canonical_str("__backlot_grasp_fingers:clip");
                    let grasp_mask_hash = hash_canonical_str("__backlot_grasp_fingers");
                    let layer_key = (src_h, grasp_clip_hash, grasp_mask_hash);
                    if !active_bclips.contains(&layer_key) {
                        active_bclips.push(layer_key);
                    }
                    next_corridor_layers.insert(layer_key);
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor: src_h,
                        clip_hash: grasp_clip_hash,
                        bone_mask: grasp_mask_hash,
                        additive: false,
                        weight: grasp_weight,
                        overrides: effective_finger_overrides,
                    });
                }
                // The solver seats the measured prop against the palm. Move the live attachment
                // to match once, and carry an authored tip socket along with the prop it sits on.
                let palm_seat = Vec3::from_array(grasp_out.palm_seat_shift_in_hand_m);
                if measured_prop.is_some() && palm_seat.length_squared() > 1e-10 {
                    if let Some((off, _, rot_deg, Some(prop_hash), bone_id)) = explicit_prop_attach
                    {
                        let seated = (Vec3::from_array(off) + palm_seat).to_array();
                        let key = (src_h, prop_hash);
                        let already_sent = seated_prop_offsets.get(&key).is_some_and(|prev| {
                            Vec3::from_array(*prev).distance(Vec3::from_array(seated)) < 2.5e-4
                        });
                        if !already_sent {
                            seated_prop_offsets.insert(key, seated);
                            out_cmds.push(SceneCommand::AttachProp {
                                actor: src_h,
                                scene: scene_id,
                                prop_model_hash: prop_hash,
                                bone_id,
                                offset_local: seated,
                                rotation_local_euler_deg: rot_deg,
                            });
                        }
                    }
                    if Vec3::from_array(source_offset_local).length_squared() >= 1e-8 {
                        source_offset_local =
                            (Vec3::from_array(source_offset_local) + palm_seat).to_array();
                        probe_tip_pos += probe_parent_rot * palm_seat;
                    }
                }
                if probe_socket.and_then(|s| s.grasp_archetype).is_some()
                    && (measured_prop.is_some()
                        || probe_socket.is_some_and(|s| s.prop_dimensions_m.is_some()))
                    && Vec3::from_array(source_offset_local).length_squared() < 1e-8
                {
                    source_offset_local = grasp_out.prop_tip_offset_in_hand_m;
                    source_rot_local = grasp_out.prop_tip_rot_in_hand.to_array();
                    probe_tip_pos =
                        probe_base_pos + probe_parent_rot * Vec3::from_array(source_offset_local);
                    probe_base_rot = (probe_parent_rot * grasp_out.prop_tip_rot_in_hand).normalize();
                    probe_axis_world = Some((probe_base_rot * Vec3::Y).normalize_or(Vec3::Y));

                    if explicit_prop_attach.is_none()
                        && (measured_prop.is_some() || calibrated_hand.is_some())
                    {
                        if let Some((prop_hash, attach_bone_id)) =
                            node.keyframes.iter().find_map(|kf| {
                                if kf.kind != KeyframeKind::PropAttach
                                    || kf.role != anchor.source_role
                                {
                                    return None;
                                }
                                if kf
                                    .params
                                    .get("detach")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false)
                                {
                                    return None;
                                }
                                let prop_str = kf
                                    .params
                                    .get("prop")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())?;
                                if let Some(sock_prop) =
                                    probe_socket.and_then(|s| s.prop_model.as_deref())
                                {
                                    if sock_prop != prop_str {
                                        return None;
                                    }
                                }
                                let b_name = kf
                                    .params
                                    .get("bone")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("SKEL_R_Hand");
                                let b_id = if b_name.trim().is_empty() {
                                    SKEL_R_HAND
                                } else {
                                    resolve_bone_id(b_name)
                                };
                                Some((hash_canonical_str(prop_str), b_id))
                            })
                        {
                            let (seated_off, seated_rot) = if attach_bone_id == PH_L_HAND
                                || attach_bone_id == PH_R_HAND
                            {
                                (
                                    grasp_out.prop_centroid_in_socket_m,
                                    grasp_out.prop_rot_in_socket,
                                )
                            } else {
                                (
                                    grasp_out.prop_centroid_in_hand_m,
                                    grasp_out.prop_rot_in_hand,
                                )
                            };
                            let key = (src_h, prop_hash);
                            let emitted_same_tick = out_cmds.iter().any(|c| {
                                matches!(
                                    c,
                                    SceneCommand::AttachProp {
                                        actor,
                                        prop_model_hash,
                                        offset_local,
                                        ..
                                    } if *actor == src_h
                                        && *prop_model_hash == prop_hash
                                        && Vec3::from_array(*offset_local)
                                            .distance(Vec3::from_array(seated_off))
                                            < 2.5e-4
                                )
                            });
                            if emitted_same_tick {
                                seated_prop_offsets.entry(key).or_insert(seated_off);
                            } else {
                                let already_sent =
                                    seated_prop_offsets.get(&key).is_some_and(|prev| {
                                        Vec3::from_array(*prev)
                                            .distance(Vec3::from_array(seated_off))
                                            < 2.5e-4
                                    });
                                if !already_sent {
                                    seated_prop_offsets.insert(key, seated_off);
                                    let (rx, ry, rz) = seated_rot.to_euler(EulerRot::XYZ);
                                    out_cmds.push(SceneCommand::AttachProp {
                                        actor: src_h,
                                        scene: scene_id,
                                        prop_model_hash: prop_hash,
                                        bone_id: attach_bone_id,
                                        offset_local: seated_off,
                                        rotation_local_euler_deg: [
                                            rx.to_degrees(),
                                            ry.to_degrees(),
                                            rz.to_degrees(),
                                        ],
                                    });
                                }
                            }
                        }
                    }
                }
            }
            let probe_base_world = TransformPod::from_glam(probe_base_pos, probe_base_rot);
            corridor_candidate_effectors.insert(
                (src_h, source_bone_id),
                CorridorEffectorRelease {
                    offset_local: source_offset_local,
                    rot_local: source_rot_local,
                    tip_world: probe_tip_pos.to_array(),
                },
            );

            let dst_root_rot = dst_actor.root.rotation_quat();
            let anchor_offset = Vec3::from_array(anchor.offset_local);
            let build_corridor_frame = |cand_name: &str| {
                let (corridor_base_pos, mut resolved_dst_bone, _) =
                    resolve_actor_pre_ik_bone_or_socket_for_actor(
                        dst_actor,
                        cand_name,
                        pack_id,
                        snapshot,
                        dst_profile,
                        actor_garments.get(&dst_h),
                        world,
                    );
                let corridor_socket =
                    snapshot.resolve_socket_for_actor(pack_id, cand_name, dst_profile);
                // Tier-0 Companion Body Contract (C-ABI v0.12): `PreIkAlignmentHint::contact_overrides`
                // takes Frame-T precedence over persistent `AppearanceSurfaceDesc::sockets`, which in
                // turn takes precedence over `body_profile.toml` / pack socket offsets.
                let match_socket_hash = |h: u64| -> bool {
                    if h == 0 {
                        return false;
                    }
                    if hash_canonical_str(cand_name) == h {
                        return true;
                    }
                    cand_name
                        .rsplit_once(':')
                        .is_some_and(|(_, bare)| hash_canonical_str(bare) == h)
                };
                let pre_ik_override = pre_ik_hint.and_then(|hint| {
                    let count = usize::from(hint.contact_override_count).min(hint.contact_overrides.len());
                    hint.contact_overrides[..count]
                        .iter()
                        .copied()
                        .find(|ov| match_socket_hash(ov.socket_hash))
                });
                let dynamic_socket_pose: Option<MicroSolveSocketPose> = pre_ik_override.or_else(|| {
                    dst_profile
                        .and_then(|p| p.resolve_runtime_socket(cand_name))
                        .map(|rs| MicroSolveSocketPose {
                            socket_hash: rs.socket_hash,
                            parent_bone_id: rs.parent_bone_id,
                            offset_local_m: rs.offset_local_m,
                            normal_local: rs.normal_local,
                            opening_radius_m: rs.opening_radius_m,
                        })
                });

                let mut corridor_pos;
                let mut corridor_rot;
                let mut dynamic_radius_override: Option<f32> = None;

                if let Some(dyn_ov) = dynamic_socket_pose.filter(|ov| {
                    ov.offset_local_m.iter().all(|v| v.is_finite())
                        && ov.normal_local.iter().all(|v| v.is_finite())
                }) {
                    if dyn_ov.parent_bone_id > 0 {
                        if let Some(bname) = backlot_bridge::bones::bone_id_to_name(dyn_ov.parent_bone_id) {
                            resolved_dst_bone = Some(bname);
                        }
                    }
                    let dyn_parent_pos = resolved_dst_bone.map_or(dst_actor.root.position_vec3(), |b| {
                        lookup_actor_pre_ik_bone_world_pos(world, dst_actor, b)
                    });
                    let dyn_parent_rot = resolved_dst_bone.map_or(dst_root_rot, |b| {
                        lookup_actor_pre_ik_bone_world_rot(world, dst_actor, b)
                    });
                    corridor_pos = dyn_parent_pos
                        + dyn_parent_rot * Vec3::from_array(dyn_ov.offset_local_m)
                        + orifice_pred_delta;
                    if anchor_offset.is_finite() {
                        corridor_pos += dst_root_rot * anchor_offset;
                    }
                    corridor_rot = Vec3::from_array(dyn_ov.normal_local)
                        .try_normalize()
                        .map_or(dyn_parent_rot, |n_loc| {
                            (dyn_parent_rot * Quat::from_rotation_arc(Vec3::Y, n_loc)).normalize()
                        });
                    if dyn_ov.opening_radius_m.is_finite() && dyn_ov.opening_radius_m > 1e-4 {
                        dynamic_radius_override = Some(dyn_ov.opening_radius_m.clamp(0.004, 0.20));
                    }
                } else {
                    let corridor_parent_rot = resolved_dst_bone.map_or(dst_root_rot, |b| {
                        lookup_actor_pre_ik_bone_world_rot(world, dst_actor, b)
                    });
                    let landmark_frame = corridor_socket
                        .and_then(|s| s.anchor_landmark.as_deref())
                        .map(|landmark| {
                            resolve_semantic_landmark_pre_ik_with_profile(
                                world,
                                dst_actor,
                                landmark,
                                dst_profile,
                                corridor_base_pos,
                                corridor_parent_rot,
                            )
                        });
                    let base_pos = landmark_frame
                        .as_ref()
                        .map_or(corridor_base_pos, |lf| lf.position_world);
                    let base_rot = landmark_frame
                        .as_ref()
                        .map_or(corridor_parent_rot, |lf| lf.rotation_world);
                    corridor_pos = if anchor_offset.is_finite() {
                        base_pos + dst_root_rot * anchor_offset
                    } else {
                        base_pos
                    };
                    corridor_pos += orifice_pred_delta;
                    corridor_rot = corridor_socket.map_or(base_rot, |s| {
                        (base_rot * euler_deg_to_quat(s.rotation_deg)).normalize()
                    });
                }
                let cand_dst_bone_id = resolve_bone_id(resolved_dst_bone.unwrap_or(cand_name));
                if cand_dst_bone_id != SKEL_PELVIS {
                    if let Some(pred) = edge_pred {
                        corridor_rot = (pred.predicted_orifice_rot_delta * corridor_rot).normalize();
                    }
                }
                let corridor_world = TransformPod::from_glam(corridor_pos, corridor_rot);
                let corridor_geom = CorridorGeometry {
                    entry_radius_m: dynamic_radius_override
                        .or_else(|| corridor_socket.and_then(|s| s.entry_radius_m))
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
                };
                (
                    corridor_socket,
                    resolved_dst_bone.map(str::to_string),
                    corridor_pos,
                    corridor_rot,
                    corridor_world,
                    corridor_geom,
                )
            };

            let raw_candidates = anchor.resolved_target_candidates();
            let chosen_dst_owned: String = if raw_candidates.len() > 1 {
                let mut built: Vec<(String, TransformPod, CorridorGeometry, f32, f32, f32)> =
                    Vec::with_capacity(raw_candidates.len());
                for &cand in &raw_candidates {
                    let (csock, _, _, _, cw, cg) = build_corridor_frame(cand);
                    let derived = csock.and_then(|s| s.biomechanics).map(|b| b.to_derived_tuning());
                    let aim_deg = anchor
                        .max_cone_deg
                        .or_else(|| derived.map(|d| d.aim_angle_deg))
                        .unwrap_or(25.0);
                    let hold_deg = csock
                        .and_then(|s| s.hold_aim_angle_deg)
                        .or_else(|| derived.map(|d| d.hold_aim_angle_deg))
                        .unwrap_or(aim_deg + 12.0)
                        .max(aim_deg + 1.0);
                    let approach_deg = csock.and_then(|s| s.approach_angle_deg).unwrap_or(120.0);
                    built.push((cand.to_string(), cw, cg, approach_deg, aim_deg, hold_deg));
                }
                let cand_refs: Vec<CorridorCandidate<'_>> = built
                    .iter()
                    .map(|(id, cw, cg, app, aim, hold)| CorridorCandidate {
                        id: id.as_str(),
                        corridor_world: *cw,
                        corridor: cg.clone(),
                        approach_angle_deg: *app,
                        aim_angle_deg: *aim,
                        hold_aim_angle_deg: *hold,
                    })
                    .collect();
                let prev_locked = corridor_selected_targets.get(&anchor_idx).map(|s| s.name.as_str());
                let sel = select_best_corridor(
                    probe_base_world,
                    probe_tip_pos,
                    probe_axis_world,
                    &cand_refs,
                    prev_locked,
                    &CorridorSelectionConfig::default(),
                );
                let Some(winner) = sel.selected_id else {
                    corridor_selected_targets.remove(&anchor_idx);
                    continue;
                };
                winner
            } else {
                raw_candidates
                    .first()
                    .copied()
                    .unwrap_or("SKEL_Pelvis")
                    .to_string()
            };
            corridor_selected_targets.insert(
                anchor_idx,
                CorridorSelection {
                    grip_command: None,
                    name: chosen_dst_owned.clone(),
                    solved: None,
                },
            );
            let dst_name = chosen_dst_owned.as_str();

            let (
                corridor_socket,
                resolved_dst_bone,
                mut corridor_pos,
                mut corridor_rot,
                mut corridor_world,
                corridor,
            ) = build_corridor_frame(dst_name);

            let probe_segment_radii_m = Self::scale_probe_segment_radii(probe_socket, measured_prop);

            let chain = probe_socket.and_then(|s| {
                if s.chain_bones.is_empty() {
                    None
                } else {
                    Some(ChainProbeGeometry {
                        chain_bone_ids: s.chain_bones.iter().map(|b| resolve_bone_id(b)).collect(),
                        segment_radii_m: probe_segment_radii_m.clone(),
                        max_bend_per_joint_deg: s.max_bend_per_joint_deg.unwrap_or(20.0),
                        segment_lengths_m: s.segment_lengths_m.clone(),
                        bend_cone_range_deg: s.bend_cone_range_deg.unwrap_or(0.0),
                    })
                }
            });

            let probe_radius_m = if !probe_segment_radii_m.is_empty() {
                probe_segment_radii_m.last().copied().unwrap_or(0.02)
            } else if let Some(measured) = measured_prop {
                measured.radius_m
            } else {
                probe_socket
                    .and_then(|s| s.entry_radius_m)
                    .unwrap_or(0.02)
            };
            let raw_probe_yield = probe_socket.and_then(|s| s.compliance).unwrap_or(0.5);
            let raw_corridor_yield = corridor_socket.and_then(|s| s.compliance).unwrap_or(0.5);
            let allow_pelvis_split = raw_probe_yield > 1e-4 || raw_corridor_yield > 1e-4;
            let (solve_probe_yield, solve_corridor_yield) = if allow_pelvis_split {
                (raw_probe_yield, raw_corridor_yield)
            } else {
                (1.0, 0.0)
            };

            let dst_bone_name = resolved_dst_bone.as_deref().unwrap_or(dst_name);
            let region = classify_corridor_body_region(
                corridor_socket.and_then(|s| s.proxy_part.as_deref()),
                dst_bone_name,
            );
            let dst_bone_id = resolve_bone_id(dst_bone_name);
            let corridor_garment_blocked = node.foreplay_only
                || actor_garments.get(&dst_h).is_some_and(|slots| {
                    let is_worn = |slot: GarmentSlot| {
                        slots
                            .get(&slot)
                            .is_some_and(|&(st, _, _, _)| st == GarmentState::Worn)
                    };
                    match region {
                        CorridorBodyRegion::PelvisLower => {
                            is_worn(GarmentSlot::Bottom) || is_worn(GarmentSlot::UnderBottom)
                        }
                        CorridorBodyRegion::HeadFace => is_worn(GarmentSlot::Mask),
                        CorridorBodyRegion::TorsoChest => {
                            is_worn(GarmentSlot::Top)
                                || is_worn(GarmentSlot::UnderTop)
                                || is_worn(GarmentSlot::Outerwear)
                        }
                        CorridorBodyRegion::Limb | CorridorBodyRegion::Generic => false,
                    }
                });

            let corridor_parent_scale = corridor_parent_scale(dst_actor.skeleton);
            // A probe too short to keep its holding hand clear of the opening stops shallower
            // (`free tip length - standoff`), so the tip stops short instead of the hand arriving.
            let grip_key: ProbeGripKey = (
                src_h,
                dst_h,
                hash_canonical_str(src_name),
                hash_canonical_str(dst_name),
            );
            let corridor = match probe_grip_plans.get(&grip_key).filter(|p| p.depth_clamped) {
                Some(plan) => {
                    let cap = plan.effective_max_depth_m / corridor_parent_scale.clamp(0.25, 4.0);
                    let max_depth_m = corridor.max_depth_m.min(cap);
                    CorridorGeometry {
                        max_depth_m,
                        min_depth_m: corridor.min_depth_m.min(max_depth_m),
                        ..corridor
                    }
                }
                None => corridor,
            };
            let stretch_ratio = corridor_socket
                .and_then(|s| s.max_stretch_ratio)
                .filter(|v| v.is_finite() && *v >= 1.0)
                .map(|v| v.clamp(1.0, 4.0))
                .unwrap_or(1.45);

            let mut funnel_cfg = corridor_socket.and_then(CorridorFunnelConfig::from_socket_spec);
            if let Some(lm_radii) = corridor_socket
                .and_then(|s| s.anchor_landmark.as_deref())
                .and_then(|lm| dst_profile.and_then(|p| p.custom_landmarks.get(lm.trim())))
                .and_then(|spec_lm| spec_lm.default_opening_radii_m)
            {
                let cfg = funnel_cfg.get_or_insert_with(|| {
                    corridor_socket
                        .map(CorridorFunnelConfig::from_socket_spec_or_default)
                        .unwrap_or_default()
                });
                if cfg.entry_radius_x_m <= 1e-6 {
                    cfg.entry_radius_x_m = lm_radii[0];
                }
                if cfg.entry_radius_z_m <= 1e-6 {
                    cfg.entry_radius_z_m = lm_radii[1];
                }
            }

            let pair_corridor_key = (src_h, dst_h, dst_name.to_string());
            let history = corridor_hysteresis.entry(pair_corridor_key.clone()).or_default();
            let hyst_state = &mut history.authored;
            hyst_state.last_applied_axial_assist_m = 0.0;

            let dt_eff = if world.delta_sec.is_finite() && world.delta_sec > 1e-6 {
                world.delta_sec.clamp(1.0 / 240.0, 0.25)
            } else {
                1.0 / 60.0
            };

            let (blend_in, blend_out) = node
                .clips
                .iter()
                .find(|c| c.role == anchor.source_role)
                .map_or((0.0, 0.0), |c| (c.blend_in_sec, c.blend_out_sec));
            let clip_w = compute_clip_blend_weight(
                total_elapsed_sec,
                elapsed_sec,
                Some(node.duration_sec),
                blend_in,
                blend_out,
                node.looping,
            );
            let align_gate = if pair_align_active {
                0.0
            } else if pair_align_duration_sec > 1e-4 && blend_in > 1e-4 {
                let post_align = (total_elapsed_sec - pair_align_duration_sec).max(0.0);
                smootherstep01((post_align / blend_in).clamp(0.0, 1.0))
            } else {
                1.0
            };

            let pre_inward_world = (corridor_rot * Vec3::Y).normalize_or(Vec3::Y);
            let pre_raw_local = corridor_rot.inverse() * (probe_tip_pos - corridor_pos);
            let pre_raw_local_y = if pre_raw_local.y.is_finite() {
                pre_raw_local.y
            } else {
                -1.0
            };
            let pre_raw_local_r = if pre_raw_local.x.is_finite() && pre_raw_local.z.is_finite() {
                pre_raw_local.x.hypot(pre_raw_local.z)
            } else {
                10.0
            };
            let axial_front_w = smootherstep01(((pre_raw_local_y + 0.24) / 0.10).clamp(0.0, 1.0));
            let max_d_cap = corridor.max_depth_m.max(0.08) + 0.15;
            let axial_back_w =
                1.0 - smootherstep01(((pre_raw_local_y - max_d_cap) / 0.15).clamp(0.0, 1.0));
            let axial_capture_w = axial_front_w * axial_back_w;
            // Smooth radial-gate: 1.0 across [0.0, 0.35 m] with smooth 0.25 m taper (zero 35 mm deadzone).
            let radial_capture_w =
                1.0 - smootherstep01(((pre_raw_local_r - 0.35) / 0.25).clamp(0.0, 1.0));
            let hemi_dot = (probe_base_pos - corridor_pos)
                .try_normalize()
                .map_or(1.0, |d| d.dot(-pre_inward_world));
            let capture_hemi_w = smootherstep01(((hemi_dot + 0.55) / 0.45).clamp(0.0, 1.0));
            let target_entry_depth = (0.35 * corridor.max_depth_m).clamp(0.015, 0.030);
            let entry_reach_anchor = corridor_pos + pre_inward_world * target_entry_depth;
            let reach_gate = if source_bone_id == SKEL_L_HAND || source_bone_id == SKEL_R_HAND {
                let upper_arm_name = if source_bone_id == SKEL_L_HAND {
                    "SKEL_L_UpperArm"
                } else {
                    "SKEL_R_UpperArm"
                };
                let shoulder_pos = lookup_actor_pre_ik_bone_world_pos(world, src_actor, upper_arm_name)
                    + src_pelvis_delta;
                let arm_reach_m = ((src_actor
                    .skeleton
                    .arm_span_mm
                    .saturating_sub(src_actor.skeleton.shoulder_width_mm)
                    as f32)
                    * 0.5
                    / 1000.0)
                    .clamp(0.35, 1.0);
                let wrist_at_entry_dist = shoulder_pos.distance(
                    entry_reach_anchor - probe_parent_rot * Vec3::from_array(source_offset_local),
                );
                ((1.65 * arm_reach_m - wrist_at_entry_dist) / 0.25).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let is_limb_or_head_effector = matches!(
                source_bone_id,
                SKEL_L_HAND | SKEL_R_HAND | SKEL_L_FOOT | SKEL_R_FOOT | SKEL_HEAD | SKEL_NECK_1
            );
            let contact_capture_w = if is_limb_or_head_effector {
                (axial_capture_w * radial_capture_w * capture_hemi_w * reach_gate).clamp(0.0, 1.0)
            } else {
                0.0
            };
            // Geometry-derived open-loop setback bridging: when heavy torso clearance, obstacle
            // staging, or a shorter-armed initiator (`arm_span_mm < preset_average`) leaves the
            // authored `.bclip` probe axially short of `C(0)`, bridge the exact physical deficit
            // smoothly and strictly monotonically during active approach (zero shift when withdrawn
            // `pre_raw_local_y <= -0.22 m` so withdrawal never latches).
            let (geom_setback_m, clip_shift_m) = if is_limb_or_head_effector
                && corridor.min_depth_m >= 0.0
                && !corridor_garment_blocked
            {
                let sep_excess_m = spec
                    .approach
                    .pair_separation_m
                    .filter(|v| v.is_finite() && *v > 0.05)
                    .map_or(0.0, |base_sep| {
                        let dp =
                            dst_actor.root.position_vec3() - src_actor.root.position_vec3();
                        let actual_sep = dp.x.hypot(dp.y);
                        if actual_sep.is_finite() {
                            (actual_sep - base_sep).max(0.0)
                        } else {
                            0.0
                        }
                    });
                let arm_deficit_m = if source_bone_id == SKEL_L_HAND || source_bone_id == SKEL_R_HAND
                {
                    let ref_skel = SkeletonMetrics::preset_average();
                    let arm_len = |s: SkeletonMetrics| -> f32 {
                        0.80 * (s.arm_span_mm.saturating_sub(s.shoulder_width_mm) as f32) * 0.5
                            / 1000.0
                    };
                    (arm_len(ref_skel) - arm_len(src_actor.skeleton)).max(0.0)
                } else {
                    0.0
                };
                let total = (sep_excess_m + arm_deficit_m).clamp(0.0, 0.16);
                let clip_shift = if has_open_loop_base_bclip {
                    sep_excess_m.min(total)
                } else {
                    0.0
                };
                (total, clip_shift)
            } else {
                (0.0, 0.0)
            };
            let setback_rise =
                smootherstep01(((pre_raw_local_y + 0.22) / 0.12).clamp(0.0, 1.0));
            // Restore the pair spacing in which a base clip was authored.
            // Pre-IK probes already use the staged frame. Any additional arm
            // extension is limited to the distance still missing at entry.
            let gated = |m| m * setback_rise * capture_hemi_w * radial_capture_w * reach_gate;
            let clip_shift = gated(clip_shift_m);
            let remaining = (target_entry_depth - pre_raw_local_y).max(0.0);
            let effective_setback_m = gated(geom_setback_m).min(remaining.max(clip_shift));
            let pre_eff_local_y = pre_raw_local_y + effective_setback_m;
            let pre_entry_r = (corridor.entry_radius_m * corridor_parent_scale).max(1e-4);
            let pre_funnel_m = funnel_cfg
                .as_ref()
                .filter(|f| f.funnel_depth_m.is_finite() && f.funnel_depth_m > 1e-5)
                .map_or((pre_entry_r * 3.0).max(0.15 * corridor_parent_scale), |f| {
                    f.resolved_funnel_depth_m(corridor_parent_scale)
                });
            let pre_approach_w = if pre_eff_local_y >= 0.0 {
                capture_hemi_w
            } else {
                smootherstep01((1.0 + pre_eff_local_y / pre_funnel_m).clamp(0.0, 1.0))
                    * capture_hemi_w
            };
            let pre_eff_w = if corridor_garment_blocked {
                0.0
            } else {
                (clip_w * pre_approach_w.max(contact_capture_w) * align_gate).clamp(0.0, 1.0)
            };

            // Feedforward cooperative counter-aim computed FIRST on `pre_ik_bones_for` (zero
            // `prev_applied_w.inverse()` lag), then analytically applied to `corridor_pos` /
            // `corridor_rot` on the same Frame N so `src_actor` tracks the exact aimed pose.
            let dst_allow_pelvis_comp = spec
                .roles
                .iter()
                .find(|r| r.slot == anchor.target_role)
                .is_none_or(|r| r.allow_pelvis_compensation);
            struct CoopAimProfile {
                clip_key: &'static str,
                mask_key: &'static str,
                sec_id: u16,
                sec_name: &'static str,
                pri_id: u16,
                sec_share: f32,
                pri_share: f32,
                max_deg: f32,
            }
            let coop_profile = match region {
                CorridorBodyRegion::HeadFace => Some(CoopAimProfile {
                    clip_key: "__backlot_corridor_head_aim:clip",
                    mask_key: "__backlot_corridor_head_aim",
                    sec_id: SKEL_NECK_1,
                    sec_name: "SKEL_Neck_1",
                    pri_id: SKEL_HEAD,
                    sec_share: 0.30,
                    pri_share: 0.70,
                    max_deg: 16.0,
                }),
                CorridorBodyRegion::PelvisLower if dst_allow_pelvis_comp => Some(CoopAimProfile {
                    clip_key: "__backlot_corridor_pelvis_aim:clip",
                    mask_key: "__backlot_corridor_pelvis_aim",
                    sec_id: SKEL_SPINE0,
                    sec_name: "SKEL_Spine0",
                    pri_id: SKEL_PELVIS,
                    sec_share: 0.35,
                    pri_share: 0.65,
                    max_deg: 12.0,
                }),
                CorridorBodyRegion::TorsoChest => Some(CoopAimProfile {
                    clip_key: "__backlot_corridor_torso_aim:clip",
                    mask_key: "__backlot_corridor_torso_aim",
                    sec_id: SKEL_SPINE2,
                    sec_name: "SKEL_Spine2",
                    pri_id: SKEL_SPINE3,
                    sec_share: 0.40,
                    pri_share: 0.60,
                    max_deg: 10.0,
                }),
                _ => None,
            };
            let coop_blocked = match region {
                CorridorBodyRegion::HeadFace => {
                    tick_effectors.contains(&(dst_h, SKEL_HEAD))
                        || tick_effectors.contains(&(dst_h, SKEL_NECK_1))
                }
                _ => false,
            };
            let mut coop_world_xform: Option<(Vec3, Quat, Vec3, Quat, Quat)> = None;
            if let (Some(profile), true, false) = (coop_profile, pre_eff_w > 1e-4, coop_blocked) {
                let CoopAimProfile {
                    clip_key,
                    mask_key,
                    sec_id,
                    sec_name,
                    pri_id,
                    sec_share,
                    pri_share,
                    max_deg,
                } = profile;
                let pri_name = match pri_id {
                    SKEL_HEAD => "SKEL_Head",
                    SKEL_PELVIS => "SKEL_Pelvis",
                    _ => "SKEL_Spine3",
                };
                let sec_world_pos =
                    lookup_actor_pre_ik_bone_world_pos(world, dst_actor, sec_name)
                        + dst_pelvis_delta;
                let pri_world_pos =
                    lookup_actor_pre_ik_bone_world_pos(world, dst_actor, pri_name)
                        + dst_pelvis_delta;
                let sec_world_rot = lookup_actor_pre_ik_bone_world_rot(world, dst_actor, sec_name);
                let pri_world_rot = lookup_actor_pre_ik_bone_world_rot(world, dst_actor, pri_name);

                let prev_sec_loc = hyst_state
                    .smoothed_coop_sec_rot
                    .map(|a| Quat::from_array(a).normalize())
                    .filter(|q| q.is_finite());
                let prev_pri_loc = hyst_state
                    .smoothed_coop_pri_rot
                    .map(|a| Quat::from_array(a).normalize())
                    .filter(|q| q.is_finite());
                let resolved_probe_axis = probe_axis_world
                    .or_else(|| (probe_tip_pos - probe_base_pos).try_normalize())
                    .unwrap_or(pre_inward_world);
                let dot = pre_inward_world
                    .dot(resolved_probe_axis)
                    .clamp(-1.0, 1.0);
                let angle_rad = dot.acos();
                let cross = pre_inward_world.cross(resolved_probe_axis);
                let coop_alpha = 1.0 - (-dt_eff / 0.08).exp();
                let (target_sec_loc, target_pri_loc) = if angle_rad.is_finite()
                    && angle_rad > 1e-4
                    && angle_rad < 150.0_f32.to_radians()
                    && cross.length_squared() > 1e-8
                {
                    let world_axis = cross.normalize();
                    let coop_total_rad = (angle_rad * 0.25).min(max_deg.to_radians());
                    let sec_rad = coop_total_rad * sec_share;
                    let pri_rad = coop_total_rad * pri_share;
                    let to_local_delta = |bone_world_rot: Quat, rad: f32| -> Quat {
                        let q_world = Quat::from_axis_angle(world_axis, rad);
                        let mut q_local =
                            (bone_world_rot.inverse() * q_world * bone_world_rot).normalize();
                        if q_local.w < 0.0 {
                            q_local = -q_local;
                        }
                        q_local
                    };
                    (
                        to_local_delta(sec_world_rot, sec_rad),
                        to_local_delta(pri_world_rot, pri_rad),
                    )
                } else {
                    (Quat::IDENTITY, Quat::IDENTITY)
                };
                let mut sm_sec = match prev_sec_loc {
                    Some(p) => {
                        let mut t = target_sec_loc;
                        if p.dot(t) < 0.0 {
                            t = -t;
                        }
                        p.slerp(t, coop_alpha).normalize()
                    }
                    None => target_sec_loc,
                };
                let mut sm_pri = match prev_pri_loc {
                    Some(p) => {
                        let mut t = target_pri_loc;
                        if p.dot(t) < 0.0 {
                            t = -t;
                        }
                        p.slerp(t, coop_alpha).normalize()
                    }
                    None => target_pri_loc,
                };
                if sm_sec.w < 0.0 {
                    sm_sec = -sm_sec;
                }
                if sm_pri.w < 0.0 {
                    sm_pri = -sm_pri;
                }
                let q_sec_local = sm_sec;
                let q_pri_local = sm_pri;

                if q_sec_local.is_finite()
                    && q_pri_local.is_finite()
                    && (Quat::IDENTITY.angle_between(q_sec_local) > 1e-4
                        || Quat::IDENTITY.angle_between(q_pri_local) > 1e-4)
                {
                    hyst_state.smoothed_coop_sec_rot = Some(q_sec_local.to_array());
                    hyst_state.smoothed_coop_pri_rot = Some(q_pri_local.to_array());
                    let aim_clip_hash = hash_canonical_str(clip_key);
                    let aim_mask = hash_canonical_str(mask_key);
                    let layer_key = (dst_h, aim_clip_hash, aim_mask);
                    if !active_bclips.contains(&layer_key) {
                        active_bclips.push(layer_key);
                    }
                    next_corridor_layers.insert(layer_key);
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor: dst_h,
                        clip_hash: aim_clip_hash,
                        bone_mask: aim_mask,
                        additive: true,
                        weight: pre_eff_w,
                        overrides: vec![
                            BonePoseOverride {
                                bone_id: sec_id,
                                local_translation: None,
                                local_rotation: Some(q_sec_local.to_array()),
                                local_scale: None,
                                weight: 1.0,
                            },
                            BonePoseOverride {
                                bone_id: pri_id,
                                local_translation: None,
                                local_rotation: Some(q_pri_local.to_array()),
                                local_scale: None,
                                weight: 1.0,
                            },
                        ],
                    });
                    let q_sec_eff = Quat::IDENTITY.slerp(q_sec_local, pre_eff_w).normalize();
                    let q_pri_eff = Quat::IDENTITY.slerp(q_pri_local, pre_eff_w).normalize();
                    let q_sec_world =
                        (sec_world_rot * q_sec_eff * sec_world_rot.inverse()).normalize();
                    let q_pri_world =
                        (pri_world_rot * q_pri_eff * pri_world_rot.inverse()).normalize();
                    if region == CorridorBodyRegion::PelvisLower {
                        corridor_pos = pri_world_pos + q_pri_world * (corridor_pos - pri_world_pos);
                        corridor_rot = (q_pri_world * corridor_rot).normalize();
                        coop_world_xform = Some((
                            pri_world_pos,
                            Quat::IDENTITY,
                            pri_world_pos,
                            q_pri_world,
                            q_pri_world,
                        ));
                    } else {
                        let q_coop_total = (q_sec_world * q_pri_world).normalize();
                        let pri_after_sec =
                            sec_world_pos + q_sec_world * (pri_world_pos - sec_world_pos);
                        corridor_pos =
                            pri_after_sec + q_coop_total * (corridor_pos - pri_world_pos);
                        corridor_rot = (q_coop_total * corridor_rot).normalize();
                        coop_world_xform = Some((
                            sec_world_pos,
                            q_sec_world,
                            pri_world_pos,
                            q_pri_world,
                            q_coop_total,
                        ));
                    }
                    corridor_world = TransformPod::from_glam(corridor_pos, corridor_rot);
                } else {
                    hyst_state.smoothed_coop_sec_rot = None;
                    hyst_state.smoothed_coop_pri_rot = None;
                }
            } else {
                hyst_state.smoothed_coop_sec_rot = None;
                hyst_state.smoothed_coop_pri_rot = None;
            }

            let raw_waypoints = corridor_socket.map_or(&[][..], |s| s.depth_waypoints.as_slice());
            let corridor_inv_rot = corridor_rot.inverse();
            let mut resolved_waypoints: Vec<crate::corridor::DepthWaypoint> = raw_waypoints
                .iter()
                .map(|wp| {
                    let mut rwp = wp.clone();
                    if let Some(bone_name) = wp.bone.as_deref().filter(|b| !b.trim().is_empty()) {
                        let mut bp = lookup_actor_pre_ik_bone_world_pos(world, dst_actor, bone_name)
                            + dst_pelvis_delta;
                        let mut br = lookup_actor_pre_ik_bone_world_rot(world, dst_actor, bone_name);
                        if let Some((sec_wp, q_sec_w, pri_wp, _, q_total_w)) = coop_world_xform {
                            let pri_after_sec = sec_wp + q_sec_w * (pri_wp - sec_wp);
                            bp = pri_after_sec + q_total_w * (bp - pri_wp);
                            br = (q_total_w * br).normalize();
                        }
                        let off = Vec3::from_array(wp.offset_local);
                        let wp_world = bp + br * (if off.is_finite() { off } else { Vec3::ZERO });
                        let wp_corridor_local = corridor_inv_rot * (wp_world - corridor_pos);
                        if wp_corridor_local.is_finite() {
                            rwp.offset_local = wp_corridor_local.to_array();
                            rwp.depth_m = wp_corridor_local.y.max(0.0);
                            rwp.pre_resolved_corridor_local = true;
                        }
                        if let Some(t_arr) = wp.tangent_local {
                            let t_local = Vec3::from_array(t_arr);
                            if t_local.is_finite() {
                                let t_corridor =
                                    (corridor_inv_rot * (br * t_local)).normalize_or(Vec3::Y);
                                rwp.tangent_local = Some(t_corridor.to_array());
                            }
                        }
                    }
                    rwp
                })
                .collect();
            let mut prev_resolved_pos = Vec3::ZERO;
            let mut cum_arc_s = 0.0_f32;
            let mut had_pre_resolved = false;
            for rwp in &mut resolved_waypoints {
                if rwp.pre_resolved_corridor_local {
                    let p = Vec3::from_array(rwp.offset_local);
                    if p.is_finite() {
                        if !had_pre_resolved {
                            cum_arc_s = p.length();
                            had_pre_resolved = true;
                        } else {
                            cum_arc_s += (p - prev_resolved_pos).length();
                        }
                        rwp.depth_m = cum_arc_s;
                        prev_resolved_pos = p;
                    }
                }
            }
            // Tier 1 Body Contract (`.bsdf` cavity grid): look up the receiving corridor's `.bsdf`
            // grid (actor `body_profile.toml` override first, then socket `sdf_path`), auto-derive
            // centerline waypoints when manual `[[depth_waypoints]]` are omitted, and pass the
            // live grid + parent-bone transform into `CorridorExtendedOptions::corridor_sdf`.
            let corridor_sdf_path = dst_profile
                .and_then(|p| p.resolve_sdf_path(dst_name))
                .or_else(|| corridor_socket.and_then(|s| s.sdf_path.as_deref()));
            let corridor_sdf_binding = corridor_sdf_path.and_then(|rel_path| {
                let grid = local_sdfs?.get_for_pack(Some(pack_id), rel_path)?;
                let parent_pos = lookup_actor_pre_ik_bone_world_pos(world, dst_actor, dst_bone_name);
                let parent_rot = lookup_actor_pre_ik_bone_world_rot(world, dst_actor, dst_bone_name);
                Some((grid.as_ref(), TransformPod::from_glam(parent_pos, parent_rot)))
            });
            if resolved_waypoints.is_empty() {
                if let Some((sdf_grid, parent_tf)) = corridor_sdf_binding {
                    let parent_pos = parent_tf.position_vec3();
                    let parent_rot_inv = parent_tf.rotation_quat().inverse();
                    let scale_inv = 1.0 / corridor_parent_scale.clamp(0.25, 4.0);
                    let entry_parent_local = (parent_rot_inv * (corridor_pos - parent_pos)) * scale_inv;
                    let inward_parent_local =
                        (parent_rot_inv * (corridor_rot * Vec3::Y)).normalize_or(Vec3::Y);
                    let samples = sdf_grid.extract_corridor_profile(
                        entry_parent_local,
                        inward_parent_local,
                        corridor.max_depth_m.max(0.02),
                        5,
                    );
                    if samples.len() >= 2 {
                        let parent_rot = parent_tf.rotation_quat();
                        let inv_c_rot = corridor_rot.inverse();
                        for s in samples {
                            let pt_world = parent_pos + parent_rot * (s.center_local * corridor_parent_scale);
                            let pt_corridor_local = inv_c_rot * (pt_world - corridor_pos);
                            if pt_corridor_local.is_finite() {
                                resolved_waypoints.push(crate::corridor::DepthWaypoint {
                                    depth_m: s.depth_m * corridor_parent_scale,
                                    bone: None,
                                    offset_local: pt_corridor_local.to_array(),
                                    tangent_local: None,
                                    radius_m: Some(s.lumen_radius_m),
                                    corner_smoothing: Some(0.9),
                                    pre_resolved_corridor_local: true,
                                });
                            }
                        }
                    }
                }
            }
            let hysteresis_cfg = corridor_socket.and_then(|s| {
                if s.hold_aim_angle_deg.is_some() || s.approach_angle_deg.is_some() {
                    let hold_deg = s
                        .hold_aim_angle_deg
                        .unwrap_or(corridor.max_cone_deg + 12.0)
                        .max(corridor.max_cone_deg);
                    Some(CorridorConeHysteresisConfig {
                        aim_angle_deg: corridor.max_cone_deg,
                        hold_aim_angle_deg: hold_deg,
                        approach_angle_deg: s.approach_angle_deg,
                    })
                } else {
                    None
                }
            });
            let biomechanics = corridor_socket
                .and_then(|s| s.biomechanics)
                .or_else(|| probe_socket.and_then(|s| s.biomechanics));
            let stroke_drag = probe_socket
                .and_then(|s| s.stroke_drag)
                .or_else(|| corridor_socket.and_then(|s| s.stroke_drag));
            let stroke_ft = probe_socket
                .and_then(|s| s.stroke_follow_through)
                .or_else(|| corridor_socket.and_then(|s| s.stroke_follow_through));
            let hand_grip = if stroke_drag.is_some() || stroke_ft.is_some() {
                Some(HandGripConformingConfig {
                    stroke_drag: stroke_drag.unwrap_or(0.5),
                    stroke_follow_through: stroke_ft.unwrap_or(0.35),
                    ..HandGripConformingConfig::default()
                })
            } else {
                None
            };

            // Epic #34 Phase 2 open-loop kinematics + truthful post-IK contact telemetry:
            // `solve_corridor_contact_tapered` runs on the 100% open-loop `.bclip` probe so
            // `hyst_state` and `kinematics_target` (`SetSixDofEffector` -> `PRE_EXPR_IK`) have
            // zero closed-loop feedback and zero velocity spikes during blend/release.
            let _ = island_cache;
            // Apply horizontal staging/arm setback strictly along the actor-to-actor horizontal
            // approach vector (never plunging vertically downward when a partner tilts their head
            // back to drink!).
            let approach_fwd_xy = {
                let d = dst_actor.root.position_vec3() - src_actor.root.position_vec3();
                Vec3::new(d.x, d.y, 0.0)
                    .try_normalize()
                    .unwrap_or_else(|| (corridor_rot * Vec3::Y).normalize_or(pre_inward_world))
            };
            let solve_probe_tip_pos = probe_tip_pos + approach_fwd_xy * effective_setback_m;
            hyst_state.last_applied_axial_assist_m = effective_setback_m;
            let solve_input = CorridorSolveInput {
                corridor_world,
                corridor,
                probe_base_world,
                probe_tip_world: solve_probe_tip_pos,
                probe_radius_m,
                chain,
                prev_depth_m: history.authored_depth_m,
                dt: world.delta_sec,
                probe_yield: solve_probe_yield,
                corridor_yield: solve_corridor_yield,
            };

            let ext_opts = CorridorExtendedOptions {
                waypoints: &resolved_waypoints,
                cone_hysteresis: hysteresis_cfg,
                hand_grip,
                biomechanics,
                parent_scale: corridor_parent_scale,
                probe_axis_world,
                probe_segment_radii_m: &probe_segment_radii_m,
                corridor_sdf: corridor_sdf_binding,
            };
            let tip_to_base_radii: Vec<f32> =
                probe_segment_radii_m.iter().copied().rev().collect();
            let probe_length_m = corridor_probe_length_m(measured_prop, probe_socket);
            let max_safe_dilation_override = corridor_socket
                .and_then(|s| s.max_stretch_ratio)
                .filter(|v| v.is_finite() && *v >= 1.0)
                .map(|r| {
                    (solve_input.corridor.entry_radius_m * corridor_parent_scale).max(1e-4)
                        * r.clamp(1.0, 4.0)
                });
            let taper_spec = (!tip_to_base_radii.is_empty()).then_some(TaperedProbeSpec {
                segment_radii_tip_to_base_m: &tip_to_base_radii,
                probe_length_m,
                max_safe_dilation_m: max_safe_dilation_override,
            });
            let mut has_observation = true;
            let mut measured_weight = 0.0;
            let mut taper_out = solve_corridor_contact_tapered(
                &solve_input,
                &ext_opts,
                taper_spec.as_ref(),
                funnel_cfg.as_ref(),
                Some(hyst_state),
            );
            history.authored_depth_m = Some(taper_out.base.base.telemetry.depth_m);
            // Measure the post-IK source tip against the predicted receiver
            // frame on every tick, including zero-setback and clip-free solves.
            // Neither authored depth nor a native fallback rig is evidence.
            // Keep measuring during withdrawal, but a lingering live hand
            // cannot reacquire contact after the authored probe withdraws.
            let withdrawing =
                pre_eff_local_y < 0.0 && !taper_out.base.base.telemetry.entry_contact;
            // TransformPod::rotation_quat substitutes identity for invalid
            // data. Validate raw rotations before using them as evidence.
            let measured = (!src_actor.flags.contains(backlot_bridge::ActorStateFlags::BONES_REFERENCE_FALLBACK))
                .then(|| world.bones_for(src_actor))
                .into_iter()
                .flatten()
                .find(|(id, _)| *id == source_bone_id)
                .and_then(|(_, tf)| {
                    let q = Quat::from_array(tf.rotation);
                    let src = Quat::from_array(source_rot_local);
                    let valid = |r: Quat| {
                        let n = r.length_squared();
                        n.is_finite() && n > 1e-6
                    };
                    if !valid(q) || !valid(src) {
                        return None;
                    }
                    let pos = tf.position_vec3();
                    let rot = q.normalize();
                    let tip = pos + rot * Vec3::from_array(source_offset_local);
                    tip.is_finite().then_some((pos, tip, rot * src.normalize()))
                });
            if let Some((live_pos, live_tip, live_base_rot)) = measured {
                let live_axis = probe_axis_world
                    .map(|_| (live_base_rot * Vec3::Y).normalize_or(Vec3::Y));
                let actual_input = CorridorSolveInput {
                    probe_base_world: TransformPod::from_glam(live_pos, live_base_rot),
                    probe_tip_world: live_tip,
                    prev_depth_m: prev_corridor_depths.get(&pair_corridor_key).copied(),
                    // This pass consumes telemetry only. The options already
                    // carry segment radii, so skip chain cloning and conformance.
                    chain: None,
                    corridor: solve_input.corridor.clone(),
                    ..solve_input
                };
                let actual_opts = CorridorExtendedOptions {
                    probe_axis_world: live_axis,
                    ..ext_opts.clone()
                };
                let (observed, rim, approach) = crate::corridor::observe_corridor_contact_tapered(
                    &actual_input,
                    &actual_opts,
                    taper_spec.as_ref(),
                    funnel_cfg.as_ref(),
                    Some(&mut history.observed),
                );
                measured_weight = approach;
                let approaching_entry = observed.depth_m < 0.0
                    && observed.axial_velocity_mps >= 0.0
                    && observed.capture_state == crate::corridor::CorridorCaptureState::Approaching;
                taper_out.base.base.telemetry = observed;
                taper_out.rim_radius_at_entry_m = rim;
                if withdrawing && !approaching_entry {
                    veto_corridor_contact(
                        &mut taper_out.base.base.telemetry,
                        crate::corridor::CorridorCaptureState::Disengaged,
                    );
                    history.observed.reset();
                }
            } else {
                history.observed.reset();
                has_observation = false;
                taper_out.base.base.telemetry = Default::default();
            }
            if corridor_garment_blocked {
                taper_out.base.approach_weight = 0.0;
                taper_out.base.cone_locked = false;
                taper_out.base.base.probe_position_correction_world = Vec3::ZERO;
                taper_out.base.base.corridor_position_correction_world = Vec3::ZERO;
                taper_out.base.base.kinematics_target.kinematic_weight = 0.0;
                taper_out.base.base.kinematics_target.is_engaged = false;
                veto_corridor_contact(
                    &mut taper_out.base.base.telemetry,
                    crate::corridor::CorridorCaptureState::Missed,
                );
                hyst_state.capture_state = crate::corridor::CorridorCaptureState::Missed;
                history.observed.reset();
            }
            let mut ext_out = taper_out.base;
            // Preserve the authored guide for IK. Reactions use only the live
            // sample. A probe near the rim can prompt anticipatory opening,
            // but a radial miss must not supply wall depth or contact pressure.
            let guide_weight = ext_out.approach_weight;
            let tel = &mut ext_out.base.telemetry;
            let release = !tel.entry_contact;
            let anticipating = tel.capture_state == crate::corridor::CorridorCaptureState::Approaching
                && tel.axial_velocity_mps >= 0.0;
            let residual = release.then(|| std::mem::take(tel));
            if let Some(sample) = residual.as_ref().filter(|_| anticipating) {
                tel.anticipated_radial_strain = sample.anticipated_radial_strain;
                tel.effective_probe_radius_m = sample.effective_probe_radius_m;
            }
            let reaction_weight = if release { 0.0 } else { measured_weight };
            let opening_weight = if anticipating { measured_weight } else { reaction_weight };
            ext_out.approach_weight = opening_weight;
            ext_out.base.clamped_depth_m = tel.depth_m.max(0.0);
            let eff_rim_radius_m = if taper_out.rim_radius_at_entry_m.is_finite()
                && taper_out.rim_radius_at_entry_m > 1e-5
            {
                taper_out.rim_radius_at_entry_m
            } else {
                probe_radius_m
            };

            let region_mask = deform_region_mask_for_corridor_region(region);
            let tier1_mask = Self::tier1_deform_region_mask_for_actor(
                dst_profile,
                body_swap_planner.record_for(dst_h),
            );
            let tier1_coverage = if tier1_mask == 0 {
                DeformTierCoverage::vanilla()
            } else {
                DeformTierCoverage::from_region_mask(tier1_mask)
            };
            let explicit_soft_profile = corridor_socket.and_then(|s| s.soft_tissue_profile.as_deref());
            let soft_preset = infer_soft_tissue_preset(region, dst_name, explicit_soft_profile);
            let soft_out = soft_preset.map(|preset| {
                // `WorldSnapshot::bones` only snapshots body/finger bones (+ 6 landmarks on live
                // RDR2) and does not enumerate the full `@role:face.*` sub1 rig. Leaving
                // `available_bone_ids: None` for default semantic facial solving lets
                // `AnatomicalFacialSolver` emit all `@role:face.*` roles while `backlot-native`
                // safely filters against live sub1 on apply. Non-oral / explicit-profile regions
                // still filter against snapshot bones so vanilla rigs fall back to Tier 2.
                let use_semantic_facial =
                    preset == SoftTissueRegionPreset::Oral && explicit_soft_profile.is_none();
                let avail_ids: Vec<u16> = if use_semantic_facial {
                    Vec::new()
                } else {
                    world
                        .pre_ik_bones_for(dst_actor)
                        .iter()
                        .map(|&(id, _)| id)
                        .collect()
                };
                let available_bone_ids = if use_semantic_facial {
                    None
                } else {
                    Some(avail_ids.as_slice())
                };
                let soft_slot = active_deform_buffer
                    .register_actor(dst_h, tier1_mask)
                    .unwrap_or(0);
                solve_anatomical_soft_tissue(
                    soft_tissue_state,
                    &AnatomicalSoftTissueInput {
                        actor: dst_h,
                        actor_slot: soft_slot,
                        region_key: dst_name,
                        preset,
                        profile_name: explicit_soft_profile,
                        body_profile: dst_profile,
                        available_bone_ids,
                        corridor_world,
                        telemetry: &ext_out.base.telemetry,
                        approach_weight: opening_weight,
                        probe_radius_m: eff_rim_radius_m,
                        dt: world.delta_sec,
                    },
                )
            });

            if let Some(preset) = soft_preset {
                let resolved_p = soft_out
                    .as_ref()
                    .map(|so| so.resolved_preset)
                    .unwrap_or(preset);
                let morph_region = match resolved_p {
                    SoftTissueRegionPreset::Oral => Some(MorphOrificeRegion::Oral),
                    SoftTissueRegionPreset::PelvicVaginal => Some(MorphOrificeRegion::Vaginal),
                    SoftTissueRegionPreset::PelvicAnal | SoftTissueRegionPreset::GluteCleft => {
                        Some(MorphOrificeRegion::Anal)
                    }
                    _ => None,
                };
                if let Some(m_region) = morph_region {
                    if !release {
                        let rest_r = corridor_socket
                            .and_then(|s| s.entry_radius_m)
                            .unwrap_or(0.014)
                            .clamp(0.004, 0.060);
                        let max_safe_r = (rest_r * stretch_ratio).max(rest_r + 0.008);
                        let w = solve_body_morph_weights(
                            m_region,
                            eff_rim_radius_m,
                            rest_r,
                            max_safe_r,
                            ext_out.base.telemetry.depth_m,
                            taper_out
                                .effective_max_depth_m
                                .max(solve_input.corridor.max_depth_m),
                            ext_out.base.telemetry.smoothed_axial_vel_mps,
                            ext_out.base.telemetry.normalized_depth,
                            ext_out.base.telemetry.radial_offset_m[0],
                        );
                        active_morph_weights
                            .entry(dst_h)
                            .and_modify(|existing| *existing = existing.merged_max(w))
                            .or_insert(w);
                    }
                }
            }

            if let Some(actor_slot) = active_deform_buffer.register_actor(dst_h, tier1_mask) {
                if !release || anticipating {
                    emit_corridor_deform_fields(
                        active_deform_buffer,
                        corridor_world,
                        &solve_input.corridor,
                        &resolved_waypoints,
                        &ext_out,
                        eff_rim_radius_m,
                        region_mask,
                        actor_slot,
                        tier1_coverage,
                    );
                }
                if let Some(ref so) = soft_out {
                    for intent in &so.deform_intents {
                        let mut pod = intent.pod;
                        if (tier1_mask & pod.region_mask) == 0 {
                            pod.flags &= !DEFORM_FLAG_MICRO_SURFACE_ONLY;
                        }
                        let _ = active_deform_buffer.push_primitive(pod);
                    }
                }
            }

            let out = ext_out.base;

            // Generalized profile-driven anatomical soft-tissue Tier 1 bone overrides
            // (`@role:face.*`, `@role:aux.pelvis_ring_*`, `labia_*`, `sphincter_ring`, etc.)
            // with strict unity-scale invariant (`local_scale: None`).
            if let Some(so) = soft_out {
                if !so.bone_overrides.is_empty()
                    && (opening_weight > 1e-3 || so.effective_opening > 1e-3)
                {
                    let (clip_key, mask_key) =
                        if so.resolved_preset == SoftTissueRegionPreset::Oral {
                            ("__backlot_anatomical_facial:clip", "__backlot_anatomical_facial")
                        } else {
                            (
                                "__backlot_anatomical_soft_tissue:clip",
                                "__backlot_anatomical_soft_tissue",
                            )
                        };
                    let soft_clip_hash = hash_canonical_str(clip_key);
                    let soft_mask_hash = hash_canonical_str(mask_key);
                    let layer_key = (dst_h, soft_clip_hash, soft_mask_hash);
                    if !active_bclips.contains(&layer_key) {
                        active_bclips.push(layer_key);
                    }
                    next_corridor_layers.insert(layer_key);
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor: dst_h,
                        clip_hash: soft_clip_hash,
                        bone_mask: soft_mask_hash,
                        additive: true,
                        weight: 1.0,
                        overrides: so.bone_overrides,
                    });
                }
            }

            // Optional multi-part surface contact synthesis (`orifice_seal`, `surface_press`,
            // `surface_slide`, `hand_body_wrap`, `limb_capsule_wrap`) when specified on corridor
            // or probe sockets.
            if let Some(archetype) = probe_socket
                .and_then(|s| s.contact_archetype)
                .or_else(|| corridor_socket.and_then(|s| s.contact_archetype))
                .filter(|_| !release)
            {
                let dst_vol = build_actor_body_volume(
                    &anchor.target_role,
                    dst_actor,
                    node.posture_for_role(&anchor.target_role)
                        .unwrap_or_else(|| node.primary_posture()),
                    dst_profile,
                    actor_garments,
                    active_garment_refit,
                    None,
                    world,
                );
                let target_part = corridor_socket
                    .and_then(|s| s.proxy_part.as_deref())
                    .unwrap_or_else(|| target_bone_to_proxy_parts(Some(dst_bone_name))[0]);
                let sdf_opt = resolve_target_sdf_for_actor(
                    local_sdfs,
                    (!pack_id.is_empty()).then_some(pack_id),
                    dst_profile,
                    corridor_socket,
                    target_part,
                );
                let target_surface = match sdf_opt {
                    Some(grid) => {
                        let bone_world = TransformPod::from_glam(
                            lookup_actor_pre_ik_bone_world_pos(world, dst_actor, dst_bone_name)
                                + dst_pelvis_delta,
                            lookup_actor_pre_ik_bone_world_rot(world, dst_actor, dst_bone_name),
                        );
                        SurfaceWrapTarget::LocalSdf {
                            grid,
                            bone_world,
                            parent_scale: 1.0,
                        }
                    }
                    None => SurfaceWrapTarget::BodyVolume(&dst_vol),
                };
                let mut cs_in = ContactSynthInput::new(
                    archetype,
                    TransformPod::from_glam(probe_tip_pos, probe_base_rot),
                    target_surface,
                );
                cs_in.source_bone_id = Some(source_bone_id);
                cs_in.source_bones = world.pre_ik_bones_for(src_actor);
                cs_in.source_skeleton = Some(src_actor.skeleton);
                cs_in.target_part_name = Some(target_part);
                cs_in.target_opening_world = Some(corridor_world);
                cs_in.opening_radii_m = funnel_cfg
                    .as_ref()
                    .map(|f| f.resolved_radii_m(solve_input.corridor.entry_radius_m, 1.0))
                    .map_or(
                        [solve_input.corridor.entry_radius_m; 2],
                        |(rx, rz)| [rx, rz],
                    );
                cs_in.pressure = (0.35 * reaction_weight
                    + 0.65 * out.telemetry.normalized_depth)
                    .clamp(0.0, 1.0);
                cs_in.effector_radius_m = probe_radius_m;
                cs_in.dt = if world.delta_sec.is_finite() && world.delta_sec > 1e-6 {
                    world.delta_sec
                } else {
                    1.0 / 60.0
                };
                let fric_state = contact_friction_states
                    .entry((src_h, dst_name.to_string()))
                    .or_default();
                let mut cs_out = ContactSynthOutput::default();
                synthesize_body_contact_into(&cs_in, Some(fric_state), &mut cs_out);

                if !cs_out.bone_overrides.is_empty() && reaction_weight > 1e-3 {
                    let cs_clip_hash = hash_canonical_str("__backlot_corridor_contact_synth:clip");
                    let cs_mask_hash = hash_canonical_str("__backlot_corridor_contact_synth");
                    let layer_key = (src_h, cs_clip_hash, cs_mask_hash);
                    if !active_bclips.contains(&layer_key) {
                        active_bclips.push(layer_key);
                    }
                    next_corridor_layers.insert(layer_key);
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor: src_h,
                        clip_hash: cs_clip_hash,
                        bone_mask: cs_mask_hash,
                        additive: false,
                        weight: reaction_weight.clamp(0.0, 1.0),
                        overrides: cs_out.bone_overrides,
                    });
                }
                if !cs_out.surface_contacts.is_empty() {
                    if let Some(actor_slot) = active_deform_buffer.register_actor(dst_h, tier1_mask)
                    {
                        for sc in &cs_out.surface_contacts {
                            sc.emit_deform_fields(active_deform_buffer, actor_slot, tier1_coverage);
                        }
                    }
                }
            }

            let telemetry_key = if !next_telemetry.contains_key(dst_name) {
                dst_name.to_string()
            } else {
                let role_key = format!("{}:{dst_name}", anchor.target_role);
                if !next_telemetry.contains_key(&role_key) {
                    role_key
                } else {
                    format!("{}->{}:{dst_name}", anchor.source_role, anchor.target_role)
                }
            };
            if has_observation {
                let sample = residual.as_ref().unwrap_or(&out.telemetry);
                next_pair_telemetry.insert(pair_corridor_key.clone(), sample.clone());
                next_telemetry.insert(telemetry_key.clone(), sample.clone());
                next_owners.insert(telemetry_key, (src_h, dst_h, region, dst_bone_id));
                if let (Some(selected), Some(model)) = (
                    corridor_selected_targets.get_mut(&anchor_idx),
                    probe_socket.and_then(|s| s.prop_model.as_deref()),
                ) {
                    selected.solved = Some(SolvedPropContact {
                        sample: backlot_bridge::pose_capture::SolverContact {
                            tick: world.tick,
                            depth_m: sample.depth_m,
                            radial_offset_m: sample.radial_offset_m,
                            entry_contact: sample.entry_contact,
                        },
                        source: src_h,
                        target: dst_h,
                        prop_hash: hash_canonical_str(model),
                        target_bone: dst_bone_id,
                    });
                }
                prev_corridor_depths.insert(pair_corridor_key, sample.depth_m);
            } else {
                prev_corridor_depths.remove(&pair_corridor_key);
            }

            if allow_pelvis_split
                && raw_probe_yield > 1e-4
                && out.probe_position_correction_world.length_squared() > 1e-8
            {
                *desired_pelvis_deltas.entry(src_h).or_insert(Vec3::ZERO) +=
                    out.probe_position_correction_world;
            }
            if allow_pelvis_split
                && raw_corridor_yield > 1e-4
                && out.corridor_position_correction_world.length_squared() > 1e-8
            {
                *desired_pelvis_deltas.entry(dst_h).or_insert(Vec3::ZERO) +=
                    out.corridor_position_correction_world;
            }

            let eff_guide_w = if corridor_garment_blocked {
                0.0
            } else {
                guide_weight.max(contact_capture_w)
            };
            let raw_eff_w = (clip_w * eff_guide_w * align_gate).clamp(0.0, 1.0);
            let eff_w = if blend_in > 1e-4 && world.delta_sec.is_finite() && world.delta_sec > 1e-6
            {
                let tau = 0.035_f32;
                let alpha = 1.0 - (-world.delta_sec / tau).exp();
                hyst_state.eff_w_smooth = (hyst_state.eff_w_smooth
                    + (raw_eff_w - hyst_state.eff_w_smooth) * alpha)
                    .clamp(0.0, 1.0);
                hyst_state.eff_w_smooth
            } else {
                hyst_state.eff_w_smooth = raw_eff_w;
                raw_eff_w
            };
            hyst_state.last_full_pos_corr_world = [0.0; 3];
            hyst_state.smoothed_target_tip_world = None;
            hyst_state.smoothed_target_rot_world = None;

            let align_mode = probe_socket.and_then(|s| s.align_mode).unwrap_or_else(|| {
                let is_radial_grasp = matches!(
                    probe_socket.and_then(|s| s.grasp_archetype),
                    Some(GraspArchetype::CylinderWrap | GraspArchetype::PinchNeck)
                );
                let is_chain = probe_socket.is_some_and(|s| s.kind == SocketKind::Chain);
                let lower_dst = dst_name.to_ascii_lowercase();
                let is_symmetric_corridor = matches!(
                    region,
                    CorridorBodyRegion::HeadFace
                        | CorridorBodyRegion::PelvisLower
                        | CorridorBodyRegion::Limb
                ) || lower_dst.contains("tongue")
                    || lower_dst.contains("mouth")
                    || lower_dst.contains("oral")
                    || lower_dst.contains("vagin")
                    || lower_dst.contains("anal");
                if is_radial_grasp || is_chain || is_symmetric_corridor {
                    EffectorAlignMode::AlignNormal
                } else {
                    EffectorAlignMode::Full6DoF
                }
            });

            if let Some(plan) = probe_grip_plans.get_mut(&grip_key) {
                plan.last_hand_entry_clearance_m = f32::NAN;
            }
            if eff_w > 1e-4 {
                tick_effectors.insert((src_h, source_bone_id));
                emitted_corridor_effectors.insert((src_h, source_bone_id));

                let target_tip_pos = if out.kinematics_target.centerline_world.is_finite() {
                    out.kinematics_target.centerline_world
                } else {
                    probe_tip_pos
                };
                let target_rot_world = if out.kinematics_target.target_rot_world.is_finite()
                    && out.kinematics_target.target_rot_world.length_squared() > 1e-8
                {
                    out.kinematics_target.target_rot_world.normalize()
                } else {
                    probe_base_rot
                };
                let pos_w = if source_bone_id == SKEL_PELVIS && allow_pelvis_split {
                    0.0
                } else {
                    eff_w
                };

                out_cmds.push(SceneCommand::SetSixDofEffector {
                    actor: src_h,
                    source_bone_id,
                    source_offset_local,
                    source_rot_local,
                    target_world: target_tip_pos.to_array(),
                    target_rot: Some(target_rot_world.to_array()),
                    position_weight: pos_w,
                    orientation_weight: eff_w,
                    align_mode: align_mode.as_u8(),
                });

                // Where the commanded tip pose puts the holding hand relative to the opening.
                if let Some(plan) = probe_grip_plans.get_mut(&grip_key) {
                    if let Some(selection) = corridor_selected_targets.get_mut(&anchor_idx) {
                        selection.grip_command = Some((out_cmds.len() - 1, grip_key));
                    }
                    let src_rot = Quat::from_array(source_rot_local);
                    let src_rot = if src_rot.is_finite() && src_rot.length_squared() > 1e-6 {
                        src_rot.normalize()
                    } else {
                        Quat::IDENTITY
                    };
                    let hand_rot = (target_rot_world * src_rot.conjugate()).normalize();
                    let hand_pos =
                        target_tip_pos - hand_rot * Vec3::from_array(source_offset_local);
                    plan.record_clearance(
                        source_bone_id,
                        hand_pos,
                        hand_rot,
                        corridor_pos,
                        corridor_rot * Vec3::Y,
                    );
                }

                // Whole-body CoM pelvis balance bias when reaching hands approach extension
                // (`Spine2 -> Spine3` reach assist itself is solved coherently inside Stage-1
                // `PRE_EXPR_IK` in `island_solver.rs`).
                if source_bone_id == SKEL_L_HAND || source_bone_id == SKEL_R_HAND {
                    let is_left_arm = source_bone_id == SKEL_L_HAND;
                    let upper_arm_name = if is_left_arm {
                        "SKEL_L_UpperArm"
                    } else {
                        "SKEL_R_UpperArm"
                    };
                    let shoulder_pos = lookup_actor_pre_ik_bone_world_pos(
                        world,
                        src_actor,
                        upper_arm_name,
                    ) + src_pelvis_delta;
                    let arm_reach_m = ((src_actor
                        .skeleton
                        .arm_span_mm
                        .saturating_sub(src_actor.skeleton.shoulder_width_mm)
                        as f32)
                        * 0.5
                        / 1000.0)
                        .clamp(0.35, 1.0);
                    let dist_m = shoulder_pos.distance(target_tip_pos);
                    let overreach_blend = ((dist_m - arm_reach_m * 0.98) / 0.12).clamp(0.0, 1.0);
                    if overreach_blend > 1e-3 {
                        let reach_limb = if is_left_arm {
                            LimbSlot::LeftHand
                        } else {
                            LimbSlot::RightHand
                        };
                        let side_x = if is_left_arm { 0.25 } else { -0.25 };
                        let default_pole = shoulder_pos
                            + src_actor.root.rotation_quat() * Vec3::new(side_x, 0.15, -0.28);
                        let pole_world = if world.world_perception.obstacles.is_empty() {
                            default_pole
                        } else {
                            compute_obstacle_avoidance_pole_bias(
                                shoulder_pos,
                                target_tip_pos,
                                default_pole,
                                &world.world_perception.obstacles,
                            )
                        };
                        let posture = PostureKind::from(
                            node.posture_for_role(&anchor.source_role)
                                .unwrap_or_else(|| node.primary_posture()),
                        );
                        let ground_z = world
                            .world_perception
                            .terrain_for(src_h)
                            .filter(|t| t.pelvis.valid)
                            .map_or(src_actor.root.position[2], |t| t.pelvis.ground_z);
                        let mut partner_vols: Vec<ActorBodyVolume> = Vec::new();
                        for (other_role, &other_h) in roles {
                            if other_h != src_h {
                                if let Some(other_actor) =
                                    world.actors.iter().find(|a| a.handle == other_h)
                                {
                                    partner_vols.push(build_actor_body_volume(
                                        other_role,
                                        other_actor,
                                        node.posture_for_role(other_role)
                                            .unwrap_or_else(|| node.primary_posture()),
                                        actor_profiles.get(&other_h).map(Arc::as_ref),
                                        actor_garments,
                                        active_garment_refit,
                                        None,
                                        world,
                                    ));
                                }
                            }
                        }
                        let prev_bias = com_pelvis_bias_xy.get(&src_h).copied().unwrap_or([0.0; 2]);
                        let bal_ctx = BalanceCollisionContext {
                            prev_pelvis_bias_xy: prev_bias,
                            dt: if world.delta_sec.is_finite() && world.delta_sec > 1e-6 {
                                world.delta_sec
                            } else {
                                1.0 / 60.0
                            },
                            partner_volumes: &partner_vols,
                            ..BalanceCollisionContext::default()
                        };
                        let ik_res = solve_prioritized_whole_body_ik_with_balance(
                            src_actor.root,
                            src_actor.skeleton,
                            world.pre_ik_bones_for(src_actor),
                            target_tip_pos,
                            Some(target_rot_world),
                            &PrioritizedWholeBodyIkConfig {
                                posture,
                                reach_limb,
                                tip_offset_local: source_offset_local,
                                tip_rot_local: source_rot_local,
                                align_mode,
                                elbow_pole_world: Some(pole_world.to_array()),
                                cooperative_head_target_world: Some(corridor_pos.to_array()),
                                ground_z,
                                ..PrioritizedWholeBodyIkConfig::default()
                            },
                            Some(&bal_ctx),
                        );
                        com_pelvis_bias_xy.insert(src_h, ik_res.com_pelvis_bias_xy);
                        if ik_res.com_pelvis_bias_xy[0].hypot(ik_res.com_pelvis_bias_xy[1]) > 1e-3 {
                            *desired_pelvis_deltas.entry(src_h).or_insert(Vec3::ZERO) += Vec3::new(
                                ik_res.com_pelvis_bias_xy[0] * overreach_blend,
                                ik_res.com_pelvis_bias_xy[1] * overreach_blend,
                                0.0,
                            );
                        }
                    }
                }
            }

            if !out.chain_bone_overrides.is_empty() {
                let chain_clip_hash = hash_canonical_str("__backlot_corridor_chain:clip");
                let chain_mask = hash_canonical_str("__backlot_corridor_chain");
                let layer_key = (src_h, chain_clip_hash, chain_mask);
                if !active_bclips.contains(&layer_key) {
                    active_bclips.push(layer_key);
                }
                next_corridor_layers.insert(layer_key);
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor: src_h,
                    clip_hash: chain_clip_hash,
                    bone_mask: chain_mask,
                    additive: false,
                    weight: 1.0,
                    overrides: out.chain_bone_overrides,
                });
            }
        }

        for (actor_h, delta) in desired_pelvis_deltas {
            if delta.is_finite() && delta.length_squared() > 1e-8 {
                let clamped = delta.clamp_length_max(0.60);
                Self::merge_pelvis_offset_cmd(
                    out_cmds,
                    scene_cmds_start,
                    active_pelvis_offsets,
                    Some(last_emitted_pelvis_offsets),
                    actor_h,
                    clamped.to_array(),
                    1.0,
                    0.60,
                    (-0.60, 0.60),
                );
            }
        }

        // Zero any corridor-owned effectors that disengaged or switched off this tick (and are not
        // owned by another effector pass), preserving their authored socket offset.
        for ((actor_h, bone_id), rel) in corridor_candidate_effectors {
            if !emitted_corridor_effectors.contains(&(actor_h, bone_id))
                && !tick_effectors.contains(&(actor_h, bone_id))
                && active_effectors.remove(&(actor_h, bone_id))
            {
                out_cmds.push(SceneCommand::SetSixDofEffector {
                    actor: actor_h,
                    source_bone_id: bone_id,
                    source_offset_local: rel.offset_local,
                    source_rot_local: rel.rot_local,
                    target_world: rel.tip_world,
                    target_rot: None,
                    position_weight: 0.0,
                    orientation_weight: 0.0,
                    align_mode: EffectorAlignMode::Full6DoF.as_u8(),
                });
            }
        }

        // Cleanly zero any previously active corridor cooperative-aim or chain layers no longer emitted.
        for &stale_key @ (actor_h, clip_hash, bone_mask) in active_corridor_layers.iter() {
            if !next_corridor_layers.contains(&stale_key) {
                if let Some(pos) = active_bclips.iter().position(|&k| k == stale_key) {
                    active_bclips.remove(pos);
                }
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor: actor_h,
                    clip_hash,
                    bone_mask,
                    additive: bone_mask != 0,
                    weight: 0.0,
                    overrides: Vec::new(),
                });
            }
        }

        *active_corridor_layers = next_corridor_layers;
        *corridor_telemetry = next_telemetry;
        *corridor_pair_telemetry = next_pair_telemetry;
        *corridor_owners = next_owners;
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
        actor_profiles: &BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>>,
        actor_garments: &ActorGarmentMap,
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
                    let dst_profile = actor_profiles.get(&dst_actor.handle).map(Arc::as_ref);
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
                            let (pos, bone, proxy) = resolve_actor_bone_or_socket_for_actor(
                                dst_actor,
                                target_name,
                                pack_id,
                                snapshot,
                                dst_profile,
                                actor_garments.get(&dst_actor.handle),
                                world,
                            );
                            let has_socket_off = target_name.starts_with("garment:")
                                || snapshot
                                    .resolve_socket_for_actor(pack_id, target_name, dst_profile)
                                    .is_some_and(|s| {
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
            let mask_spec = resolve_bone_mask(&scene.snapshot, pack_id, &clip.bone_mask);
            let bone_mask = hash_canonical_str(&clip.bone_mask);
            let additive = bclip.header.flags.contains(BclipFlags::ADDITIVE)
                || mask_spec.is_some_and(|m| m.mode == BoneMaskMode::Additive);
            let layer_key = bclip_layer_key(bone_mask, additive);
            let prev_pose_opt = scene.prev_bclip_poses.get(&(actor, layer_key)).or_else(|| {
                (!additive).then(|| {
                    scene
                        .prev_bclip_poses
                        .iter()
                        .find_map(|(&(a, _), p)| (a == actor).then_some(p))
                })?
            });

            let query = if let Some(prev_pose) = prev_pose_opt {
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
        const VEL_SAMPLE_DT: f32 = 1.0 / 60.0;

        let pinned = scene.shared_pair.as_ref();
        let pair = shared_samples(next_node, pinned, &scene.role_bindings, world, None);
        if pinned.is_some() && pair.is_none() {
            return;
        }
        for clip in Self::resolve_effective_clips(next_node, next_ov) {
            let Some(bclip_path) = &clip.bclip_path else {
                continue;
            };
            let pair = pair.map(|[a, b]| if clip.role == next_node.clips[0].role { [a, b] } else { [b, a] });
            let bclip = if let Some([own, _]) = pair {
                own.clip
            } else if let Some(clip) = clip_lib.get_for_pack(pack_id, bclip_path) {
                clip.as_ref()
            } else {
                continue;
            };
            let Some(&actor) = scene.role_bindings.get(&clip.role) else {
                continue;
            };
            let clip_looping = next_node.looping && bclip.header.flags.contains(BclipFlags::LOOPING);
            let t0 = scene.node_elapsed_sec * clip.rate;
            let mut sampled = bclip.sample_with_looping(t0, clip_looping);
            let mut sampled_next =
                bclip.sample_with_looping(t0 + VEL_SAMPLE_DT * clip.rate, clip_looping);
            // Capture in exactly the same root-local space as ongoing playback.
            if clip.bone_mask == crate::manifest::SHARED_ORIGIN_MASK {
                let Some(reference) = PairReference::read(bclip) else { continue };
                if let Some([own, other]) = pair {
                    crate::shared_fit::fit(&mut sampled.bone_poses, own, other, t0, clip_looping);
                    crate::shared_fit::fit(&mut sampled_next.bone_poses, own, other,
                        t0 + VEL_SAMPLE_DT * clip.rate, clip_looping);
                }
                reference.localize(&mut sampled.bone_poses);
                reference.localize(&mut sampled_next.bone_poses);
            }
            let mask_spec = resolve_bone_mask(&scene.snapshot, pack_id, &clip.bone_mask);
            let new_pose = filter_pose_overrides_by_mask(sampled.bone_poses, mask_spec);
            let new_pose_next = filter_pose_overrides_by_mask(sampled_next.bone_poses, mask_spec);
            let bone_mask = hash_canonical_str(&clip.bone_mask);
            let additive = bclip.header.flags.contains(BclipFlags::ADDITIVE)
                || mask_spec.is_some_and(|m| m.mode == BoneMaskMode::Additive);
            let layer_key = bclip_layer_key(bone_mask, additive);

            let prev_pose_opt = scene
                .prev_bclip_poses
                .get(&(actor, layer_key))
                .cloned()
                .or_else(|| {
                    (!additive).then(|| {
                        scene
                            .prev_bclip_poses
                            .iter()
                            .find_map(|(&(a, _), p)| (a == actor).then(|| p.clone()))
                    })?
                });

            if let Some(prev_pose) = prev_pose_opt {
                scene
                    .inertializers
                    .entry((actor, layer_key))
                    .or_default()
                    .capture_transition_with_next_sample(
                        &prev_pose,
                        &new_pose,
                        &new_pose_next,
                        VEL_SAMPLE_DT,
                        half_life_sec,
                    );
            } else if !additive {
                if let Some(actor_snap) = world
                    .actors
                    .iter()
                    .find(|a| a.handle == actor && !world.bones_for(a).is_empty())
                {
                    let inertializer = scene.inertializers.entry((actor, layer_key)).or_default();
                    let bones = world.bones_for(actor_snap);
                    if pair.is_some() {
                        inertializer.capture_shared_entry(
                            bones,
                            actor_snap.root,
                            actor_snap.skeleton,
                            actor_snap.flags,
                            &new_pose,
                            half_life_sec,
                        );
                    } else {
                        inertializer.capture_from_world_bones(
                            bones,
                            actor_snap.root,
                            actor_snap.skeleton,
                            &new_pose,
                            half_life_sec,
                        );
                    }
                }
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
        let non_ground_anchors: Vec<String> = spec
            .allowed_anchors
            .iter()
            .filter(|a| !a.eq_ignore_ascii_case("open_ground"))
            .cloned()
            .collect();
        if scene.role_bindings.len() == 1
            && !non_ground_anchors.is_empty()
            && !world.world_perception.affordances.is_empty()
        {
            if let Some(&solo_h) = scene.role_bindings.values().next() {
                if let Some(actor_snap) = world.actors.iter().find(|a| a.handle == solo_h) {
                    let cur_pos = actor_snap.root.position;
                    let cur_fwd = actor_snap.root.rotation_quat() * Vec3::NEG_Y;
                    let cur_yaw = cur_fwd.x.atan2(-cur_fwd.y);
                    if let Some(aff_snap) = resolve_perceived_affordance_staging(
                        &non_ground_anchors,
                        cur_pos,
                        cur_yaw,
                        &world.world_perception,
                    ) {
                        scene.staged_surface_height_m = aff_snap.surface_height_m;
                        let delta = [
                            aff_snap.snapped_origin[0] - cur_pos[0],
                            aff_snap.snapped_origin[1] - cur_pos[1],
                            aff_snap.snapped_origin[2] - cur_pos[2],
                        ];
                        let yaw_delta = aff_snap.snapped_yaw_rad - cur_yaw;
                        if Vec3::from_array(delta).length_squared() > 1e-6 || yaw_delta.abs() > 0.02
                        {
                            scene.warp_initial_delta.insert(solo_h, (delta, 1.0));
                        }
                        return;
                    }
                }
            }
        }
        let pack_id = scene
            .snapshot
            .scene_packs
            .get(&scene.scene_hash)
            .map(String::as_str)
            .unwrap_or("");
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
            let desired_sep = resolve_desired_pair_separation_m(
                spec,
                &scene.snapshot,
                pack_id,
                pair.init_skel,
                pair.targ_skel,
                cap_r,
                stop_radius_m,
                true,
            );
            let dest_x = pair.targ_pos[0] - ux * desired_sep;
            let dest_y = pair.targ_pos[1] - uy * desired_sep;
            let delta = [dest_x - pair.init_pos[0], dest_y - pair.init_pos[1], dz];
            if Vec3::from_array(delta).length_squared() > 1e-8 {
                scene.warp_initial_delta.insert(pair.mover, (delta, 1.0));
            }
        }
    }

    /// Resolve where Stage 2 will place the approach pair, without touching the scene.
    ///
    /// On open ground (no matched furniture, no caller-bound anchor) the partner keeps its XY in
    /// every path (it only turns in place to face the mover) and the mover takes up whatever is
    /// left of the stage separation along the pair's own axis, so a locked actor is never slid
    /// toward a solver- or island-chosen spot. Matched furniture still places both actors
    /// relative to the affordance. `obstructed` reports an open-ground placement that overlaps a
    /// perceived non-ped obstacle; `try_enter_playing` decides whether to re-plan.
    fn plan_pair_align(
        scene: &ActiveScene,
        spec: &SceneSpec,
        world: &WorldSnapshot,
    ) -> Option<PairAlignPlan> {
        let shared = spec.shared_origin();
        if !shared && !spec.approach.pair_align_facing {
            return None;
        }
        let pair = Self::resolve_approach_pair(spec, &scene.role_bindings, world)?;
        let init_h = pair.mover;
        // The partner is the actor bound to `spec.roles[1]`: the same actor whose position and
        // skeleton `pair` carries, whatever the slot names sort to in `role_bindings`.
        let targ_h = pair.target;
        if targ_h == init_h {
            return None;
        }
        let init_snap = world.actors.iter().find(|a| a.handle == init_h)?;
        let targ_snap = world.actors.iter().find(|a| a.handle == targ_h)?;
        let init_start_pos = init_snap.root.position_vec3();
        let init_start_rot = init_snap.root.rotation_quat();
        let targ_start_pos = targ_snap.root.position_vec3();
        let targ_start_rot = targ_snap.root.rotation_quat();

        let dx = pair.targ_pos[0] - pair.init_pos[0];
        let dy = pair.targ_pos[1] - pair.init_pos[1];
        let dist = dx.hypot(dy);
        let (ux, uy) = if dist > 0.05 {
            (dx / dist, dy / dist)
        } else {
            let fwd = init_start_rot * Vec3::NEG_Y;
            let len = fwd.x.hypot(fwd.y);
            if len > 1e-4 {
                (fwd.x / len, fwd.y / len)
            } else {
                (0.0, -1.0)
            }
        };
        // Canonical `-Y` forward heading: `Quat::from_rotation_z(theta) * (0, -1, 0) = (sin(theta), -cos(theta), 0)`.
        let mut init_yaw = ux.atan2(-uy);
        let mut targ_yaw = (-ux).atan2(uy);
        let mut init_rot = Quat::from_rotation_z(init_yaw).normalize();
        let mut targ_rot = Quat::from_rotation_z(targ_yaw).normalize();

        if shared {
            let capture = Self::stage_capture_radius(scene, spec, &pair);
            if !spec.valid_shared_origin_pair()
                || scene.anchor_id.is_some()
                || scene.role_bindings.len() != 2
                || !init_h.is_valid()
                || !targ_h.is_valid()
                || !init_start_pos.is_finite()
                || !targ_start_pos.is_finite()
                || !Quat::from_array(init_snap.root.rotation).is_normalized()
                || !Quat::from_array(targ_snap.root.rotation).is_normalized()
                || !capture.is_finite()
                || dist > capture + 0.02
                // Target Z must keep the full blend within still_bound's
                // 20 cm segment tolerance, with room for root drift.
                || (init_start_pos.z - targ_start_pos.z).abs() > 0.15
            {
                return None;
            }
            // Keep both roots on the checked approach segment. Rotate the
            // authored pelvis baseline onto the approach, anchored at the target.
            let [a, b] = scene.shared_pair.as_ref()?.references;
            let baseline = b.xy - a.xy;
            let sep = baseline.length();
            if !sep.is_finite() || sep < 0.05 || sep > dist {
                return None;
            }
            let common = Quat::from_rotation_z(uy.atan2(ux) - baseline.y.atan2(baseline.x));
            let init_dest = targ_start_pos - common * baseline;
            init_rot = (common * a.heading).normalize();
            targ_rot = (common * b.heading).normalize();
            let exit = SharedOriginExit {
                poses: [(init_h, init_snap.root), (targ_h, targ_snap.root)],
            };
            return Some(PairAlignPlan {
                init_h,
                targ_h,
                init_start_pos,
                init_start_rot,
                targ_start_pos,
                targ_start_rot,
                init_dest,
                targ_dest: targ_start_pos,
                init_rot,
                targ_rot,
                init_needs: init_start_pos != init_dest
                    || init_start_rot.angle_between(init_rot) > 1e-4,
                targ_needs: targ_start_rot.angle_between(targ_rot) > 1e-4,
                axis: (ux, uy),
                desired_sep: sep,
                affordance: None,
                obstructed: !exit.clear(world, 0.10),
            });
        }

        let pack_id = scene
            .snapshot
            .scene_packs
            .get(&scene.scene_hash)
            .map(String::as_str)
            .unwrap_or("");
        let cap_r = compute_pair_capture_radius_m(spec, pair.init_skel, pair.targ_skel);
        let desired_sep = resolve_desired_pair_separation_m(
            spec,
            &scene.snapshot,
            pack_id,
            pair.init_skel,
            pair.targ_skel,
            cap_r,
            0.05,
            false,
        );

        let mut stage_origin_init = Vec3::from_array(pair.init_pos);
        let non_ground_anchors: Vec<String> = spec
            .allowed_anchors
            .iter()
            .filter(|a| !a.eq_ignore_ascii_case("open_ground"))
            .cloned()
            .collect();
        let mut affordance: Option<(Option<EntityHandle>, f32)> = None;
        if !non_ground_anchors.is_empty() && !world.world_perception.affordances.is_empty() {
            if let Some(aff_snap) = resolve_perceived_affordance_staging(
                &non_ground_anchors,
                pair.init_pos,
                init_yaw,
                &world.world_perception,
            ) {
                affordance = Some((aff_snap.parent_entity, aff_snap.surface_height_m));
                stage_origin_init = Vec3::from_array(aff_snap.snapped_origin);
                init_yaw = aff_snap.snapped_yaw_rad;
                targ_yaw = init_yaw + std::f32::consts::PI;
                init_rot = Quat::from_rotation_z(init_yaw).normalize();
                targ_rot = Quat::from_rotation_z(targ_yaw).normalize();
            }
        }
        let matched_affordance = affordance.is_some();
        let ignore_entity = match affordance {
            Some((parent_entity, _)) => parent_entity,
            None => scene.staged_ignore_entity,
        };
        let fwd_dir = init_rot * Vec3::NEG_Y;
        let (eff_ux, eff_uy) = {
            let l = fwd_dir.x.hypot(fwd_dir.y);
            if l > 1e-4 {
                (fwd_dir.x / l, fwd_dir.y / l)
            } else {
                (ux, uy)
            }
        };
        // Matched furniture places both actors relative to the affordance. On open ground the
        // partner stays exactly where it stands (position and height) and the mover, the actor
        // already in motion, closes whatever is left of the stage separation.
        let (mut init_dest, mut targ_dest) = if matched_affordance {
            (
                stage_origin_init,
                Vec3::new(
                    stage_origin_init.x + eff_ux * desired_sep,
                    stage_origin_init.y + eff_uy * desired_sep,
                    stage_origin_init.z,
                ),
            )
        } else {
            (
                Vec3::new(
                    targ_start_pos.x - eff_ux * desired_sep,
                    targ_start_pos.y - eff_uy * desired_sep,
                    init_start_pos.z,
                ),
                targ_start_pos,
            )
        };
        // Open ground: no matched furniture and no caller-bound anchor. The partner's XY never
        // changes here, whatever perception reports (it may only turn in place to face the
        // mover), and the mover stands the stage separation from it along the axis the pair
        // actually stands on. Perception only adjusts heights and judges whether THAT placement
        // is clear; it is never a source of positions.
        let open_ground = !matched_affordance && scene.anchor_id.is_none();
        let mut obstructed = false;
        if !world.world_perception.obstacles.is_empty()
            || !world.world_perception.actor_terrain.is_empty()
        {
            // Terrain under this scene's own actors only: `actor_terrain` also lists perceived
            // bystanders, whose ground must not tilt or re-orient the staged pair.
            let mut n_sum = Vec3::ZERO;
            let mut gz_a = init_start_pos.z;
            let mut gz_b = targ_start_pos.z;
            for t in &world.world_perception.actor_terrain {
                if !scene.role_bindings.values().any(|&h| h == t.actor) {
                    continue;
                }
                let n = Vec3::from_array(t.avg_normal);
                if n.is_finite() && n.length_squared() > 1e-6 {
                    n_sum += n.normalize();
                }
                let foot_z = [t.pelvis, t.left_foot, t.right_foot]
                    .into_iter()
                    .find(|s| s.valid && s.ground_z.is_finite())
                    .map(|s| s.ground_z);
                // A probe far off the actor's own root height hit something other than the
                // ground it stands on (furniture, a ledge): keep the root height instead.
                if t.actor == init_h {
                    if let Some(z) = foot_z.filter(|z| (z - init_start_pos.z).abs() <= 0.35) {
                        gz_a = z;
                    }
                } else if t.actor == targ_h {
                    if let Some(z) = foot_z.filter(|z| (z - targ_start_pos.z).abs() <= 0.35) {
                        gz_b = z;
                    }
                }
            }
            let avg_n = if n_sum.length_squared() > 1e-6 {
                n_sum.normalize()
            } else {
                Vec3::Z
            };
            let (pos_a, pos_b) = if open_ground {
                // Fixed placement: partner where it stands, mover on the pair axis. Slope contour
                // alignment happens in Stage 1 (the walk ends on the partner's contour line).
                (init_dest.to_array(), targ_dest.to_array())
            } else {
                let pair_midpoint = if matched_affordance {
                    Vec3::new(
                        stage_origin_init.x + eff_ux * (0.5 * desired_sep),
                        stage_origin_init.y + eff_uy * (0.5 * desired_sep),
                        targ_dest.z,
                    )
                } else {
                    Vec3::new(
                        targ_start_pos.x - eff_ux * (0.5 * desired_sep),
                        targ_start_pos.y - eff_uy * (0.5 * desired_sep),
                        0.5 * (gz_a + gz_b),
                    )
                };
                let slope_staged = solve_paired_slope_placement(
                    pair_midpoint,
                    avg_n,
                    gz_a,
                    gz_b,
                    desired_sep,
                    true,
                    init_yaw,
                );
                let staged = solve_obstacle_free_paired_staging_on_ground(
                    pair_midpoint,
                    slope_staged.resolved_yaw_rad,
                    desired_sep,
                    STAGED_PAIR_ACTOR_RADIUS_M,
                    &world.world_perception,
                    ignore_entity,
                    Some(avg_n),
                );
                // Furniture-anchored and caller-anchored scenes are placed by their anchor.
                init_rot = Quat::from_rotation_z(staged.resolved_yaw_rad).normalize();
                targ_rot = Quat::from_rotation_z(staged.resolved_yaw_rad + std::f32::consts::PI)
                    .normalize();
                (staged.pos_a, staged.pos_b)
            };
            let (mut adapted_init_z, mut adapted_targ_z) = if matched_affordance {
                (
                    if (pos_a[2] - init_start_pos.z).abs() <= 0.35 {
                        pos_a[2]
                    } else {
                        init_start_pos.z
                    },
                    if (pos_b[2] - targ_start_pos.z).abs() <= 0.35 {
                        pos_b[2]
                    } else {
                        targ_start_pos.z
                    },
                )
            } else {
                // Each actor lands on its own probed ground height, carried along the stage
                // plane for however far the placement moves it horizontally.
                let plane_dz = |from: Vec3, to: [f32; 3]| {
                    -(avg_n.x * (to[0] - from.x) + avg_n.y * (to[1] - from.y)) / avg_n.z.max(0.25)
                };
                let init_z = gz_a + plane_dz(init_start_pos, pos_a);
                let targ_z = gz_b + plane_dz(targ_start_pos, pos_b);
                (
                    if (init_z - init_start_pos.z).abs() <= 0.35 {
                        init_z
                    } else {
                        init_start_pos.z
                    },
                    if (targ_z - targ_start_pos.z).abs() <= 0.35 {
                        targ_z
                    } else {
                        targ_start_pos.z
                    },
                )
            };
            // When obstacles prevent pure contour-line placement on a slope, split the remaining
            // elevation delta across the shared scene contact plane (capped to ±0.10 m).
            if (adapted_init_z - adapted_targ_z).abs() > 0.05 {
                let shared_z = 0.5 * (adapted_init_z + adapted_targ_z);
                adapted_init_z += (shared_z - adapted_init_z).clamp(-0.10, 0.10);
                adapted_targ_z += (shared_z - adapted_targ_z).clamp(-0.10, 0.10);
            }
            init_dest = Vec3::new(pos_a[0], pos_a[1], adapted_init_z);
            targ_dest = Vec3::new(pos_b[0], pos_b[1], adapted_targ_z);
            if open_ground {
                // Verdict on the fixed placement: only non-ped obstacles count (a bystander
                // walking past never justifies moving the pair), and neither the scene's own
                // actors nor the furniture the scene was staged against do.
                let bound = &scene.role_bindings;
                let pen = paired_placement_max_penetration_m(
                    init_dest,
                    targ_dest,
                    STAGED_PAIR_ACTOR_RADIUS_M,
                    &world.world_perception.obstacles,
                    |o: &WorldObstacle| {
                        o.kind != ObstacleKind::Ped
                            && !o.entity.is_some_and(|e| {
                                Some(e) == ignore_entity || bound.values().any(|&h| h == e)
                            })
                    },
                );
                obstructed = pen > 1e-5;
            }
        }

        let init_needs = init_start_pos.distance(init_dest) > 0.015
            || init_start_rot.angle_between(init_rot).to_degrees() > 1.5
            || init_snap.velocity[0].hypot(init_snap.velocity[1]) > 0.02;
        let targ_needs = targ_start_pos.distance(targ_dest) > 0.015
            || targ_start_rot.angle_between(targ_rot).to_degrees() > 1.5
            || targ_snap.velocity[0].hypot(targ_snap.velocity[1]) > 0.02;

        Some(PairAlignPlan {
            init_h,
            targ_h,
            init_start_pos,
            init_start_rot,
            targ_start_pos,
            targ_start_rot,
            init_dest,
            targ_dest,
            init_rot,
            targ_rot,
            init_needs,
            targ_needs,
            axis: (eff_ux, eff_uy),
            desired_sep,
            affordance,
            obstructed,
        })
    }

    fn init_pair_align_blend(
        scene: &mut ActiveScene,
        spec: &SceneSpec,
        world: &WorldSnapshot,
    ) -> bool {
        scene.pair_align_blend = None;
        let Some(plan) = Self::plan_pair_align(scene, spec, world) else {
            return false;
        };
        let PairAlignPlan {
            init_h,
            targ_h,
            init_start_pos,
            init_start_rot,
            targ_start_pos,
            targ_start_rot,
            init_dest,
            targ_dest,
            init_rot,
            targ_rot,
            init_needs,
            targ_needs,
            axis: (eff_ux, eff_uy),
            desired_sep,
            affordance,
            obstructed: _,
        } = plan;
        if spec.shared_origin() {
            scene.shared_origin_exit = Some(SharedOriginExit {
                poses: [
                    (init_h, TransformPod::from_glam(init_start_pos, init_start_rot)),
                    (targ_h, TransformPod::from_glam(targ_start_pos, targ_start_rot)),
                ],
            });
        }
        if let Some((parent_entity, surface_height_m)) = affordance {
            scene.staged_ignore_entity = parent_entity;
            scene.staged_surface_height_m = surface_height_m;
        }

        let mut entries = Vec::with_capacity(scene.role_bindings.len().max(2));
        if spec.shared_origin() || init_needs || targ_needs {
            entries.push((init_h, init_start_pos, init_start_rot, init_dest, init_rot));
            entries.push((targ_h, targ_start_pos, targ_start_rot, targ_dest, targ_rot));
        }
        // Stage additional roles (`roles[2..]`) in N-actor scenes radially around the shared
        // midpoint facing inward so 3rd/4th+ actors never stay stranded outside the scene.
        let midpoint = 0.5 * (init_dest + targ_dest);
        let right_axis = Vec3::new(-eff_uy, eff_ux, 0.0).normalize_or(Vec3::X);
        let extra_radius = desired_sep.max(0.75);
        for (extra_idx, role_spec) in spec.roles.iter().skip(2).enumerate() {
            let Some(&extra_h) = scene.role_bindings.get(&role_spec.slot) else {
                continue;
            };
            if extra_h == init_h || extra_h == targ_h {
                continue;
            }
            let Some(extra_snap) = world.actors.iter().find(|a| a.handle == extra_h) else {
                continue;
            };
            let side_sign = if extra_idx % 2 == 0 { 1.0_f32 } else { -1.0_f32 };
            let ring_scale = 1.0 + ((extra_idx / 2) as f32) * 0.45;
            let dest_pos = Vec3::new(
                midpoint.x + right_axis.x * side_sign * extra_radius * ring_scale,
                midpoint.y + right_axis.y * side_sign * extra_radius * ring_scale,
                midpoint.z,
            );
            let to_mid = midpoint - dest_pos;
            let dest_yaw = to_mid.x.atan2(-to_mid.y);
            let dest_rot = Quat::from_rotation_z(dest_yaw).normalize();
            let start_pos = extra_snap.root.position_vec3();
            let start_rot = extra_snap.root.rotation_quat();
            if start_pos.distance(dest_pos) > 0.015
                || start_rot.angle_between(dest_rot).to_degrees() > 1.5
            {
                entries.push((extra_h, start_pos, start_rot, dest_pos, dest_rot));
            }
        }

        scene.pair_align_extended = None;
        if !entries.is_empty() {
            let configured = spec.approach.warp_duration_sec.unwrap_or(0.35).clamp(0.05, 1.0);
            // A hand-off (stall / no-start) can leave the mover well short of its slot: the
            // `smootherstep` blend peaks at 15/8 of its mean speed, so it lasts long enough that
            // the pair's glide never outpaces the approach walk. The configured duration stays
            // the minimum. Roles beyond the pair, and placements anchored on furniture or a
            // caller-bound anchor (which stage both actors themselves), keep the configured
            // timing.
            let walk_mps = spec.approach.move_speed.speed_mps().max(0.1);
            let open_ground = affordance.is_none() && scene.anchor_id.is_none();
            let pair_glide_m = [
                xy_distance_m(init_start_pos, init_dest),
                xy_distance_m(targ_start_pos, targ_dest),
            ]
            .into_iter()
            .filter(|_| open_ground && (init_needs || targ_needs))
            .fold(0.0f32, f32::max);
            let walk_paced = SMOOTHERSTEP_PEAK_SPEED_RATIO * pair_glide_m / walk_mps;
            let dur = if walk_paced.is_finite() && walk_paced > configured {
                if let Some(idx) = spec.nodes.iter().position(|n| n.id == scene.current_node_id)
                {
                    scene.pair_align_extended = Some((idx, walk_paced));
                }
                walk_paced
            } else {
                configured
            };
            scene.pair_align_blend = Some(PairAlignBlend {
                elapsed_sec: 0.0,
                duration_sec: dur,
                entries,
            });
        }
        true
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
        // Actors Stage 1 tasked to walk (the approach / relocate mover and a relocate partner).
        let (walk_mover, walk_partner) = match scene.phase {
            ScenePhase::Approaching {
                mover,
                tasked_partner,
                ..
            } => (mover, tasked_partner),
            _ => (EntityHandle::INVALID, EntityHandle::INVALID),
        };
        let start_elapsed = Self::resolve_entry_match_time(
            scene,
            entry_node,
            entry_ov,
            if spec.shared_origin() { EntryMatchMode::None } else { entry_node.entry_match },
            clips,
            world,
        );
        scene.phase = ScenePhase::Playing;
        scene.node_elapsed_sec = start_elapsed;
        scene.node_total_elapsed_sec = 0.0;
        scene.fired_keyframes.clear();
        scene.fired_override_keyframes.clear();
        scene.active_windows.clear();
        // For multi-actor scenes, clear any Stage-1 walking / `TASK_STAND_STILL` tasks on all
        // bound actors so native locomotion/idle heading never fights Stage-2 `PairAlignBlend`
        // or `.bclip` poses (solo scenes with no Stage-1 mover do not emit `CancelNavigation`).
        if scene.role_bindings.len() >= 2 {
            for &actor in scene.role_bindings.values() {
                if actor.is_valid() {
                    out_cmds.push(SceneCommand::CancelNavigation { actor });
                }
            }
        } else {
            // Whatever the role count, an actor Stage 1 tasked to walk may still be walking
            // (a solo relocate arrives inside 0.65 m of a 0.20 m-stop task): stop it.
            for actor in [walk_mover, walk_partner] {
                if actor.is_valid() {
                    out_cmds.push(SceneCommand::CancelNavigation { actor });
                }
            }
        }
        // Epic #34 Phase 1A (`Candidate B1`): engage kinematic scene shell (`FREEZE_ENTITY_POSITION(true)`
        // with collision ON + native IK disabled) BEFORE `PairAlignBlend` / `SetActorRootTransform`
        // so Havok never applies a 1-tick capsule push-out at close range (`<= 0.45 m`) while preserving
        // live combat/damage detection and zero floor-fall risk.
        {
            let pack_id = snapshot.scene_packs.get(&scene.scene_hash).map(String::as_str);
            let eff_clips = Self::resolve_effective_clips(entry_node, entry_ov);
            let is_multi_actor = scene.role_bindings.len() >= 2;
            for (role, &actor) in &scene.role_bindings {
                if !actor.is_valid() {
                    continue;
                }
                let role_masks: Vec<_> = eff_clips
                    .iter()
                    .filter(|c| c.role == *role)
                    .map(|c| resolve_bone_mask(&snapshot, pack_id, &c.bone_mask))
                    .collect();
                let actor_needs_shell =
                    is_multi_actor || should_disable_native_leg_ik(&role_masks, false);
                if actor_needs_shell {
                    scene.kinematic_shell_actors.insert(actor);
                    scene.ped_ik_control_actors.insert(actor);
                    out_cmds.push(SceneCommand::SetKinematicSceneShell {
                        actor,
                        enabled: true,
                        disable_native_ik: true,
                    });
                }
            }
        }
        // Full-body pair takes often start far from a standing rest posture.
        let default_half_life = if spec.shared_origin() { 0.19 } else { 0.15 };
        let half_life = entry_node.inertialize_half_life_sec.unwrap_or(default_half_life);
        Self::capture_node_transition_inertialization(
            scene, entry_node, entry_ov, half_life, clips, world,
        );
        let aligned = Self::init_pair_align_blend(scene, spec, world);
        // The open-island centre only steered Stage 1 and the align placement just resolved; it
        // must not outlive the approach it was planned for.
        scene.staged_open_island_center = None;
        scene.staged_open_island_relocate = false;
        if !aligned {
            Self::init_stage2_warp(scene, spec, world);
        } else {
            scene.warp_elapsed_sec = 0.0;
            scene.warp_duration_sec = 0.0;
            scene.warp_initial_delta.clear();
        }
        Self::emit_node_start(
            spec,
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

    #[allow(clippy::too_many_arguments)]
    fn collect_node_pin_endpoints(
        node: &NodeSpec,
        pack_id: &str,
        snapshot: &ManifestSnapshot,
        scene_hash: InternedId,
        anchor_id: Option<u64>,
        elapsed_sec: f32,
        roles: &BTreeMap<String, EntityHandle>,
        actor_garments: &ActorGarmentMap,
        world: &WorldSnapshot,
    ) -> Vec<TransitionPinEndpoint> {
        let empty_profiles: BTreeMap<EntityHandle, Arc<ResolvedBodyProfile>> = BTreeMap::new();
        let contact_rules =
            resolve_node_contact_rules(node, &snapshot.contact_profiles, Some(pack_id));
        let mut out = Vec::new();
        for pin in &node.ik_pins {
            if sample_weight_curve(&pin.weight_curve, elapsed_sec) <= 1e-4 {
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
                limb,
                pack_id,
                snapshot,
                &contact_rules,
                scene_hash,
                anchor_id,
                src_actor,
                roles,
                &empty_profiles,
                actor_garments,
                world,
                None,
            );
            let target_key = format!(
                "{:?}:{}:{}",
                pin.target_kind,
                pin.target_role.as_deref().unwrap_or(""),
                pin.target_bone.as_deref().unwrap_or(""),
            );
            out.push(TransitionPinEndpoint {
                actor: src_h,
                limb,
                target_key,
                target_world: Vec3::from_array(target_world),
                pole_world: Vec3::ZERO,
                target_vel: Vec3::ZERO,
            });
        }
        out
    }

    /// Drop per-corridor continuity state (hysteresis, previous depth) for corridors the incoming
    /// node does not author; corridors it keeps retain their state across the node change.
    fn retain_persisting_corridor_state(scene: &mut ActiveScene, next_node: &NodeSpec) {
        let mut persisting: BTreeSet<(EntityHandle, EntityHandle, String)> = BTreeSet::new();
        for anchor in next_node.all_contact_anchors() {
            if anchor.kind != ContactAnchorKind::CorridorAlign {
                continue;
            }
            let (Some(&src_h), Some(&dst_h)) = (
                scene.role_bindings.get(&anchor.source_role),
                scene.role_bindings.get(&anchor.target_role),
            ) else {
                continue;
            };
            for name in anchor.resolved_target_candidates() {
                persisting.insert((src_h, dst_h, name.to_string()));
            }
        }
        scene.corridor_hysteresis.retain(|k, _| persisting.contains(k));
        scene.prev_corridor_depths.retain(|k, _| persisting.contains(k));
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
        let pack_id = snapshot.scene_packs.get(&scene.scene_hash).map(String::as_str).unwrap_or("");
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

        let outgoing_endpoints = spec
            .nodes
            .iter()
            .find(|n| n.id == scene.current_node_id)
            .map(|out_node| {
                Self::collect_node_pin_endpoints(
                    out_node,
                    pack_id,
                    &snapshot,
                    scene.scene_hash,
                    scene.anchor_id,
                    scene.node_elapsed_sec,
                    &scene.role_bindings,
                    &scene.actor_garments,
                    world,
                )
            })
            .unwrap_or_default();
        let incoming_endpoints = Self::collect_node_pin_endpoints(
            next_node,
            pack_id,
            &snapshot,
            scene.scene_hash,
            scene.anchor_id,
            start_elapsed,
            &scene.role_bindings,
            &scene.actor_garments,
            world,
        );
        let partition = partition_transition_contacts(&outgoing_endpoints, &incoming_endpoints);

        let mut preserved_pins: BTreeSet<(EntityHandle, u32)> = BTreeSet::new();
        for ep in &partition.shared_locked {
            preserved_pins.insert((ep.actor, ep.limb as u32));
        }
        for (_, inc_ep) in &partition.relocating {
            preserved_pins.insert((inc_ep.actor, inc_ep.limb as u32));
        }

        let mut auto_obstacles = Vec::new();
        if !partition.relocating.is_empty() {
            let src_actors: BTreeSet<EntityHandle> =
                partition.relocating.iter().map(|(_, ep)| ep.actor).collect();
            for &h in scene.role_bindings.values() {
                if src_actors.len() == 1 && src_actors.contains(&h) {
                    continue;
                }
                if let Some(a) = world.actors.iter().find(|a| a.handle == h) {
                    auto_obstacles.extend_from_slice(&build_actor_torso_ellipsoids(
                        a.root,
                        a.skeleton,
                        world.bones_for(a),
                    ));
                }
            }
        }
        let ground_z = world
            .world_perception
            .actor_terrain
            .iter()
            .flat_map(|t| [t.left_foot.ground_z, t.right_foot.ground_z])
            .filter(|z| z.is_finite())
            .fold(None, |acc: Option<f32>, z| Some(acc.map_or(z, |a| a.min(z))));
        scene.active_auto_transition = ActiveAutoTransition::from_partition(
            &partition,
            half_life.max(0.20),
            &auto_obstacles,
            ground_z,
        );

        let to_release: Vec<(EntityHandle, u32, LimbSlot)> = scene
            .active_ik_pins
            .iter()
            .filter(|&(k, _)| !preserved_pins.contains(k))
            .map(|(&(a, l), &limb)| (a, l, limb))
            .collect();
        for (actor, l_key, limb) in to_release {
            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                actor,
                limb,
                target_world: [0.0, 0.0, 0.0],
                pole_world: [0.0, 0.0, 0.0],
                weight: 0.0,
            });
            scene.active_ik_pins.remove(&(actor, l_key));
        }
        for (&(actor, _), &limb) in &scene.grounding_foot_pins {
            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                actor,
                limb,
                target_world: [0.0, 0.0, 0.0],
                pole_world: [0.0, 0.0, 0.0],
                weight: 0.0,
            });
        }
        scene.grounding_foot_pins.clear();
        for (&(actor, _), &limb) in &scene.spatial_graph_hand_pins {
            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                actor,
                limb,
                target_world: [0.0, 0.0, 0.0],
                pole_world: [0.0, 0.0, 0.0],
                weight: 0.0,
            });
        }
        scene.spatial_graph_hand_pins.clear();
        // Pelvis offsets, effectors, the pre-expression IK layer and corridor layers stay live
        // across the node change: this tick's valid commands must stand, and the next tick's
        // emission (plus `reconcile_active_effectors`) clears only what the new node drops.
        let outgoing_layers = std::mem::take(&mut scene.last_emitted_bclips);
        let next_bclip_keys: BTreeSet<(EntityHandle, InternedId)> =
            Self::resolve_effective_clips(next_node, next_ov)
                .into_iter()
                .filter(|c| c.bclip_path.is_some())
                .filter_map(|c| {
                    scene
                        .role_bindings
                        .get(&c.role)
                        .map(|&actor| (actor, hash_canonical_str(&c.bone_mask)))
                })
                .collect();
        let edge_crossfade_sec = if edge.crossfade_sec.is_finite() {
            edge.crossfade_sec.max(0.0)
        } else {
            0.0
        };
        let active_bclips = std::mem::take(&mut scene.active_bclips);
        for (actor, clip_hash, bone_mask) in active_bclips {
            let persists = (clip_hash == PRE_EXPR_IK_CLIP_HASH && bone_mask == PRE_EXPR_IK_MASK_HASH)
                || scene
                    .active_corridor_layers
                    .contains(&(actor, clip_hash, bone_mask));
            if persists {
                scene.active_bclips.push((actor, clip_hash, bone_mask));
                continue;
            }
            let handed_off = outgoing_layers.contains_key(&(actor, bone_mask))
                && (next_bclip_keys.contains(&(actor, bone_mask)) || edge_crossfade_sec > 1e-4);
            if !handed_off {
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    bone_mask,
                    additive: false,
                    weight: 0.0,
                    overrides: Vec::new(),
                });
            }
        }
        scene.outgoing_bclip_crossfade = if outgoing_layers.is_empty() {
            None
        } else {
            Some(OutgoingBclipCrossfade {
                duration_sec: edge_crossfade_sec,
                elapsed_sec: 0.0,
                layers: outgoing_layers,
            })
        };
        scene.prev_bclip_times.clear();
        scene.last_emitted_foot_pins.clear();
        scene.corridor_telemetry.clear();
        scene.corridor_pair_telemetry.clear();
        scene.corridor_owners.clear();
        scene.corridor_selected_targets.clear();
        Self::retain_persisting_corridor_state(scene, next_node);
        scene.spatial_graph_state.reset();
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
            spec,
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

/// Retain measured motion and the exit state for observers, without
/// replaying the rejected contact's deformation, foley or impact wave.
fn veto_corridor_contact(
    telemetry: &mut CorridorContactTelemetry,
    state: crate::corridor::CorridorCaptureState,
) {
    telemetry.entry_contact = false;
    telemetry.capture_state = state;
    telemetry.radial_strain = 0.0;
    telemetry.anticipated_radial_strain = 0.0;
    telemetry.is_sliding = false;
    telemetry.stroke_drag_m = 0.0;
    telemetry.follow_through_m = 0.0;
    telemetry.rub_intensity = 0.0;
    telemetry.impact_impulse = 0.0;
    telemetry.deep_bulge_factor = 0.0;
}

/// The authored solve drives targets. Observations have separate continuity
/// so absent or delayed live samples cannot change the next target.
#[derive(Debug, Clone, Default)]
struct CorridorHistory {
    authored: CorridorHysteresisState,
    authored_depth_m: Option<f32>,
    observed: CorridorHysteresisState,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use backlot_bridge::bones::default_biped_bones;

    use super::*;
    use crate::{bclip::Bclip, manifest::parse_manifest_toml};

    #[test]
    fn preplant_damping_keeps_height_and_releases_before_latch() {
        let goal = [0.016, -0.012, 0.035];
        let previous = [0.0, 0.0, 0.0];
        for dt in [1.0 / 30.0, 1.0 / 60.0, 1.0 / 120.0] {
            let smooth = approach_plant(goal, previous, dt, 0.2);
            assert!(smooth[0] >= goal[0] * 0.5 && smooth[0] < goal[0]);
            assert!(smooth[1] <= goal[1] * 0.5 && smooth[1] > goal[1]);
            assert_eq!(smooth[2], goal[2]);
            assert_eq!(approach_plant(goal, previous, dt, 0.0), goal);
            assert_eq!(approach_plant(goal, [1.0; 3], dt, 0.2), goal);
            let slow = [0.001, 0.0, 0.0];
            assert_eq!(approach_plant(slow, previous, dt, 0.2), slow);
        }
        assert_eq!(approach_plant(goal, previous, f32::NAN, 0.2), goal);
    }

    fn make_world_with_foot_spread(
        actor_h: EntityHandle,
        skel: SkeletonMetrics,
        foot_half_spread_x: f32,
    ) -> WorldSnapshot {
        let mut bones = default_biped_bones(TransformPod::IDENTITY, skel);
        for (bid, tf) in &mut bones {
            if *bid == SKEL_L_FOOT {
                tf.position[0] = foot_half_spread_x;
            } else if *bid == SKEL_R_FOOT {
                tf.position[0] = -foot_half_spread_x;
            }
        }
        let bone_count = bones.len() as u16;
        WorldSnapshot {
            tick: 1,
            delta_sec: 1.0 / 60.0,
            actors: vec![ActorSnapshot {
                handle: actor_h,
                actor_seed: 1,
                archetype_hash: 0x1000,
                root: TransformPod::IDENTITY,
                velocity: [0.0; 3],
                ground_normal: [0.0, 0.0, 1.0],
                skeleton: skel,
                bone_slice: (0, bone_count),
                pre_ik_bone_slice: (0, 0),
                calibrated_hands: [None, None],
                flags: ActorStateFlags::empty(),
                wearables: WearableFlags::empty(),
                outfit_hash: 0,
                health_norm: 1.0,
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
                interior_id: 0,
                active_weapon_hash: 0,
                anatomy_key: AnatomyIdentityKey::default(),
            }],
            bones,
            ..Default::default()
        }
    }

    fn build_floss_test_fixture(
        blend_in_sec: f32,
    ) -> (Arc<ManifestSnapshot>, NodeSpec, BclipLibrary) {
        let pack_toml = format!(
            r#"
schema_version = 1

[pack]
id = "backlot.poc.floss"
name = "Floss Blend-In Latch Test"
version = "0.1.0"

[bone_masks.full_body_locomotion]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "floss_dance"
display_name = "Floss Emote"
entry_node = "floss_loop"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "floss_loop"
duration_sec = 1.600
looping = true
posture_in = "standing"
posture_out = "standing"

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "backlot@poc@floss"
  anim_clip = "backlot_floss_initiator"
  bclip_path = "clips/backlot_floss_initiator.bclip"
  bone_mask = "full_body_locomotion"
  blend_in_sec = {blend_in_sec}
  blend_out_sec = 0.15
  rate = 1.0
"#
        );
        let pack = parse_manifest_toml(&pack_toml).expect("parse test manifest");
        let node = pack.scenes[0].nodes[0].clone();
        let snapshot = ManifestSnapshot::compile(1, &[pack]);

        let clip_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../showcase/phase1-pocs/floss-emote/packs/backlot.poc.floss/clips/backlot_floss_initiator.bclip",
        );
        let bclip = Bclip::load_from_file(&clip_path).expect("load real floss bclip");
        let mut lib = BclipLibrary::default();
        lib.insert_for_pack(
            "backlot.poc.floss",
            "clips/backlot_floss_initiator.bclip",
            Arc::new(bclip),
        );
        (snapshot, node, lib)
    }

    #[test]
    fn level0_grounding_defers_foot_latch_until_blend_in_completes_and_holds_across_loop() {
        let (snapshot, node, lib) = build_floss_test_fixture(0.15);
        let actor_h = EntityHandle::new(42, 1);
        let skel = SkeletonMetrics::preset_average();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor_h);

        let mut foot_lock_cache = FootLockCache::default();
        let active_ik_pins = BTreeMap::new();
        let mut active_pelvis_offsets = BTreeSet::new();
        let mut grounding_states = BTreeMap::new();
        let mut grounding_foot_pins = BTreeMap::new();
        let mut ped_ik_control_actors = BTreeSet::new();
        let mut cmds = Vec::new();
        let dt = 1.0 / 60.0;

        // 1) During clip blend-in (elapsed < 0.15s) while Arthur is still in narrow standing idle
        //    stance (+/-0.095 m), FootPlantLatch MUST remain released so narrow stance is NEVER latched!
        let narrow_world = make_world_with_foot_spread(actor_h, skel, 0.095);
        for &elapsed in &[0.016f32, 0.050, 0.100, 0.140] {
            cmds.clear();
            SceneRunner::emit_level0_grounding_and_ik_control(
                None,
                &node,
                None,
                &snapshot,
                Some("backlot.poc.floss"),
                elapsed,
                dt,
                false,
                0.0,
                &roles,
                &narrow_world,
                Some(&lib),
                None,
                &mut foot_lock_cache,
                &active_ik_pins,
                0,
                &mut active_pelvis_offsets,
                &mut grounding_states,
                &mut grounding_foot_pins,
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
                &BTreeSet::new(),
                &mut ped_ik_control_actors,
                &mut cmds,
            );
            let st = grounding_states.get(&actor_h).expect("grounding state");
            assert!(
                !st.latch_l.latched && !st.latch_r.latched,
                "elapsed={elapsed:.3}s < blend_in_sec (0.15s): feet must NOT prematurely latch in narrow idle stance"
            );
            assert!(
                !cmds
                    .iter()
                    .any(|c| matches!(c, SceneCommand::SetTwoBoneIkPin { weight, .. } if *weight > 0.0)),
                "elapsed={elapsed:.3}s < blend_in_sec: must not emit active foot pin during blend-in"
            );
        }

        // 2) Once elapsed >= blend_in_sec (0.15s), Arthur has spread to wide shoulder-width stance (+/-0.24 m).
        //    Latches must engage at +/-0.24 m with initial ramp weight ~0.15, ramping cleanly to 1.0 over 50 ms!
        let wide_world = make_world_with_foot_spread(actor_h, skel, 0.24);
        let mut prev_w = 0.0f32;
        for &(elapsed, min_w, max_w) in &[
            (0.150f32, 0.14f32, 0.16f32),
            (0.175f32, 0.48f32, 0.52f32),
            (0.200f32, 0.99f32, 1.01f32),
        ] {
            cmds.clear();
            SceneRunner::emit_level0_grounding_and_ik_control(
                None,
                &node,
                None,
                &snapshot,
                Some("backlot.poc.floss"),
                elapsed,
                dt,
                false,
                0.0,
                &roles,
                &wide_world,
                Some(&lib),
                None,
                &mut foot_lock_cache,
                &active_ik_pins,
                0,
                &mut active_pelvis_offsets,
                &mut grounding_states,
                &mut grounding_foot_pins,
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
                &BTreeSet::new(),
                &mut ped_ik_control_actors,
                &mut cmds,
            );
            let st = grounding_states.get(&actor_h).expect("grounding state");
            assert!(
                st.latch_l.latched && st.latch_r.latched,
                "elapsed={elapsed:.3}s >= blend_in_sec: both feet must latch cleanly"
            );
            assert!(
                (st.latch_l.local_plant.x - 0.24).abs() < 1e-4
                    && (st.latch_r.local_plant.x + 0.24).abs() < 1e-4,
                "feet must latch at wide shoulder-width stance (+/-0.24 m), got L={:.4}, R={:.4}",
                st.latch_l.local_plant.x,
                st.latch_r.local_plant.x
            );
            let l_w = cmds
                .iter()
                .find_map(|c| match c {
                    SceneCommand::SetTwoBoneIkPin {
                        limb: LimbSlot::LeftFoot,
                        weight,
                        ..
                    } => Some(*weight),
                    _ => None,
                })
                .expect("expected LeftFoot IK pin");
            assert!(
                l_w >= min_w && l_w <= max_w && l_w >= prev_w,
                "elapsed={elapsed:.3}s: expected monotonic latch ramp weight in [{min_w}, {max_w}], got {l_w:.4}"
            );
            prev_w = l_w;
        }

        // 3) Loop wrap back to elapsed = 0.016s: feet are already pinned, so latches MUST stay
        //    locked at full 1.0 weight with zero loop-boundary release!
        cmds.clear();
        SceneRunner::emit_level0_grounding_and_ik_control(
            None,
            &node,
            None,
            &snapshot,
            Some("backlot.poc.floss"),
            0.016,
            dt,
            false,
            0.0,
            &roles,
            &wide_world,
            Some(&lib),
            None,
            &mut foot_lock_cache,
            &active_ik_pins,
            0,
            &mut active_pelvis_offsets,
            &mut grounding_states,
            &mut grounding_foot_pins,
            &mut BTreeMap::new(),
            &mut BTreeMap::new(),
            &BTreeSet::new(),
            &mut ped_ik_control_actors,
            &mut cmds,
        );
        let st = grounding_states.get(&actor_h).expect("grounding state");
        assert!(st.latch_l.latched && st.latch_r.latched);
        let wrap_w = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetTwoBoneIkPin {
                    limb: LimbSlot::LeftFoot,
                    weight,
                    ..
                } => Some(*weight),
                _ => None,
            })
            .expect("expected LeftFoot IK pin across loop wrap");
        assert!(
            wrap_w >= 0.90,
            "loop wrap must preserve full foot-lock weight, got {wrap_w:.4}"
        );

        // 4) Node transition clears `grounding_foot_pins` (as `transition_to_edge` does):
        //    next node's blend-in window (`elapsed < 0.15`) must reset `blend_in_completed` and release latches!
        grounding_foot_pins.clear();
        cmds.clear();
        SceneRunner::emit_level0_grounding_and_ik_control(
            None,
            &node,
            None,
            &snapshot,
            Some("backlot.poc.floss"),
            0.016,
            dt,
            false,
            0.0,
            &roles,
            &narrow_world,
            Some(&lib),
            None,
            &mut foot_lock_cache,
            &active_ik_pins,
            0,
            &mut active_pelvis_offsets,
            &mut grounding_states,
            &mut grounding_foot_pins,
            &mut BTreeMap::new(),
            &mut BTreeMap::new(),
            &BTreeSet::new(),
            &mut ped_ik_control_actors,
            &mut cmds,
        );
        let st_after_node_switch = grounding_states.get(&actor_h).expect("grounding state");
        assert!(
            !st_after_node_switch.blend_in_completed
                && !st_after_node_switch.latch_l.latched
                && !st_after_node_switch.latch_r.latched,
            "clearing grounding_foot_pins on node transition must re-arm blend-in latch deferral"
        );
    }

    #[test]
    fn level0_grounding_zero_blend_in_latches_immediately_on_frame_one() {
        let (snapshot, node, lib) = build_floss_test_fixture(0.0);
        let actor_h = EntityHandle::new(43, 1);
        let skel = SkeletonMetrics::preset_average();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor_h);

        let mut foot_lock_cache = FootLockCache::default();
        let active_ik_pins = BTreeMap::new();
        let mut active_pelvis_offsets = BTreeSet::new();
        let mut grounding_states = BTreeMap::new();
        let mut grounding_foot_pins = BTreeMap::new();
        let mut ped_ik_control_actors = BTreeSet::new();
        let mut cmds = Vec::new();

        let world = make_world_with_foot_spread(actor_h, skel, 0.24);
        SceneRunner::emit_level0_grounding_and_ik_control(
            None,
            &node,
            None,
            &snapshot,
            Some("backlot.poc.floss"),
            0.016,
            1.0 / 60.0,
            false,
            0.0,
            &roles,
            &world,
            Some(&lib),
            None,
            &mut foot_lock_cache,
            &active_ik_pins,
            0,
            &mut active_pelvis_offsets,
            &mut grounding_states,
            &mut grounding_foot_pins,
            &mut BTreeMap::new(),
            &mut BTreeMap::new(),
            &BTreeSet::new(),
            &mut ped_ik_control_actors,
            &mut cmds,
        );

        let st = grounding_states.get(&actor_h).expect("grounding state");
        assert!(
            st.latch_l.latched && st.latch_r.latched,
            "blend_in_sec = 0.0 must preserve immediate Frame 1 foot latching"
        );
        let l_w = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetTwoBoneIkPin {
                    limb: LimbSlot::LeftFoot,
                    weight,
                    ..
                } => Some(*weight),
                _ => None,
            })
            .expect("expected immediate LeftFoot IK pin");
        assert!(
            l_w >= 0.90,
            "blend_in_sec = 0.0 must emit full curve alpha on Frame 1, got {l_w:.4}"
        );
    }

    type TestFootPin = (LimbSlot, [f32; 3], [f32; 3], f32);

    /// Runs one Level 0 grounding tick after `pre_cmds` (the hip-moving commands emitted earlier in
    /// the same tick) and folds the resulting foot pins into `active_pins` the way consumers do.
    #[allow(clippy::too_many_arguments)]
    fn grounding_tick_with_pre_cmds(
        node: &NodeSpec,
        snapshot: &ManifestSnapshot,
        lib: &BclipLibrary,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        elapsed: f32,
        pre_cmds: &[SceneCommand],
        grounding_states: &mut BTreeMap<EntityHandle, ActorGroundingState>,
        grounding_foot_pins: &mut BTreeMap<(EntityHandle, u32), LimbSlot>,
        active_pins: &mut BTreeMap<u32, TestFootPin>,
    ) {
        let mut cmds = pre_cmds.to_vec();
        SceneRunner::emit_level0_grounding_and_ik_control(
            None,
            node,
            None,
            snapshot,
            Some("backlot.poc.floss"),
            elapsed,
            1.0 / 60.0,
            false,
            0.0,
            roles,
            world,
            Some(lib),
            None,
            &mut FootLockCache::default(),
            &BTreeMap::new(),
            0,
            &mut BTreeSet::new(),
            grounding_states,
            grounding_foot_pins,
            &mut BTreeMap::new(),
            &mut BTreeMap::new(),
            &BTreeSet::new(),
            &mut BTreeSet::new(),
            &mut cmds,
        );
        for cmd in &cmds {
            if let SceneCommand::SetTwoBoneIkPin {
                limb,
                target_world,
                pole_world,
                weight,
                ..
            } = cmd
            {
                if *weight > 1e-4 {
                    active_pins.insert(*limb as u32, (*limb, *target_world, *pole_world, *weight));
                } else {
                    active_pins.remove(&(*limb as u32));
                }
            }
        }
    }

    /// Whenever the engine moves a standing actor's hips (a pelvis-sourced orientation effector or
    /// a pelvis offset) while the feet are planted, the feet must be held from the very first tick
    /// the hips move -- including while the clip's blend-in still defers the foot-lock latch.
    #[test]
    fn hip_moving_effector_or_pelvis_offset_holds_planted_feet_from_first_tick() {
        let (snapshot, node, lib) = build_floss_test_fixture(1.0);
        let actor_h = EntityHandle::new(44, 1);
        let skel = SkeletonMetrics::preset_average();
        let mut roles = BTreeMap::new();
        roles.insert("target".to_string(), actor_h);
        let mut node = node;
        for clip in &mut node.clips {
            clip.role = "target".to_string();
        }
        let rest = default_biped_bones(TransformPod::IDENTITY, skel);
        let rest_tf = |id: u16| rest.iter().find(|(b, _)| *b == id).map(|(_, tf)| *tf).unwrap();
        let world = make_world_with_foot_spread(actor_h, skel, rest_tf(SKEL_L_FOOT).position[0]);
        let pelvis = rest_tf(SKEL_PELVIS);
        // A 35 degree hip re-aim, ramped in over the ticks below.
        let target_rot = (Quat::from_rotation_x(35f32.to_radians()) * pelvis.rotation_quat())
            .normalize();
        let dt = 1.0 / 60.0;

        // (a) Pelvis orientation effector: every planted foot's per-tick world displacement must
        //     stay far below the audit's 85 mm/s skate budget (1.4 mm per 60 Hz tick).
        let mut grounding_states = BTreeMap::new();
        let mut grounding_foot_pins = BTreeMap::new();
        let mut active_pins = BTreeMap::new();
        let mut prev_feet: Option<(Vec3, Vec3)> = None;
        let mut worst_step_mm = 0.0f32;
        for i in 0..40 {
            let ow = 0.8 * (i + 1) as f32 / 40.0;
            let eff_cmd = SceneCommand::SetSixDofEffector {
                actor: actor_h,
                source_bone_id: SKEL_PELVIS,
                source_offset_local: [0.0; 3],
                source_rot_local: [0.0, 0.0, 0.0, 1.0],
                target_world: pelvis.position,
                target_rot: Some(target_rot.to_array()),
                position_weight: 0.0,
                orientation_weight: ow,
                align_mode: EffectorAlignMode::Full6DoF.as_u8(),
            };
            grounding_tick_with_pre_cmds(
                &node,
                &snapshot,
                &lib,
                &roles,
                &world,
                (i + 1) as f32 * dt,
                std::slice::from_ref(&eff_cmd),
                &mut grounding_states,
                &mut grounding_foot_pins,
                &mut active_pins,
            );
            let pins: Vec<_> = active_pins.values().copied().collect();
            let eff = crate::ik::EffectorTarget {
                source_bone_id: SKEL_PELVIS,
                source_offset_local: Vec3::ZERO,
                source_rot_local: Quat::IDENTITY,
                target_world: Vec3::from_array(pelvis.position),
                target_rot: Some(target_rot),
                position_weight: 0.0,
                orientation_weight: ow,
                align_mode: EffectorAlignMode::Full6DoF,
            };
            let pose = crate::pose_eval::evaluate_actor_rig_pose_with_effectors(
                "target",
                actor_h,
                TransformPod::IDENTITY,
                skel,
                PostureState::Standing,
                &[],
                [0.0; 3],
                &pins,
                &[eff],
            );
            let foot = |id: u16| {
                pose.bones
                    .iter()
                    .find(|(b, _)| *b == id)
                    .map(|(_, tf)| tf.position_vec3())
                    .unwrap()
            };
            let feet = (foot(SKEL_L_FOOT), foot(SKEL_R_FOOT));
            if let Some((pl, pr)) = prev_feet {
                for (now, prev) in [(feet.0, pl), (feet.1, pr)] {
                    worst_step_mm = worst_step_mm.max((now - prev).length() * 1000.0);
                }
            }
            prev_feet = Some(feet);
        }
        assert!(
            worst_step_mm < 0.5,
            "planted feet moved {worst_step_mm:.2} mm in one tick while a pelvis orientation \
             effector re-aimed the hips (feet must be held from the first hip-moving tick)"
        );

        // (b) Pelvis offset: both feet must be pinned at their animated plant on the first tick.
        let mut grounding_states = BTreeMap::new();
        let mut grounding_foot_pins = BTreeMap::new();
        let mut active_pins = BTreeMap::new();
        let offset_cmd = SceneCommand::SetPelvisOffset {
            actor: actor_h,
            delta_world: [0.0, 0.03, -0.04],
            weight: 1.0,
        };
        grounding_tick_with_pre_cmds(
            &node,
            &snapshot,
            &lib,
            &roles,
            &world,
            dt,
            std::slice::from_ref(&offset_cmd),
            &mut grounding_states,
            &mut grounding_foot_pins,
            &mut active_pins,
        );
        for (limb, foot_id) in [(LimbSlot::LeftFoot, SKEL_L_FOOT), (LimbSlot::RightFoot, SKEL_R_FOOT)] {
            let (_, target, _, w) = active_pins
                .get(&(limb as u32))
                .copied()
                .unwrap_or_else(|| panic!("{limb:?} not pinned on the first pelvis-offset tick"));
            let anim = world
                .bones
                .iter()
                .find(|(b, _)| *b == foot_id)
                .map(|(_, tf)| tf.position_vec3())
                .unwrap();
            let horiz_mm = Vec2::new(target[0] - anim.x, target[1] - anim.y).length() * 1000.0;
            assert!(w >= 0.9, "{limb:?} hold weight {w:.3} too low on first offset tick");
            assert!(horiz_mm < 1.0, "{limb:?} hold target {horiz_mm:.2} mm off the animated plant");
        }

        // (c) Without any hip-moving command the blend-in deferral is unchanged: no foot pins.
        let mut grounding_states = BTreeMap::new();
        let mut grounding_foot_pins = BTreeMap::new();
        let mut active_pins = BTreeMap::new();
        grounding_tick_with_pre_cmds(
            &node,
            &snapshot,
            &lib,
            &roles,
            &world,
            dt,
            &[],
            &mut grounding_states,
            &mut grounding_foot_pins,
            &mut active_pins,
        );
        assert!(active_pins.is_empty(), "no hip motion: blend-in must still defer foot pins");
    }

    #[test]
    fn intensity_rate_scale_maps_anchor_points_monotonically() {
        assert!((intensity_rate_scale(0.0) - 0.70).abs() < 1e-6);
        assert!((intensity_rate_scale(0.5) - 1.00).abs() < 1e-6);
        assert!((intensity_rate_scale(1.0) - 1.50).abs() < 1e-6);

        // Clamping & non-finite fallback to default 0.5 -> 1.00x.
        assert!((intensity_rate_scale(-0.5) - 0.70).abs() < 1e-6);
        assert!((intensity_rate_scale(1.5) - 1.50).abs() < 1e-6);
        assert!((intensity_rate_scale(f32::NAN) - 1.00).abs() < 1e-6);
        assert!((intensity_rate_scale(f32::INFINITY) - 1.00).abs() < 1e-6);

        // Strictly monotonic across [0.0, 1.0].
        let mut prev = intensity_rate_scale(0.0);
        for i in 1..=100 {
            let x = i as f32 / 100.0;
            let curr = intensity_rate_scale(x);
            assert!(
                curr > prev,
                "intensity_rate_scale must be strictly increasing at x={x:.2}: prev={prev}, curr={curr}"
            );
            prev = curr;
        }

        // BPM-locked [1.0, 1.0] locks rate strictly at 1.0 across all intensities.
        for x in [-1.0, 0.0, 0.25, 0.5, 0.75, 1.0, 2.0, f32::NAN] {
            assert!(
                (intensity_rate_scale_for_range(x, [1.0, 1.0]) - 1.0).abs() < 1e-6,
                "BPM-locked range [1.0, 1.0] must return 1.0 at intensity={x}"
            );
        }

        // Range spanning 1.0 anchors neutral intensity=0.5 at exact 1.00x.
        assert!((intensity_rate_scale_for_range(0.0, [0.5, 2.0]) - 0.5).abs() < 1e-6);
        assert!((intensity_rate_scale_for_range(0.5, [0.5, 2.0]) - 1.0).abs() < 1e-6);
        assert!((intensity_rate_scale_for_range(1.0, [0.5, 2.0]) - 2.0).abs() < 1e-6);

        // Range not spanning 1.0 interpolates linearly.
        assert!((intensity_rate_scale_for_range(0.0, [1.2, 2.0]) - 1.2).abs() < 1e-6);
        assert!((intensity_rate_scale_for_range(0.5, [1.2, 2.0]) - 1.6).abs() < 1e-6);
        assert!((intensity_rate_scale_for_range(1.0, [1.2, 2.0]) - 2.0).abs() < 1e-6);
        assert!((intensity_rate_scale_for_range(0.5, [0.4, 0.8]) - 0.6).abs() < 1e-6);

        // Non-finite range falls back cleanly to 1.0.
        assert!((intensity_rate_scale_for_range(1.0, [f32::NAN, 1.5]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn scene_and_node_intensity_rate_range_lock_and_override_playback_rate() {
        use crate::{ActorContextView, CoreMeter, RelMetric, WillingnessResult};
        use backlot_bridge::{GameBridge, MockBridge, TickId};

        struct DummyCtx;
        impl ActorContextView for DummyCtx {
            fn tick(&self) -> TickId {
                1
            }
            fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
                Some(0.5)
            }
            fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> {
                None
            }
            fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool {
                false
            }
            fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
                0.5
            }
            fn evaluate_willingness(
                &self,
                _: EntityHandle,
                _: &[EntityHandle],
                _: &[InternedId],
            ) -> WillingnessResult {
                WillingnessResult {
                    accepted: true,
                    score: 1.0,
                    reason_tag: 0,
                }
            }
        }

        let pack = parse_manifest_toml(
            r#"
schema_version = 1

[pack]
id = "test.bpm-lock"
name = "BPM Lock Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "dance"
display_name = "Dance"
entry_node = "locked_node"
intensity_rate_range = [1.0, 1.0]

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "locked_node"
duration_sec = 4.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@dance"
  anim_clip = "locked"
  bone_mask = "full"
  rate = 0.60

[[scenes.nodes]]
id = "override_node"
duration_sec = 4.0
looping = true
intensity_rate_range = [0.5, 2.0]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@dance"
  anim_clip = "fast"
  bone_mask = "full"
  rate = 0.60
"#,
        )
        .expect("parse bpm-lock manifest");

        let mut bridge = MockBridge::new(0.1);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        let scene_hash = hash_canonical_str("test.bpm-lock:dance");
        let sid = runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut cmds)
            .expect("start dance scene");
        let init_stamped: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_stamped);

        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
        bridge.capture_snapshot(1, &mut snap);
        cmds.clear();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);

        // On `locked_node` (inherits scene `intensity_rate_range = [1.0, 1.0]`):
        // PlayLayeredClip emits exact base rate `0.60 * 1.0 = 0.60`.
        let initial_rate = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::PlayLayeredClip { rate, .. } => Some(*rate),
                _ => None,
            })
            .expect("expected PlayLayeredClip on enter playing");
        assert!((initial_rate - 0.60).abs() < 1e-6);

        // Setting intensity to 0.0, 0.5, and 1.0 keeps SetPlaybackRate and tick dt strictly at 1.0x!
        for intensity in [0.0f32, 0.5, 1.0] {
            let mut icmds = Vec::new();
            assert!(runner.set_scene_intensity(sid, intensity, &mut icmds));
            let set_rate = icmds
                .iter()
                .find_map(|c| match c {
                    SceneCommand::SetPlaybackRate { rate, .. } => Some(*rate),
                    _ => None,
                })
                .expect("expected SetPlaybackRate");
            assert!(
                (set_rate - 0.60).abs() < 1e-6,
                "scene intensity_rate_range = [1.0, 1.0] must keep rate at 0.60 for intensity={intensity}, got {set_rate}"
            );

            let before = runner.active.get(&sid).unwrap().node_elapsed_sec;
            bridge.capture_snapshot(2, &mut snap);
            cmds.clear();
            runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
            let after = runner.active.get(&sid).unwrap().node_elapsed_sec;
            assert!(
                ((after - before) - 0.1).abs() < 1e-5,
                "tick dt must remain unscaled (0.10 s) at intensity={intensity}, got {}",
                after - before
            );
        }

        // Jump to `override_node` (`intensity_rate_range = [0.5, 2.0]` overrides scene `[1.0, 1.0]`):
        // Scene intensity is currently 1.0 -> `emit_node_start` must emit `0.60 * 2.0 = 1.20`!
        let mut jcmds = Vec::new();
        assert!(runner.jump_to_node(sid, "override_node", &snap, &DummyCtx, None, None, &mut jcmds));
        let jump_rate = jcmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::PlayLayeredClip { rate, .. } => Some(*rate),
                _ => None,
            })
            .expect("expected PlayLayeredClip on jump to override_node");
        assert!(
            (jump_rate - 1.20).abs() < 1e-6,
            "node-level [0.5, 2.0] at intensity=1.0 must override scene [1.0, 1.0] -> 1.20, got {jump_rate}"
        );

        // `tick` on `override_node` at intensity=1.0 advances elapsed time by 2.0x (`0.20 s`)!
        let before = runner.active.get(&sid).unwrap().node_elapsed_sec;
        cmds.clear();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
        let after = runner.active.get(&sid).unwrap().node_elapsed_sec;
        assert!(
            ((after - before) - 0.20).abs() < 1e-5,
            "override_node tick at intensity=1.0 must advance 0.20 s, got {}",
            after - before
        );

        // `set_scene_intensity(0.0)` on `override_node` scales rate to `0.60 * 0.5 = 0.30`!
        let mut icmds = Vec::new();
        assert!(runner.set_scene_intensity(sid, 0.0, &mut icmds));
        let low_rate = icmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetPlaybackRate { rate, .. } => Some(*rate),
                _ => None,
            })
            .expect("expected SetPlaybackRate on override_node");
        assert!(
            (low_rate - 0.30).abs() < 1e-6,
            "override_node at intensity=0.0 must scale rate to 0.30, got {low_rate}"
        );
    }

    #[test]
    fn graceful_stop_hands_control_to_engine_immediately_and_fades_pose_and_ik_smoothly() {
        use std::path::Path;

        use backlot_bridge::{GameBridge, MockBridge, TickId};

        use crate::{
            bclip::Bclip, manifest::parse_manifest_toml, ActorContextView, CoreMeter, RelMetric,
            WillingnessResult,
        };

        struct DummyCtx;
        impl ActorContextView for DummyCtx {
            fn tick(&self) -> TickId {
                1
            }
            fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
                Some(0.5)
            }
            fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> {
                None
            }
            fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool {
                false
            }
            fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
                0.5
            }
            fn evaluate_willingness(
                &self,
                _: EntityHandle,
                _: &[EntityHandle],
                _: &[InternedId],
            ) -> WillingnessResult {
                WillingnessResult {
                    accepted: true,
                    score: 1.0,
                    reason_tag: 0,
                }
            }
        }

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.graceful_stop"
name = "Graceful Stop Test"
version = "0.1.0"
min_framework_version = "0.1.0"

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "graceful_floss"
display_name = "Graceful Floss"
entry_node = "loop_node"
priority = 65
intensity_rate_range = [1.0, 1.0]

[scenes.trigger]
mode = "radial"
radial_category = "emote"
max_distance_m = 4.0

[[scenes.roles]]
slot = "initiator"
required = true
skeleton_tags = ["humanoid_biped"]

[[scenes.nodes]]
id = "loop_node"
duration_sec = 2.667
looping = true
posture_in = "standing"
posture_out = "standing"

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "backlot@poc@floss"
  anim_clip = "backlot_floss_initiator"
  bclip_path = "clips/backlot_floss_initiator.bclip"
  bone_mask = "full_body"
  blend_in_sec = 0.30
  blend_out_sec = 0.30
  rate = 0.60
"#,
        )
        .expect("parse graceful_stop manifest");

        let clip_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../showcase/phase1-pocs/floss-emote/packs/backlot.poc.floss/clips/backlot_floss_initiator.bclip",
        );
        let bclip = Bclip::load_from_file(&clip_path).expect("load real floss bclip");
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert("clips/backlot_floss_initiator.bclip", Arc::new(bclip));

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(0.05);
        let actor = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        let scene_hash = hash_canonical_str("acme.graceful_stop:graceful_floss");
        cmds.clear();
        let sid = runner
            .start_scene(&mut manager, scene_hash, roles.clone(), None, &mut cmds)
            .expect("scene starts");

        // Tick through blend-in + foot-lock engagement (12 ticks @ 50 ms = 0.60 s -> weight = 1.0, foot IK active).
        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
        let mut blend_in_weights = Vec::new();
        for t in 1..=12u64 {
            bridge.capture_snapshot(t, &mut snap);
            cmds.clear();
            runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
            if let Some(w) = cmds.iter().find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides { weight, .. } => Some(*weight),
                _ => None,
            }) {
                blend_in_weights.push(w);
            }
        }
        assert!(
            blend_in_weights[0] > 0.0 && blend_in_weights[0] < 0.10,
            "C^2 smootherstep blend-in at t=0.05/0.30 must start gently (< 0.10), got {:?}",
            blend_in_weights
        );
        assert!(
            (*blend_in_weights.last().unwrap() - 1.0).abs() < 1e-5,
            "blend-in must reach full 1.0 weight after 0.30 s"
        );

        // Graceful stop: scene ends IMMEDIATELY (`active_count == 0`), AI/IK locks release
        // IMMEDIATELY so the game engine decides the next animation, while residual pose + foot IK
        // enter `fading_releases` instead of snapping to `weight: 0.0` on frame 0!
        cmds.clear();
        assert!(runner.stop_scene_graceful(&mut manager, sid, Some(&snap), &mut cmds));
        assert_eq!(runner.active_count(), 0);
        // Base pose + the pre-expression IK layer riding on it (previously the IK layer was
        // hard-zeroed here, so only one release was detached).
        assert_eq!(runner.active_fading_release_count(), 2);
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetAmbientAiLock { actor: a, locked: false } if *a == actor
        )));
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetPedIkControl {
                actor: a,
                disable_leg_ik: false,
                disable_torso_ik: false,
                disable_head_ik: false,
            } if *a == actor
        )));
        let main_clip_hash = joaat("backlot_floss_initiator") as u64;
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                SceneCommand::ApplyBonePoseOverrides { clip_hash, weight, .. }
                    if *clip_hash == main_clip_hash && *weight <= 1e-4
            )),
            "graceful stop must NOT hard-zero the main clip pose overrides on frame 0"
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, SceneCommand::StopLayeredClip { .. })),
            "graceful stop must defer StopLayeredClip until pose fade finishes so live layers stay active"
        );

        // Advance ticks (even with `active_count == 0`): pose & foot IK weights decay strictly
        // monotonically via C^2 smootherstep over 0.30 s, then emit final 0.0 + StopLayeredClip cleanup!
        let mut fade_pose_weights = Vec::new();
        let mut fade_ik_weights = Vec::new();
        let mut saw_final_stop_clip = false;
        for t in 13..=20u64 {
            bridge.capture_snapshot(t, &mut snap);
            cmds.clear();
            runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
            if let Some(w) = cmds.iter().find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides { weight, .. } => Some(*weight),
                _ => None,
            }) {
                fade_pose_weights.push(w);
            }
            if let Some(w) = cmds.iter().find_map(|c| match c {
                SceneCommand::SetTwoBoneIkPin { limb: LimbSlot::LeftFoot, weight, .. } => Some(*weight),
                _ => None,
            }) {
                fade_ik_weights.push(w);
            }
            if cmds.iter().any(|c| matches!(c, SceneCommand::StopLayeredClip { .. })) {
                saw_final_stop_clip = true;
            }
        }
        assert_eq!(runner.active_fading_release_count(), 0);
        assert!(saw_final_stop_clip, "final StopLayeredClip cleanup must emit once fade finishes");
        assert!(
            fade_pose_weights.len() >= 5 && *fade_pose_weights.last().unwrap() == 0.0,
            "expected multi-tick monotonic pose fade ending at 0.0, got {fade_pose_weights:?}"
        );
        for pair in fade_pose_weights.windows(2) {
            assert!(
                pair[1] < pair[0],
                "graceful fade pose weights must strictly decrease: {fade_pose_weights:?}"
            );
        }
        assert!(
            fade_ik_weights.len() >= 5 && *fade_ik_weights.last().unwrap() == 0.0,
            "foot IK pins must fade smoothly alongside pose and zero at completion: {fade_ik_weights:?}"
        );

        // Emergency physics cutoff: if actor enters RAGDOLL mid-fade, fade terminates immediately
        // on the very next tick so Euphoria physics takes over with zero lag!
        cmds.clear();
        let sid2 = runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut cmds)
            .expect("restart scene");
        for t in 21..=28u64 {
            bridge.capture_snapshot(t, &mut snap);
            cmds.clear();
            runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
        }
        cmds.clear();
        assert!(runner.stop_scene_graceful(&mut manager, sid2, Some(&snap), &mut cmds));
        assert_eq!(runner.active_fading_release_count(), 2);

        // Mark actor RAGDOLL in snapshot -> next tick cuts immediately to 0.0!
        bridge.capture_snapshot(29, &mut snap);
        snap.actors[0].flags |= ActorStateFlags::RAGDOLL;
        cmds.clear();
        runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
        assert_eq!(runner.active_fading_release_count(), 0);
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { weight, .. } if *weight == 0.0
        )));
    }

    /// Constant single-track `.bclip` (static `SKEL_Spine2` yaw) for runner lifecycle tests.
    fn make_static_spine_bclip(name: &str, yaw_rad: f32) -> Bclip {
        let rot = Quat::from_rotation_z(yaw_rad).to_array();
        Bclip {
            header: crate::bclip::BclipHeader {
                version: crate::bclip::BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 19,
                marker_count: 0,
                reserved: 0,
                duration_ms: 600,
                clip_id_hash: hash_canonical_str(name),
            },
            tracks: vec![crate::bclip::BclipTrack {
                bone_id: SKEL_SPINE2,
                translations: None,
                rotations: Some(vec![rot; 19]),
            }],
            root_motion: None,
            markers: Vec::new(),
        }
    }

    /// `(weight, override_count)` of every `PRE_EXPR_IK` apply emitted for `actor`, in order.
    fn pre_expr_ik_applies(cmds: &[SceneCommand], actor: EntityHandle) -> Vec<(f32, usize)> {
        cmds.iter()
            .filter_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides {
                    actor: a,
                    clip_hash,
                    bone_mask,
                    weight,
                    overrides,
                    ..
                } if *a == actor
                    && *clip_hash == PRE_EXPR_IK_CLIP_HASH
                    && *bone_mask == PRE_EXPR_IK_MASK_HASH =>
                {
                    Some((*weight, overrides.len()))
                }
                _ => None,
            })
            .collect()
    }

    /// `(delta_world, weight)` of every `SetPelvisOffset` emitted for `actor`, in order.
    fn pelvis_offset_cmds(cmds: &[SceneCommand], actor: EntityHandle) -> Vec<([f32; 3], f32)> {
        cmds.iter()
            .filter_map(|c| match c {
                SceneCommand::SetPelvisOffset {
                    actor: a,
                    delta_world,
                    weight,
                } if *a == actor => Some((*delta_world, *weight)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn admission_uses_stricter_rating_and_rejects_before_runner_mutation() {
        use crate::admission::Admission;
        use crate::manifest::ContentRating::{Mature, Sfw};
        let id = hash_canonical_str("acme.ik-reach:reach");
        let actor = EntityHandle::new(4, 1);
        for (pack_rating, scene_rating) in [(Sfw, Mature), (Mature, Sfw), (Mature, Mature), (Sfw, Sfw)] {
            let mut pack = ik_reach_pack(true, 1.0);
            pack.pack.content_rating = pack_rating;
            pack.scenes[0].content_rating = scene_rating;
            let clip = &mut pack.scenes[0].nodes[0].clips[0];
            clip.bclip_path = None;
            clip.anim_dict = "dict".into();
            clip.anim_clip = "gesture".into();
            let mut cmds = Vec::new();
            let mut manager = ManifestManager::new(&[pack], &mut cmds);
            cmds.clear();
            let mut runner = SceneRunner::new(1);
            runner.admission = Admission::strict();
            let snapshot = manager.current();
            let open = pack_rating == Sfw && scene_rating == Sfw;
            for reference in ["dict|gesture", " DICT : GESTURE "] {
                assert_eq!(runner.admission.clip(&snapshot, &BclipLibrary::new(), reference, actor).is_ok(), open);
            }
            let bindings = BTreeMap::from([("initiator".into(), actor)]);
            assert_eq!(runner.start_scene(&mut manager, id, bindings.clone(), None, &mut cmds).is_some(), open);
            if !open {
                assert!(cmds.is_empty());
                assert_eq!(runner.active_count(), 0);
                runner.admission = Admission::fixtures(&[actor]);
                assert!(runner.admission.scene(&snapshot, id, []).is_err());
                assert!(runner.admission.scene(&snapshot, id, [actor, EntityHandle::INVALID]).is_err());
                assert!(runner.start_scene(&mut manager, id, bindings, None, &mut cmds).is_some());
            }
        }
    }

    /// Single-actor scene: a static full-body `.bclip` (`blend_out_sec = 0.30`) plus a constant
    /// right-hand 6-DoF effector, so every `Playing` tick emits one `PRE_EXPR_IK` layer.
    fn ik_reach_pack(looping: bool, duration_sec: f32) -> crate::manifest::PackManifest {
        parse_manifest_toml(&format!(
            r#"
schema_version = 1
[pack]
id = "acme.ik-reach"
name = "IK Reach"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "reach"
display_name = "Reach"
entry_node = "hold"
allowed_anchors = ["open_ground"]
[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "hold"
duration_sec = {duration_sec:.3}
looping = {looping}
posture_in = "standing"
posture_out = "standing"
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/hold.bclip"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.30
  [[scenes.nodes.effectors]]
  source_role = "initiator"
  source_bone = "SKEL_R_Hand"
  target_kind = "world_ground"
  offset_local = [-0.25, -0.35, 1.20]
  position_weight_curve = [[0.0, 1.0], [10.0, 1.0]]
"#
        ))
        .expect("parse ik-reach manifest")
    }

    #[test]
    fn shared_origin_wardrobe_status_requires_exact_scene_and_cast() {
        use crate::manifest::ContentRating::{Mature, Sfw};

        for (pack_rating, rating, tag, allowed) in [
            (Sfw, Mature, "adult", false),
            (Mature, Sfw, "adult", false),
            (Mature, Mature, "adultish", false),
            (Mature, Mature, "", false),
            (Mature, Mature, "adult", true),
        ] {
            let mut pack = parse_manifest_toml(SHARED_PAIR).unwrap();
            pack.pack.content_rating = pack_rating;
            pack.pack.tags.push("adult".into());
            pack.scenes[0].tags.push(tag.into());
            pack.scenes[0].tags.push("temporary_coats".into());
            pack.scenes[0].content_rating = rating;
            let mut cmds = Vec::new();
            let mut manager = ManifestManager::new(&[pack], &mut cmds);
            let mut runner = SceneRunner::new(1);
            let a = EntityHandle::new(1, 1);
            let b = EntityHandle::new(2, 1);
            runner.admission = crate::admission::Admission::fixtures(&[a, b]);
            let sid = runner
                .start_scene(
                    &mut manager,
                    hash_canonical_str("test.origin:pair"),
                    BTreeMap::from([("a".into(), a), ("b".into(), b)]),
                    None,
                    &mut cmds,
                )
                .unwrap();
            let scene = runner.active_scene(sid).unwrap();
            assert_eq!(scene.permits_outerwear([a, b]), allowed);
            assert!(!scene.permits_outerwear([b, a]));
            assert!(!scene.permits_outerwear([a, EntityHandle::new(b.raw, b.gen + 1)]));
            assert!(runner.abort_scene(&mut manager, sid, &mut cmds));
            assert!(!cmds.iter().any(|cmd| matches!(
                cmd,
                SceneCommand::SnapshotActorAppearance { .. }
                    | SceneCommand::RestoreActorAppearance { .. }
                    | SceneCommand::SwapVariation { .. }
            )));
        }
    }

    #[test]
    fn graceful_stop_fades_pre_expr_ik_layer_alongside_base_pose() {
        use backlot_bridge::{GameBridge, MockBridge};

        let base_clip_hash = hash_canonical_str("clips/hold.bclip");
        let base_weight = |cmds: &[SceneCommand], actor: EntityHandle| {
            cmds.iter().find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides {
                    actor: a,
                    clip_hash,
                    weight,
                    ..
                } if *a == actor && *clip_hash == base_clip_hash => Some(*weight),
                _ => None,
            })
        };
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert(
            "clips/hold.bclip",
            Arc::new(make_static_spine_bclip("clips/hold.bclip", 0.3)),
        );

        // 1) Explicit graceful stop in the middle of a looping node.
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[ik_reach_pack(true, 2.0)], &mut cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(0.05);
        let actor =
            bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        cmds.clear();
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.ik-reach:reach"),
                roles.clone(),
                None,
                &mut cmds,
            )
            .expect("scene starts");
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        for t in 1..=12u64 {
            bridge.capture_snapshot(t, &mut world);
            cmds.clear();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
        }
        let live = pre_expr_ik_applies(&cmds, actor);
        assert!(
            matches!(live.as_slice(), [(w, n)] if *w > 0.99 && *n > 0),
            "expected exactly one live PRE_EXPR_IK apply per Playing tick, got {live:?}"
        );
        let (flag, twist) = runner.solved_right_arm(sid, actor, 12).expect("right-arm layer");
        assert_eq!(runner.arm_requested(sid, actor, 12, false), Some(true));
        assert_eq!(runner.arm_requested(sid, actor, 11, false), None);
        let arm = runner.arm_diagnostic(sid, actor, 12, false).unwrap();
        assert_eq!((flag, twist), (arm.wrist_clamped(), arm.elbow_twist_deg));
        assert!(arm.residual_mm().is_finite());
        assert!(runner.arm_diagnostic(sid, actor, 11, false).is_none());
        assert!(runner.arm_diagnostic(sid, EntityHandle::new(actor.raw, actor.gen + 1), 12, false).is_none());
        assert!(twist.abs() < 0.01);
        assert!(runner.solved_right_arm(sid, actor, 11).is_none());
        assert!(runner.solved_right_arm(sid + 1, actor, 12).is_none());
        for other in [
            EntityHandle::new(actor.raw, actor.gen + 1),
            EntityHandle::new(actor.raw + 1, actor.gen),
        ] {
            assert!(runner.solved_right_arm(sid, other, 12).is_none());
        }
        assert!(base_weight(&cmds, actor).is_some_and(|w| (w - 1.0).abs() < 1e-5));

        cmds.clear();
        assert!(runner.stop_scene_graceful(&mut manager, sid, Some(&world), &mut cmds));
        assert!(runner.solved_right_arm(sid, actor, 12).is_none());
        let stop_ik = pre_expr_ik_applies(&cmds, actor);
        assert!(
            stop_ik.iter().all(|(w, _)| *w > 1e-4),
            "graceful stop must not hard-zero the PRE_EXPR_IK layer while the base pose fades: {stop_ik:?}"
        );
        assert_eq!(
            runner.active_fading_release_count(),
            2,
            "base pose and PRE_EXPR_IK layer must both be handed to the detached fade"
        );

        let mut ik_fade = Vec::new();
        let mut base_fade = Vec::new();
        for t in 13..=22u64 {
            bridge.capture_snapshot(t, &mut world);
            cmds.clear();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
            let ik = pre_expr_ik_applies(&cmds, actor);
            assert!(ik.len() <= 1, "one PRE_EXPR_IK apply per fade tick at most: {ik:?}");
            if let Some(&(w, n)) = ik.first() {
                assert!(
                    w <= 1e-4 || n > 0,
                    "a fading PRE_EXPR_IK apply must replay the last solved overrides"
                );
                ik_fade.push(w);
            }
            if let Some(w) = base_weight(&cmds, actor) {
                base_fade.push(w);
            }
        }
        assert_eq!(runner.active_fading_release_count(), 0);
        assert!(
            ik_fade.len() >= 5
                && ik_fade[0] < 1.0
                && ik_fade[0] > 0.5
                && *ik_fade.last().unwrap() == 0.0,
            "PRE_EXPR_IK layer must fade over several ticks and end at 0.0, got {ik_fade:?}"
        );
        for pair in ik_fade.windows(2) {
            assert!(
                pair[1] < pair[0],
                "PRE_EXPR_IK fade weights must strictly decrease: {ik_fade:?}"
            );
        }
        assert_eq!(
            ik_fade.len(),
            base_fade.len(),
            "PRE_EXPR_IK layer must fade over the base layer's duration: ik={ik_fade:?} base={base_fade:?}"
        );
        for (ik_w, base_w) in ik_fade.iter().zip(&base_fade) {
            assert!(
                (ik_w - base_w).abs() < 1e-5,
                "PRE_EXPR_IK fade must track the base pose fade: ik={ik_fade:?} base={base_fade:?}"
            );
        }

        // 2) A non-looping node that runs out ends the scene gracefully from inside the tick:
        // that tick's own valid PRE_EXPR_IK apply must not be overridden by a zero-weight one.
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[ik_reach_pack(false, 0.5)], &mut cmds);
        let mut runner = SceneRunner::new(4);
        cmds.clear();
        runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.ik-reach:reach"),
                roles,
                None,
                &mut cmds,
            )
            .expect("scene starts");
        let mut finish_cmds = None;
        let mut tick = 100u64;
        while finish_cmds.is_none() && tick < 140 {
            tick += 1;
            bridge.capture_snapshot(tick, &mut world);
            cmds.clear();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
            if runner.active_count() == 0 {
                finish_cmds = Some(cmds.clone());
            }
        }
        let finish_cmds = finish_cmds.expect("non-looping scene must finish");
        let finish_ik = pre_expr_ik_applies(&finish_cmds, actor);
        assert!(
            !finish_ik.is_empty() && finish_ik.iter().all(|(w, _)| *w > 1e-4),
            "the finishing tick must not zero the PRE_EXPR_IK layer it just emitted: {finish_ik:?}"
        );
        let mut tail_fade = Vec::new();
        for _ in 0..10 {
            tick += 1;
            bridge.capture_snapshot(tick, &mut world);
            cmds.clear();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
            if let Some(&(w, _)) = pre_expr_ik_applies(&cmds, actor).first() {
                tail_fade.push(w);
            }
        }
        assert!(
            tail_fade.len() >= 5 && *tail_fade.last().unwrap() == 0.0,
            "PRE_EXPR_IK layer must fade out after a natural scene end, got {tail_fade:?}"
        );
        for pair in tail_fade.windows(2) {
            assert!(
                pair[1] < pair[0],
                "PRE_EXPR_IK fade weights must strictly decrease: {tail_fade:?}"
            );
        }
        assert_eq!(runner.active_fading_release_count(), 0);
    }

    #[test]
    fn graceful_stop_pelvis_fade_follows_what_the_last_tick_emitted() {
        use std::cell::Cell;

        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert(
            "clips/hold.bclip",
            Arc::new(make_static_spine_bclip("clips/hold.bclip", 0.3)),
        );

        // (a) The only pelvis offset is node-authored (height-delta compensation pushed directly
        // by `emit_node_pelvis_offsets`): a graceful stop must fade it with the pose, not snap it.
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.pelvis-fade"
name = "Pelvis Fade"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "tall_reach"
display_name = "Tall Reach"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 2.0
warp_duration_sec = 0.0
[[scenes.roles]]
slot = "initiator"
allow_pelvis_compensation = true
max_knee_flex_deg = 48.0
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/hold.bclip"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.30
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Head"
  weight_curve = [[0.0, 1.0], [10.0, 1.0]]
"#,
        )
        .expect("parse pelvis-fade manifest");
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(0.05);
        let init =
            bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_6ft5(), false);
        let targ = bridge.spawn_actor(
            2,
            TransformPod::from_glam(
                Vec3::new(0.0, -0.60, 0.0),
                Quat::from_rotation_z(std::f32::consts::PI),
            ),
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), init);
        roles.insert("target".to_string(), targ);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.pelvis-fade:tall_reach"),
                roles,
                None,
                &mut cmds,
            )
            .expect("scene starts");
        let st0: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &st0);

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        for t in 1..=12u64 {
            bridge.capture_snapshot(t, &mut world);
            cmds.clear();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
        }
        let live = pelvis_offset_cmds(&cmds, init);
        assert!(
            matches!(live.as_slice(), [(d, w)] if *w > 0.5 && d[2] < -1e-3),
            "expected one node-authored pelvis drop per Playing tick, got {live:?}"
        );
        let (live_delta, live_w) = live[0];

        cmds.clear();
        assert!(runner.stop_scene_graceful(&mut manager, sid, Some(&world), &mut cmds));
        let stop_pelvis = pelvis_offset_cmds(&cmds, init);
        assert!(
            stop_pelvis.iter().all(|(_, w)| *w > 1e-4),
            "graceful stop must not snap a node-authored pelvis offset to zero: {stop_pelvis:?}"
        );
        let mut pelvis_fade = Vec::new();
        for t in 13..=22u64 {
            bridge.capture_snapshot(t, &mut world);
            cmds.clear();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
            for (d, w) in pelvis_offset_cmds(&cmds, init) {
                if w > 1e-4 {
                    assert_eq!(d, live_delta, "pelvis fade must replay the last emitted delta");
                }
                pelvis_fade.push(w);
            }
        }
        assert!(
            pelvis_fade.len() >= 5
                && pelvis_fade[0] < live_w
                && pelvis_fade[0] > 0.5 * live_w
                && *pelvis_fade.last().unwrap() == 0.0,
            "node-authored pelvis offset must fade over the base blend-out, got {pelvis_fade:?}"
        );
        for pair in pelvis_fade.windows(2) {
            assert!(
                pair[1] < pair[0],
                "pelvis fade weights must strictly decrease: {pelvis_fade:?}"
            );
        }

        // (b) A merged pelvis offset that already went quiet before the stop must not be
        // re-applied and faded (stale `last_emitted_pelvis_offsets` entry => visible dip).
        struct PelvisHook {
            on: Cell<bool>,
        }
        impl MicroSolveHooks for PelvisHook {
            fn on_scene_intent(&self, _: &MicroSolveIntent) {}
            fn on_pre_ik(&self, _: &MicroSolveIntent) -> MicroSolvePreIkHint {
                MicroSolvePreIkHint {
                    has_pelvis_delta: self.on.get(),
                    pelvis_delta_mm: [0.0, 0.0, -30.0],
                    ..MicroSolvePreIkHint::default()
                }
            }
            fn on_post_ik(&self, _: &MicroSolveIntent) {}
        }
        let hook = PelvisHook { on: Cell::new(true) };
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[ik_reach_pack(true, 2.0)], &mut cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(0.05);
        let actor =
            bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        cmds.clear();
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.ik-reach:reach"),
                roles,
                None,
                &mut cmds,
            )
            .expect("scene starts");
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        let mut saw_hook_offset = false;
        for t in 1..=12u64 {
            hook.on.set(t <= 6);
            bridge.capture_snapshot(t, &mut world);
            cmds.clear();
            runner.tick_with_ground_probes_and_micro_hooks(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                None,
                Some(&hook),
                &mut cmds,
            );
            let pelvis = pelvis_offset_cmds(&cmds, actor);
            if t == 6 {
                saw_hook_offset = matches!(
                    pelvis.as_slice(),
                    [(d, w)] if *w > 0.99 && (d[2] + 0.030).abs() < 1e-5
                );
            }
            if t >= 8 {
                assert!(
                    pelvis.is_empty(),
                    "tick {t}: quiet pelvis source must emit nothing, got {pelvis:?}"
                );
            }
        }
        assert!(saw_hook_offset, "companion pelvis delta must be emitted while the hook is on");

        cmds.clear();
        assert!(runner.stop_scene_graceful(&mut manager, sid, Some(&world), &mut cmds));
        let mut after_stop = pelvis_offset_cmds(&cmds, actor);
        for t in 13..=22u64 {
            bridge.capture_snapshot(t, &mut world);
            cmds.clear();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
            after_stop.extend(pelvis_offset_cmds(&cmds, actor));
        }
        assert!(
            after_stop.iter().all(|(_, w)| *w <= 1e-4),
            "a pelvis offset that ended before the stop must not be re-applied by the fade: {after_stop:?}"
        );
    }

    #[test]
    fn merged_pelvis_offset_applies_the_weighted_sum_of_its_sources() {
        let h = EntityHandle::new(601, 1);
        let only = |cmds: &[SceneCommand]| -> ([f32; 3], f32) {
            let all = pelvis_offset_cmds(cmds, h);
            assert_eq!(all.len(), 1, "exactly one SetPelvisOffset per actor per tick: {all:?}");
            all[0]
        };
        let applied = |(d, w): ([f32; 3], f32)| [d[0] * w, d[1] * w, d[2] * w];
        let approx = |a: [f32; 3], b: [f32; 3]| a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6);

        // A single un-merged source is emitted exactly as given: raw delta and its own weight.
        let mut cmds = Vec::new();
        let mut active = BTreeSet::new();
        SceneRunner::merge_pelvis_offset_cmd(
            &mut cmds,
            0,
            &mut active,
            None,
            h,
            [0.0, 0.10, -0.20],
            0.07,
            0.35,
            (-0.35, 0.85),
        );
        let (d, w) = only(&cmds);
        assert!(approx(d, [0.0, 0.10, -0.20]) && (w - 0.07).abs() < 1e-6, "got {d:?} @ {w}");

        // A ramping source (weight 0.07) meeting a weight-1.0 source must contribute only
        // `0.07 x` its delta: consumers apply `delta * weight`, so the merged command carries the
        // pre-weighted sum at weight 1.0 (not the raw sum at the larger weight).
        SceneRunner::merge_pelvis_offset_cmd(
            &mut cmds,
            0,
            &mut active,
            None,
            h,
            [0.01, 0.0, 0.03],
            1.0,
            0.35,
            (-0.35, 0.85),
        );
        let merged = only(&cmds);
        assert!(
            approx(applied(merged), [0.01, 0.007, -0.014 + 0.03]),
            "merged pelvis offset must apply the weighted sum of both sources, got {merged:?}"
        );
        assert!((merged.1 - 1.0).abs() < 1e-6);

        // A third source accumulates onto the already pre-weighted result.
        SceneRunner::merge_pelvis_offset_cmd(
            &mut cmds,
            0,
            &mut active,
            None,
            h,
            [0.0, 0.0, -0.05],
            0.5,
            0.35,
            (-0.35, 0.85),
        );
        let merged = only(&cmds);
        assert!(
            approx(applied(merged), [0.01, 0.007, 0.016 - 0.025]),
            "third source must add `delta * weight`, got {merged:?}"
        );
        assert!((merged.1 - 1.0).abs() < 1e-6);

        // A mid-tick zero-clear is replaced in place by the raw single source.
        let mut cmds = vec![SceneCommand::SetPelvisOffset {
            actor: h,
            delta_world: [0.0; 3],
            weight: 0.0,
        }];
        SceneRunner::merge_pelvis_offset_cmd(
            &mut cmds,
            0,
            &mut active,
            None,
            h,
            [0.0, 0.0, 0.04],
            0.6,
            0.35,
            (-0.35, 0.85),
        );
        let (d, w) = only(&cmds);
        assert!(approx(d, [0.0, 0.0, 0.04]) && (w - 0.6).abs() < 1e-6, "got {d:?} @ {w}");

        // The clamp still bounds the merged (pre-weighted) delta.
        let mut cmds = vec![SceneCommand::SetPelvisOffset {
            actor: h,
            delta_world: [0.0, 0.0, 0.80],
            weight: 1.0,
        }];
        SceneRunner::merge_pelvis_offset_cmd(
            &mut cmds,
            0,
            &mut active,
            None,
            h,
            [0.50, 0.0, 0.50],
            1.0,
            0.35,
            (-0.35, 0.85),
        );
        let (d, w) = only(&cmds);
        assert!(approx(d, [0.35, 0.0, 0.85]) && (w - 1.0).abs() < 1e-6, "got {d:?} @ {w}");
        assert!(active.contains(&h));
    }

    #[test]
    fn stage2_warp_pelvis_offset_applies_the_decay_once_not_squared() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.warp-decay"
name = "Warp Decay"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "warp_scene"
display_name = "Warp Scene"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 1.2
warp_duration_sec = 0.25
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
"#,
        )
        .expect("parse warp-decay manifest");
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut bridge = MockBridge::new(0.05);
        let mover = bridge.spawn_actor(
            10,
            TransformPod::from_glam(Vec3::new(0.0, 0.80, 0.0), Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let other =
            bridge.spawn_actor(11, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), mover);
        roles.insert("target".to_string(), other);
        runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.warp-decay:warp_scene"),
                roles,
                None,
                &mut cmds,
            )
            .expect("scene starts");
        let st0: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &st0);

        // Applied pelvis shift (`delta * weight`, what every consumer evaluates) per warp tick.
        let mut world = WorldSnapshot::default();
        let mut applied: Vec<Vec3> = Vec::new();
        let mut first_weight = None;
        for tick in 1..=10u64 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 0.05;
            cmds.clear();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
            if let Some(&(d, w)) = pelvis_offset_cmds(&cmds, mover).last() {
                if w > 1e-4 {
                    first_weight.get_or_insert(w);
                    applied.push(Vec3::from_array(d) * w);
                }
            }
        }
        assert_eq!(first_weight, Some(1.0), "warp must start at full weight (decay = 1.0)");
        assert_eq!(applied.len(), 5, "0.25 s warp at 50 ms ticks emits 5 offsets: {applied:?}");
        let initial = applied[0];
        assert!(initial.length() > 0.05, "expected a real warp delta, got {initial:?}");
        for (k, got) in applied.iter().enumerate() {
            let u = (k as f32 * 0.05 / 0.25).clamp(0.0, 1.0);
            let decay = 1.0 - u * u * (3.0 - 2.0 * u);
            let want = initial * decay;
            assert!(
                got.distance(want) < 1e-4,
                "warp tick {k}: applied pelvis shift must be `initial * decay` ({want:?}), got {got:?}"
            );
        }
    }

    /// Two-node corridor scene (`hold_a` -> `hold_b` on completion). Both corridor contacts of
    /// `hold_a` persist into `hold_b` when `second_node_contacts` is set, otherwise `hold_b` has
    /// none. `hold_a` also plays a `.bclip` under a mask `hold_b` never uses (not handed off).
    fn corridor_two_node_pack(second_node_contacts: bool) -> crate::manifest::PackManifest {
        let contacts = r#"
  [[scenes.nodes.contact_anchors]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "hand_probe"
  target_bone = "mouth_corridor"
  max_cone_deg = 35.0
  min_depth_m = 0.0
  max_depth_m = 0.12
  [[scenes.nodes.contact_anchors]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "pelvis_probe"
  target_bone = "pelvic_corridor"
  max_cone_deg = 35.0
  min_depth_m = 0.0
  max_depth_m = 0.12
  [[scenes.nodes.contact_anchors]]
  source_role = "initiator"
  target_role = "target"
  kind = "pelvis_to_pelvis"
  offset_local = [0.0, 0.30, 0.0]
  [[scenes.nodes.effectors]]
  source_role = "initiator"
  source_bone = "SKEL_R_Hand"
  target_kind = "world_ground"
  offset_local = [-0.25, -0.35, 1.20]
  position_weight_curve = [[0.0, 1.0], [10.0, 1.0]]
"#;
        let second = if second_node_contacts { contacts } else { "" };
        parse_manifest_toml(&format!(
            r#"
schema_version = 1
[pack]
id = "acme.node-change"
name = "Node Change Contacts"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[bone_masks.aux]
mode = "override"
bones = ["SKEL_Spine2"]

[sockets.hand_probe]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.14, 0.0]
kind = "point"
entry_radius_m = 0.014
compliance = 0.0

[sockets.pelvis_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.10, 0.0]
kind = "chain"
chain_bones = ["AUX_genital_01", "AUX_genital_02"]
entry_radius_m = 0.020
segment_radii_m = [0.020, 0.018]
segment_lengths_m = [0.05, 0.05]
compliance = 0.5

[sockets.mouth_corridor]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.0

[sockets.pelvic_corridor]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "pelvis.corridor_entry"
kind = "corridor"
entry_radius_m = 0.020
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.5

[[scenes]]
id = "two_holds"
display_name = "Two Holds"
entry_node = "hold_a"
[scenes.approach]
capture_radius_m = 2.0
warp_duration_sec = 0.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold_a"
duration_sec = 0.25
looping = false
{contacts}
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/aux.bclip"
  bone_mask = "aux"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

[[scenes.nodes]]
id = "hold_b"
duration_sec = 4.0
looping = true
{second}
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "d"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

[[scenes.edges]]
from = "hold_a"
to = "hold_b"
trigger = "on_complete"
crossfade_sec = 0.0
"#
        ))
        .expect("parse node-change manifest")
    }

    #[test]
    fn node_change_keeps_persisting_contacts_live_and_clears_dropped_ones_within_one_tick() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum LiveKey {
            Pelvis(EntityHandle),
            Effector(EntityHandle, u16),
            Layer(EntityHandle, InternedId, InternedId),
        }
        // Every weight written this tick per pelvis offset / 6-DoF effector / pose layer, in order.
        fn weight_writes(cmds: &[SceneCommand]) -> BTreeMap<LiveKey, Vec<f32>> {
            let mut out: BTreeMap<LiveKey, Vec<f32>> = BTreeMap::new();
            for c in cmds {
                match c {
                    SceneCommand::SetPelvisOffset { actor, weight, .. } => {
                        out.entry(LiveKey::Pelvis(*actor)).or_default().push(*weight);
                    }
                    SceneCommand::SetSixDofEffector {
                        actor,
                        source_bone_id,
                        position_weight,
                        orientation_weight,
                        ..
                    } => {
                        out.entry(LiveKey::Effector(*actor, *source_bone_id))
                            .or_default()
                            .push(position_weight.max(*orientation_weight));
                    }
                    SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash,
                        bone_mask,
                        weight,
                        ..
                    } => {
                        out.entry(LiveKey::Layer(*actor, *clip_hash, *bone_mask))
                            .or_default()
                            .push(*weight);
                    }
                    _ => {}
                }
            }
            out
        }

        let skel = SkeletonMetrics::preset_average();
        let init_root =
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI));
        let targ_root = TransformPod::from_glam(Vec3::new(0.0, 0.36, 0.0), Quat::IDENTITY);
        let targ_bones = default_biped_bones(targ_root, skel);
        let head_tf = targ_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .unwrap();
        let mouth_world =
            head_tf.position_vec3() + head_tf.rotation_quat() * Vec3::new(0.0, -0.09, -0.02);
        let mut init_bones = default_biped_bones(init_root, skel);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(
                    mouth_world + Vec3::new(0.02, -0.10, 0.01),
                    Quat::from_rotation_z(15.0_f32.to_radians()),
                );
            }
        }
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert(
            "clips/aux.bclip",
            Arc::new(make_static_spine_bclip("clips/aux.bclip", 0.2)),
        );
        let aux_layer = |actor: EntityHandle| {
            LiveKey::Layer(
                actor,
                hash_canonical_str("clips/aux.bclip"),
                hash_canonical_str("aux"),
            )
        };

        for second_node_contacts in [true, false] {
            let mut init_cmds = Vec::new();
            let mut manager = ManifestManager::new(
                &[corridor_two_node_pack(second_node_contacts)],
                &mut init_cmds,
            );
            let mut runner = SceneRunner::new(4);
            let mut bridge = MockBridge::new(1.0 / 60.0);
            let h_init = bridge.spawn_actor(1, init_root, skel, false);
            let h_targ = bridge.spawn_actor(2, targ_root, skel, false);
            bridge.set_actor_bones(h_init, init_bones.clone());
            bridge.set_actor_bones(h_targ, targ_bones.clone());
            let mut roles = BTreeMap::new();
            roles.insert("initiator".to_string(), h_init);
            roles.insert("target".to_string(), h_targ);
            let sid = runner
                .start_scene(
                    &mut manager,
                    hash_canonical_str("acme.node-change:two_holds"),
                    roles,
                    None,
                    &mut init_cmds,
                )
                .expect("scene starts");
            let stamped: Vec<_> = init_cmds
                .into_iter()
                .map(|command| StampedCommand {
                    issued_tick: 0,
                    command,
                })
                .collect();
            bridge.execute_commands(0, &stamped);

            let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
            let capture = |bridge: &mut MockBridge, world: &mut WorldSnapshot, tick: u64| {
                bridge.capture_snapshot(tick, world);
                world.delta_sec = 1.0 / 60.0;
                let i_start = world.pre_ik_bones.len() as u32;
                world.pre_ik_bones.extend_from_slice(&init_bones);
                let t_start = world.pre_ik_bones.len() as u32;
                world.pre_ik_bones.extend_from_slice(&targ_bones);
                for actor in &mut world.actors {
                    actor
                        .flags
                        .insert(backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE);
                    if actor.handle == h_init {
                        actor.pre_ik_bone_slice = (i_start, init_bones.len() as u16);
                    } else if actor.handle == h_targ {
                        actor.pre_ik_bone_slice = (t_start, targ_bones.len() as u16);
                    }
                }
            };
            let ik_layer = LiveKey::Layer(h_init, PRE_EXPR_IK_CLIP_HASH, PRE_EXPR_IK_MASK_HASH);
            let hand_effector = LiveKey::Effector(h_init, SKEL_R_HAND);
            let mouth_key = (h_init, h_targ, "mouth_corridor".to_string());
            // Contact state the scene owns after a tick: every pelvis offset, 6-DoF effector, the
            // island IK layer and all corridor-owned layers whose final write was non-zero.
            let live_contact_keys = |runner: &SceneRunner, writes: &BTreeMap<LiveKey, Vec<f32>>| {
                let scene = runner.active.get(&sid).expect("scene active");
                writes
                    .iter()
                    .filter(|(key, ws)| {
                        ws.last().is_some_and(|w| *w > 1e-4)
                            && match key {
                                LiveKey::Pelvis(_) | LiveKey::Effector(..) => true,
                                LiveKey::Layer(a, c, m) => {
                                    **key == ik_layer
                                        || scene.active_corridor_layers.contains(&(*a, *c, *m))
                                }
                            }
                    })
                    .map(|(key, _)| *key)
                    .collect::<BTreeSet<LiveKey>>()
            };

            // Run `hold_a` until the tick that fires the edge into `hold_b`.
            let mut tick = 0u64;
            let mut live = BTreeSet::new();
            let mut edge_writes = None;
            while edge_writes.is_none() && tick < 60 {
                tick += 1;
                capture(&mut bridge, &mut world, tick);
                let mut cmds = Vec::new();
                runner.tick_with_clips(
                    &world,
                    &mut manager,
                    &Stage2DummyCtx,
                    None,
                    Some(&clip_lib),
                    &mut cmds,
                );
                let writes = weight_writes(&cmds);
                if runner.current_node_id(sid) == Some("hold_b") {
                    edge_writes = Some(writes);
                } else {
                    live = live_contact_keys(&runner, &writes);
                }
            }
            let edge_writes = edge_writes.expect("hold_a must transition into hold_b");
            assert!(
                live.contains(&ik_layer)
                    && live.contains(&hand_effector)
                    && live.contains(&LiveKey::Pelvis(h_init))
                    && live.iter().any(|k| matches!(k, LiveKey::Layer(..)) && *k != ik_layer),
                "hold_a must own an IK layer, a hand effector, a pelvis offset and a corridor layer: {live:?}"
            );

            // Transition tick: this tick's valid contact commands must stand (the native side is
            // last-write-wins per tick), so no zero-weight write may follow or precede them.
            for key in &live {
                let ws = edge_writes.get(key).map(Vec::as_slice).unwrap_or(&[]);
                assert!(
                    !ws.is_empty() && ws.iter().all(|w| *w > 1e-4),
                    "transition tick (contacts persist = {second_node_contacts}) must not zero live {key:?}: {ws:?}"
                );
            }
            // A base `.bclip` layer the next node does not take over is still released right away.
            assert_eq!(
                edge_writes
                    .get(&aux_layer(h_init))
                    .and_then(|ws| ws.last())
                    .copied(),
                Some(0.0),
                "a base clip layer that is not handed off must still be zeroed on the transition tick"
            );
            {
                let scene = runner.active.get(&sid).unwrap();
                assert_eq!(
                    scene.corridor_hysteresis.contains_key(&mouth_key),
                    second_node_contacts,
                    "corridor hysteresis must survive the node change exactly for contacts the next node keeps"
                );
            }

            // First tick of `hold_b`.
            tick += 1;
            capture(&mut bridge, &mut world, tick);
            let mut cmds = Vec::new();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
            let first_b = weight_writes(&cmds);
            if second_node_contacts {
                for key in &live {
                    let ws = first_b.get(key).map(Vec::as_slice).unwrap_or(&[]);
                    assert!(
                        !ws.is_empty() && ws.iter().all(|w| *w > 1e-4),
                        "persisting {key:?} must stay live on the first tick of hold_b: {ws:?}"
                    );
                }
            } else {
                for key in &live {
                    let ws = first_b.get(key).map(Vec::as_slice).unwrap_or(&[]);
                    assert_eq!(
                        ws,
                        &[0.0],
                        "dropped {key:?} must be cleared exactly once on the first tick of hold_b"
                    );
                }
                let scene = runner.active.get(&sid).unwrap();
                assert!(scene.active_effectors.is_empty(), "{:?}", scene.active_effectors);
                assert!(scene.active_pelvis_offsets.is_empty());
                assert!(scene.active_corridor_layers.is_empty());
                assert!(scene.corridor_hysteresis.is_empty());
                assert!(!scene.active_bclips.iter().any(|&(a, c, m)| {
                    live.contains(&LiveKey::Layer(a, c, m))
                }));

                // Nothing is zeroed a second time afterwards.
                tick += 1;
                capture(&mut bridge, &mut world, tick);
                let mut cmds = Vec::new();
                runner.tick_with_clips(
                    &world,
                    &mut manager,
                    &Stage2DummyCtx,
                    None,
                    Some(&clip_lib),
                    &mut cmds,
                );
                let second_b = weight_writes(&cmds);
                for key in &live {
                    assert!(
                        !second_b.contains_key(key),
                        "dropped {key:?} must not be written again: {:?}",
                        second_b.get(key)
                    );
                }
                continue;
            }

            // Imperative `jump_to_node` while the contacts persist: same guarantees.
            let mut live_b = BTreeSet::new();
            for _ in 0..5 {
                tick += 1;
                capture(&mut bridge, &mut world, tick);
                let mut cmds = Vec::new();
                runner.tick_with_clips(
                    &world,
                    &mut manager,
                    &Stage2DummyCtx,
                    None,
                    Some(&clip_lib),
                    &mut cmds,
                );
                live_b = live_contact_keys(&runner, &weight_writes(&cmds));
            }
            assert!(live_b.contains(&ik_layer) && live_b.contains(&hand_effector));
            let mut jump_cmds = Vec::new();
            assert!(runner.jump_to_node(
                sid,
                "hold_b",
                &world,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut jump_cmds,
            ));
            let jump_writes = weight_writes(&jump_cmds);
            for key in &live_b {
                let ws = jump_writes.get(key).map(Vec::as_slice).unwrap_or(&[]);
                assert!(
                    ws.iter().all(|w| *w > 1e-4),
                    "jump_to_node must not zero persisting {key:?}: {ws:?}"
                );
            }
            {
                let scene = runner.active.get(&sid).unwrap();
                assert!(scene.corridor_hysteresis.contains_key(&mouth_key));
                assert!(scene.active_bclips.contains(&(
                    h_init,
                    PRE_EXPR_IK_CLIP_HASH,
                    PRE_EXPR_IK_MASK_HASH
                )));
            }
            tick += 1;
            capture(&mut bridge, &mut world, tick);
            let mut cmds = Vec::new();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
            let after_jump = weight_writes(&cmds);
            for key in &live_b {
                let ws = after_jump.get(key).map(Vec::as_slice).unwrap_or(&[]);
                assert!(
                    !ws.is_empty() && ws.iter().all(|w| *w > 1e-4),
                    "persisting {key:?} must stay live on the tick after jump_to_node: {ws:?}"
                );
            }
        }
    }

    #[test]
    fn corridor_attached_prop_auto_scales_taper_radii_and_facial_driver_output() {
        use backlot_bridge::{AttachedPropSnapshot, GameBridge, MockBridge, StampedCommand, TickId};
        use crate::WillingnessResult;

        struct DummyCtx;
        impl ActorContextView for DummyCtx {
            fn tick(&self) -> TickId {
                1
            }
            fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
                Some(0.5)
            }
            fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> {
                None
            }
            fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool {
                false
            }
            fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
                0.5
            }
            fn evaluate_willingness(
                &self,
                _: EntityHandle,
                _: &[EntityHandle],
                _: &[InternedId],
            ) -> WillingnessResult {
                WillingnessResult {
                    accepted: true,
                    score: 1.0,
                    reason_tag: 0,
                }
            }
        }

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.prop-scale"
name = "Prop Auto Scale"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[sockets.bottle_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.0, 0.0]
kind = "point"
segment_radii_m = [0.036, 0.024, 0.016]
compliance = 0.0

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
offset_local = [0.0, 0.0, 0.0]
kind = "corridor"
entry_radius_m = 0.036
min_depth_m = 0.0
max_depth_m = 0.10
compliance = 0.0

[[contact_drivers]]
id = "oral_auto_size"
target_role = "target"
source_socket = "mouth_entry"
inputs = ["anticipated_radial_strain", "effective_probe_radius_mm"]
  [[contact_drivers.targets]]
  bone = "FACIAL_jaw"
  channel = "rot_x_deg"
  source = "anticipated_radial_strain"
  curve = [[0.0, 0.0], [1.0, 28.0], [2.0, 44.0]]
  [[contact_drivers.targets]]
  bone = "FACIAL_L_LipCorner"
  channel = "pos_x_mm"
  source = "effective_probe_radius_mm"
  curve = [[0.0, 0.0], [40.0, 12.0]]

[[scenes]]
id = "feed_prop"
display_name = "Feed Prop"
entry_node = "engage"
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "engage"
duration_sec = 2.0
looping = true
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "bottle_tip"
  target_bone = "mouth_entry"
  min_depth_m = 0.0
  max_depth_m = 0.10
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse prop-scale manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_targ = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);

        // Place initiator's SKEL_R_Hand right at target's SKEL_Head + (0, 0.05, 0) -> mid-depth (0.5).
        let targ_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        let head_pos = targ_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf.position_vec3()))
            .unwrap();
        let mut init_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(head_pos + Vec3::new(0.0, 0.05, 0.0), Quat::IDENTITY);
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
        bridge.set_actor_bones(h_targ, targ_bones.clone());

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.prop-scale:feed_prop"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .iter()
            .cloned()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let jaw_id = resolve_bone_id("FACIAL_jaw");
        let corner_id = resolve_bone_id("FACIAL_L_LipCorner");
        let driver_clip_hash = hash_canonical_str("__backlot_reactive_drivers:clip");

        let extract_facial = |cmds: &[SceneCommand]| -> (f32, f32) {
            let ovs = cmds
                .iter()
                .find_map(|c| match c {
                    SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash,
                        overrides,
                        ..
                    } if *actor == h_targ && *clip_hash == driver_clip_hash => Some(overrides),
                    _ => None,
                })
                .expect("facial contact driver overrides must emit for target");
            let jaw_deg = ovs
                .iter()
                .find(|o| o.bone_id == jaw_id)
                .and_then(|o| o.local_rotation)
                .map(|q| Quat::from_array(q).angle_between(Quat::IDENTITY).to_degrees())
                .unwrap_or(0.0);
            let corner_x_mm = ovs
                .iter()
                .find(|o| o.bone_id == corner_id)
                .and_then(|o| o.local_translation)
                .map(|t| t[0] * 1000.0)
                .unwrap_or(0.0);
            (jaw_deg, corner_x_mm)
        };

        // 1. Small vial (`radius_m = 0.018` -> 0.5x of authored max 0.036 -> mid radius = 0.012m).
        let mut world = WorldSnapshot::with_capacity(2, 48, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        world.attached_props.push(AttachedPropSnapshot::from_half_extents(
            h_init,
            hash_canonical_str("prop_small_vial"),
            SKEL_R_HAND,
            [0.018, 0.018, 0.075],
        ));
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        let telem_vial = runner
            .corridor_telemetry(sid, "mouth_entry")
            .expect("vial telemetry");
        assert!(
            (telem_vial.effective_probe_radius_m - 0.012).abs() < 1e-4,
            "vial mid radius should scale 0.5x to 0.012m, got {}",
            telem_vial.effective_probe_radius_m
        );
        assert!(
            (telem_vial.anticipated_radial_strain - (0.012 / 0.036)).abs() < 1e-4,
            "vial anticipated_radial_strain expected 0.3333, got {}",
            telem_vial.anticipated_radial_strain
        );
        let (vial_jaw_deg, vial_corner_mm) = extract_facial(&cmds);

        // 2. Wide canteen (`radius_m = 0.054` -> 1.5x of authored max 0.036 -> mid radius = 0.036m).
        world.tick = 2;
        world.attached_props.clear();
        world.attached_props.push(AttachedPropSnapshot::from_half_extents(
            h_init,
            hash_canonical_str("prop_wide_canteen"),
            SKEL_R_HAND,
            [0.054, 0.054, 0.11],
        ));
        cmds.clear();
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        let telem_canteen = runner
            .corridor_telemetry(sid, "mouth_entry")
            .expect("canteen telemetry");
        assert!(
            (telem_canteen.effective_probe_radius_m - 0.036).abs() < 1e-4,
            "canteen mid radius should scale 1.5x to 0.036m, got {}",
            telem_canteen.effective_probe_radius_m
        );
        assert!(
            (telem_canteen.anticipated_radial_strain - 1.0).abs() < 1e-4,
            "canteen anticipated_radial_strain expected 1.0, got {}",
            telem_canteen.anticipated_radial_strain
        );
        let (canteen_jaw_deg, canteen_corner_mm) = extract_facial(&cmds);

        assert!(
            canteen_jaw_deg > vial_jaw_deg * 2.5,
            "wide canteen must drive much wider jaw opening than small vial: vial={vial_jaw_deg:.2} deg, canteen={canteen_jaw_deg:.2} deg"
        );
        assert!(
            (canteen_jaw_deg - 28.0).abs() < 0.2,
            "canteen at strain 1.0 must reach 28 deg jaw, got {canteen_jaw_deg:.2}"
        );
        assert!(
            canteen_corner_mm > vial_corner_mm * 2.5,
            "wide canteen must drive wider lip stretch than small vial: vial={vial_corner_mm:.2} mm, canteen={canteen_corner_mm:.2} mm"
        );

        // 3. Also verify empty `segment_radii_m` falls back directly to `measured.radius_m`!
        let pack_no_taper = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.prop-notaper"
name = "Prop No Taper"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[sockets.bottle_tip]
parent_bone = "SKEL_R_Hand"
kind = "point"
entry_radius_m = 0.016
compliance = 0.0
[sockets.mouth_entry]
parent_bone = "SKEL_Head"
kind = "corridor"
entry_radius_m = 0.040
min_depth_m = 0.0
max_depth_m = 0.10
compliance = 0.0
[[scenes]]
id = "feed_plain"
display_name = "Feed Plain"
entry_node = "engage"
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "engage"
duration_sec = 2.0
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "bottle_tip"
  target_bone = "mouth_entry"
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .unwrap();
        let mut init2 = Vec::new();
        let mut mgr2 = ManifestManager::new(&[pack_no_taper], &mut init2);
        let mut runner2 = SceneRunner::new(4);
        let mut roles2 = BTreeMap::new();
        roles2.insert("initiator".into(), h_init);
        roles2.insert("target".into(), h_targ);
        let sid2 = runner2
            .start_scene(
                &mut mgr2,
                hash_canonical_str("acme.prop-notaper:feed_plain"),
                roles2,
                None,
                &mut init2,
            )
            .unwrap();
        cmds.clear();
        runner2.tick(&mut mgr2, &world, &DummyCtx, &mut cmds);
        let t_plain = runner2
            .corridor_telemetry(sid2, "mouth_entry")
            .expect("plain telemetry");
        assert!(
            (t_plain.effective_probe_radius_m - 0.054).abs() < 1e-4,
            "without segment_radii_m, AttachedPropSnapshot.radius_m (0.054) must drive probe_radius_m, got {}",
            t_plain.effective_probe_radius_m
        );
    }

    /// A held prop that is short relative to the contact's depth range must not carry its holding
    /// hand into the opening: the commanded tip pose, re-expressed as a hand pose and checked
    /// against the solved hand surface, keeps every finger/palm sphere in front of the entry plane
    /// even with the hand driven deep past the opening.
    #[test]
    fn corridor_held_short_prop_keeps_the_hand_in_front_of_the_entry_plane() {
        use backlot_bridge::{AttachedPropSnapshot, GameBridge, MockBridge, StampedCommand, TickId};
        use crate::WillingnessResult;

        struct DummyCtx;
        impl ActorContextView for DummyCtx {
            fn tick(&self) -> TickId {
                1
            }
            fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
                Some(0.5)
            }
            fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> {
                None
            }
            fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool {
                false
            }
            fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
                0.5
            }
            fn evaluate_willingness(
                &self,
                _: EntityHandle,
                _: &[EntityHandle],
                _: &[InternedId],
            ) -> WillingnessResult {
                WillingnessResult {
                    accepted: true,
                    score: 1.0,
                    reason_tag: 0,
                }
            }
        }

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.short-prop"
name = "Short Prop"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[sockets.bottle_tip]
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
kind = "point"
segment_radii_m = [0.030, 0.030, 0.012]
compliance = 0.0

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
offset_local = [0.0, 0.0, 0.0]
kind = "corridor"
entry_radius_m = 0.036
min_depth_m = 0.0
max_depth_m = 0.10
compliance = 0.0

[[scenes]]
id = "feed_short"
display_name = "Feed Short"
entry_node = "engage"
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "engage"
duration_sec = 2.0
looping = true
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "bottle_tip"
  target_bone = "mouth_entry"
  min_depth_m = 0.0
  max_depth_m = 0.10
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse short-prop manifest");

        // Tip depth the animated hand pushes the bottle to (the contact allows 100 mm).
        for push_in_m in [0.04_f32, 0.09] {
            let mut init_cmds = Vec::new();
            let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut init_cmds);
            let mut runner = SceneRunner::new(4);
            let mut bridge = MockBridge::new(1.0 / 60.0);
            let skel = SkeletonMetrics::preset_average();
            let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
            let h_targ = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);
            let targ_bones = default_biped_bones(TransformPod::IDENTITY, skel);
            let head_pos = targ_bones
                .iter()
                .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf.position_vec3()))
                .unwrap();
            // Hand turned so the wrapped bottle (hand -Y) points into the mouth (+Y), placed so
            // the solved prop tip sits `push_in_m` inside the entry plane.
            let hand_rot = Quat::from_rotation_z(std::f32::consts::PI);
            // 160 mm x 60 mm bottle: the fist covers most of it.
            let bottle = AttachedPropSnapshot::from_half_extents(
                h_init,
                hash_canonical_str("prop_short_bottle"),
                SKEL_R_HAND,
                [0.030, 0.030, 0.080],
            );
            let req = GraspRequest {
                archetype: GraspArchetype::CylinderWrap,
                side: HandSide::Right,
                prop: build_prop_geometry_for_socket(None, Some(&bottle), ""),
                hand_scale: 1.0,
                grip_pressure: 0.78,
                has_four_phalanx_fingers: false,
            };
            let probe_radii = [0.030_f32, 0.030, 0.012];
            let tip_in_hand = Vec3::from_array(
                synthesize_grasp_with_station(&req, None, &probe_radii, None, None, None)
                    .prop_tip_offset_in_hand_m,
            );
            let hand_pos = head_pos + Vec3::new(0.0, push_in_m, 0.0) - hand_rot * tip_in_hand;
            let mut init_bones = default_biped_bones(TransformPod::IDENTITY, skel);
            for (id, tf) in &mut init_bones {
                if *id == SKEL_R_HAND {
                    *tf = TransformPod::from_glam(hand_pos, hand_rot);
                }
            }
            bridge.set_actor_bones(h_init, init_bones);
            bridge.set_actor_bones(h_targ, targ_bones);
            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), h_init);
            roles.insert("target".into(), h_targ);
            let sid = runner
                .start_scene(
                    &mut manager,
                    hash_canonical_str("acme.short-prop:feed_short"),
                    roles,
                    None,
                    &mut init_cmds,
                )
                .expect("scene starts");
            let stamped: Vec<_> = init_cmds
                .iter()
                .cloned()
                .map(|command| StampedCommand {
                    issued_tick: 0,
                    command,
                })
                .collect();
            bridge.execute_commands(0, &stamped);

            let mut world = WorldSnapshot::with_capacity(2, 48, 1, 1);
            let mut cmds = Vec::new();
            for tick in 1..=90 {
                bridge.capture_snapshot(tick, &mut world);
                world.delta_sec = 1.0 / 60.0;
                world.attached_props.clear();
                world.attached_props.push(bottle.clone());
                cmds.clear();
                runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
            }

            let plans = runner.probe_grip_clearances(sid);
            assert_eq!(plans.len(), 1, "one held-probe engagement");
            let plan = plans[0].1;
            assert!(
                plan.depth_clamped && plan.effective_max_depth_m < plan.requested_max_depth_m,
                "a 160 mm bottle cannot reach 100 mm deep without the fist arriving: {plan:?}"
            );
            assert!(
                plan.effective_max_depth_m + plan.standoff_m
                    <= plan.hand.free_tip_length_m + 1e-4
                    || plan.effective_max_depth_m <= plan.min_depth_m + 1e-6,
                "{plan:?}"
            );

            let (offset, rot, target, target_rot) = cmds
                .iter()
                .rev()
                .find_map(|c| match c {
                    SceneCommand::SetSixDofEffector {
                        actor,
                        source_offset_local,
                        source_rot_local,
                        target_world,
                        target_rot: Some(target_rot),
                        position_weight,
                        ..
                    } if *actor == h_init && *position_weight > 1e-4 => Some((
                        Vec3::from_array(*source_offset_local),
                        Quat::from_array(*source_rot_local),
                        Vec3::from_array(*target_world),
                        Quat::from_array(*target_rot),
                    )),
                    _ => None,
                })
                .expect("probe effector emitted");
            // Hand pose the IK is asked for, from the emitted command alone.
            let hand_rot = (target_rot * rot.normalize().conjugate()).normalize();
            let hand_pos = target - hand_rot * offset;
            // The mouth entry is the identity-rotated head origin; its inward axis is +Y.
            let inward = Vec3::Y;
            let tip_depth = (target - head_pos).dot(inward);
            assert!(
                tip_depth <= plan.effective_max_depth_m + 2e-3,
                "push {push_in_m}: tip commanded to {tip_depth} past the {} cap",
                plan.effective_max_depth_m
            );
            let leading = plan
                .hand
                .samples()
                .map(|(p, r, _)| (hand_pos + hand_rot * p - head_pos).dot(inward) + r)
                .fold(f32::NEG_INFINITY, f32::max);
            assert!(
                leading + plan.standoff_m <= 1e-3,
                "push {push_in_m}: hand leading edge only {:.1} mm in front of the entry plane \
                 (standoff {:.1} mm)",
                -leading * 1000.0,
                plan.standoff_m * 1000.0
            );
            assert!(
                (plan.last_hand_entry_clearance_m + leading).abs() < 1e-3,
                "runner-recorded clearance {} must match the emitted pose ({})",
                plan.last_hand_entry_clearance_m,
                -leading
            );
        }
    }

    #[test]
    fn corridor_zero_compliance_full_hand_yield_oriented_axis_and_cooperative_head_aim() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand, TickId};
        use crate::WillingnessResult;

        struct DummyCtx;
        impl ActorContextView for DummyCtx {
            fn tick(&self) -> TickId {
                1
            }
            fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
                Some(0.5)
            }
            fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> {
                None
            }
            fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool {
                false
            }
            fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
                0.5
            }
            fn evaluate_willingness(
                &self,
                _: EntityHandle,
                _: &[EntityHandle],
                _: &[InternedId],
            ) -> WillingnessResult {
                WillingnessResult {
                    accepted: true,
                    score: 1.0,
                    reason_tag: 0,
                }
            }
        }

        // Socket `bottle_tip` has offset `[0, 0.15, 0]` (chord purely +Y),
        // while `rotation_deg = [80, 0, 0]` tilts its canonical +Y insertion axis 80 deg toward +Z!
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.head-aim"
name = "Head Aim & Full Hand Yield"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[sockets.bottle_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.15, 0.0]
rotation_deg = [80.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.016
compliance = 0.0

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
offset_local = [0.0, 0.0, 0.0]
kind = "corridor"
entry_radius_m = 0.040
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.0

[[scenes]]
id = "coop_head"
display_name = "Coop Head"
entry_node = "engage"
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "engage"
duration_sec = 2.0
looping = true
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "bottle_tip"
  target_bone = "mouth_entry"
  max_cone_deg = 20.0
  min_depth_m = 0.0
  max_depth_m = 0.12
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse head-aim manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        // Rotate target 90 deg around Z to verify local-space quaternion conjugation under arbitrary yaw!
        let targ_root = TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
        let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_targ = bridge.spawn_actor(2, targ_root, skel, false);

        let targ_bones = default_biped_bones(targ_root, skel);
        let head_tf = targ_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .unwrap();
        let head_pos = head_tf.position_vec3();
        let head_rot = head_tf.rotation_quat();
        let corridor_inward = head_rot * Vec3::Y;

        // Place probe tip at corridor-local `(dx = 0.06, depth = 0.05, dz = 0.04)`,
        // with hand rotation matching `head_rot` so `bottle_tip` chord = corridor_inward
        // while `bottle_tip`'s oriented +Y axis is tilted 80 deg from `corridor_inward`!
        let tip_world = head_pos + head_rot * Vec3::new(0.06, 0.05, 0.04);
        let hand_world_pos = tip_world - head_rot * Vec3::new(0.0, 0.15, 0.0);
        let mut init_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(hand_world_pos, head_rot);
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
        bridge.set_actor_bones(h_targ, targ_bones.clone());

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let _sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.head-aim:coop_head"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .iter()
            .cloned()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let mut world = WorldSnapshot::with_capacity(2, 48, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;

        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);

        // 1. Explicit zero compliance on both sockets -> ZERO SetPelvisOffset emitted!
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, SceneCommand::SetPelvisOffset { .. })),
            "zero-compliance sockets must never emit SetPelvisOffset: {cmds:?}"
        );

        // 2. 100% of positional error goes to initiator's 6-DoF hand effector (0% discarded!),
        //    feedforward coop_aim updates the corridor on Frame 1 with zero 1-frame lag,
        //    AND target_rot aligns the oriented 80-deg probe axis coaxially to the aimed axis!
        let (eff_target_world, eff_target_rot) = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    target_world,
                    target_rot,
                    position_weight,
                    ..
                } if *actor == h_init && *source_bone_id == SKEL_R_HAND && *position_weight > 0.99 => {
                    Some((
                        Vec3::from_array(*target_world),
                        target_rot.map(Quat::from_array),
                    ))
                }
                _ => None,
            })
            .expect("6-DoF effector must emit for initiator hand");
        let target_rot = eff_target_rot.expect("target_rot present");

        // 3. Cooperative head/neck additive aim emitted on target, clamped to <= 16 deg total
        //    and split 70% SKEL_Head (11.2 deg) / 30% SKEL_Neck_1 (4.8 deg)!
        let head_aim_clip_hash = hash_canonical_str("__backlot_corridor_head_aim:clip");
        let head_aim_mask = hash_canonical_str("__backlot_corridor_head_aim");
        let (aim_additive, aim_weight, aim_overrides) = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    bone_mask,
                    additive,
                    weight,
                    overrides,
                } if *actor == h_targ
                    && *clip_hash == head_aim_clip_hash
                    && *bone_mask == head_aim_mask =>
                {
                    Some((*additive, *weight, overrides.clone()))
                }
                _ => None,
            })
            .expect("cooperative head/neck aim overrides must emit for target");
        let neck_tf = targ_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_NECK_1).then_some(tf))
            .unwrap();
        let q_neck_loc = aim_overrides
            .iter()
            .find(|o| o.bone_id == SKEL_NECK_1)
            .and_then(|o| o.local_rotation)
            .map(Quat::from_array)
            .unwrap();
        let q_head_loc = aim_overrides
            .iter()
            .find(|o| o.bone_id == SKEL_HEAD)
            .and_then(|o| o.local_rotation)
            .map(Quat::from_array)
            .unwrap();
        let q_sec_w = (neck_tf.rotation_quat() * q_neck_loc * neck_tf.rotation_quat().inverse()).normalize();
        let q_pri_w = (head_rot * q_head_loc * head_rot.inverse()).normalize();
        let q_coop_total = (q_sec_w * q_pri_w).normalize();
        let head_pos_aimed =
            neck_tf.position_vec3() + q_sec_w * (head_pos - neck_tf.position_vec3());
        let head_rot_aimed = (q_coop_total * head_rot).normalize();
        let aimed_axis_world = (head_rot_aimed * Vec3::Y).normalize();
        let proj_depth = (eff_target_world - head_pos_aimed).dot(aimed_axis_world);
        let axis_point = head_pos_aimed + aimed_axis_world * proj_depth;
        let radial_from_axis = (eff_target_world - axis_point).length();
        // `bottle_tip` entry_radius = 0.016, `mouth_entry` entry_radius = 0.040 -> max play = 0.012 m.
        assert!(
            radial_from_axis <= 0.0125 && (0.04..=0.09).contains(&proj_depth),
            "full hand yield must track exact Frame-1 aimed centerline within bounded radial play (<= 12 mm): got {eff_target_world:?}, axis_pt={axis_point:?}, radial={radial_from_axis:.4} m, depth={proj_depth:.4} m"
        );
        let probe_base_rot = (head_rot * euler_deg_to_quat([80.0, 0.0, 0.0])).normalize();
        let solved_probe_axis = ((target_rot * probe_base_rot.inverse()) * (probe_base_rot * Vec3::Y)).normalize();
        let residual_axis_deg = solved_probe_axis
            .dot(aimed_axis_world)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        assert!(
            residual_axis_deg < 0.25,
            "coaxial KinematicsTarget must align probe_axis_world to aimed corridor axis with zero deadzone, residual={residual_axis_deg:.3} deg"
        );
        assert!(aim_additive);
        assert!((aim_weight - 1.0).abs() < 1e-5);
        assert_eq!(aim_overrides.len(), 2);

        let neck_deg = aim_overrides
            .iter()
            .find(|o| o.bone_id == SKEL_NECK_1)
            .and_then(|o| o.local_rotation)
            .map(|q| Quat::from_array(q).angle_between(Quat::IDENTITY).to_degrees())
            .expect("SKEL_Neck_1 override present");
        let head_deg = aim_overrides
            .iter()
            .find(|o| o.bone_id == SKEL_HEAD)
            .and_then(|o| o.local_rotation)
            .map(|q| Quat::from_array(q).angle_between(Quat::IDENTITY).to_degrees())
            .expect("SKEL_Head override present");
        assert!(
            (head_deg - 11.2).abs() < 0.1,
            "expected SKEL_Head 70% of 16 deg = 11.2 deg, got {head_deg:.3}"
        );
        assert!(
            (neck_deg - 4.8).abs() < 0.1,
            "expected SKEL_Neck_1 30% of 16 deg = 4.8 deg, got {neck_deg:.3}"
        );
        assert!(head_deg + neck_deg <= 16.01);

        // Verify FK composition rotates target's head inward axis TOWARD probe_axis_world by ~16 deg!
        let probe_axis = (probe_base_rot * Vec3::Y).normalize();
        let before_angle_deg = corridor_inward
            .dot(probe_axis)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        let fk_after = solve_fk_world_bones_layered(
            targ_root,
            skel,
            &[(aim_overrides.as_slice(), true, aim_weight)],
        );
        let head_rot_after = fk_after
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf.rotation_quat()))
            .unwrap();
        let inward_after = (head_rot_after * Vec3::Y).normalize();
        let after_angle_deg = inward_after
            .dot(probe_axis)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        assert!(
            ((before_angle_deg - after_angle_deg) - 16.0).abs() < 0.2,
            "FK head+neck aim must close angular gap by 16 deg: before={before_angle_deg:.2}, after={after_angle_deg:.2}"
        );

        // 4. Moving probe outside capture funnel clears cooperative head aim cleanly (`weight == 0.0`).
        let mut far_init_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        for (id, tf) in &mut far_init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(
                    head_pos + head_rot * Vec3::new(0.0, -0.60, 0.0),
                    head_rot,
                );
            }
        }
        bridge.set_actor_bones(h_init, far_init_bones);
        bridge.capture_snapshot(2, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    bone_mask,
                    weight,
                    ..
                } if *actor == h_targ
                    && *clip_hash == head_aim_clip_hash
                    && *bone_mask == head_aim_mask
                    && *weight == 0.0
            )),
            "head aim layer must emit explicit weight=0.0 clear when probe leaves capture funnel"
        );
    }

    struct Stage2DummyCtx;
    impl ActorContextView for Stage2DummyCtx {
        fn tick(&self) -> backlot_bridge::TickId {
            1
        }
        fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
            Some(0.5)
        }
        fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> {
            None
        }
        fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool {
            false
        }
        fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
            0.5
        }
        fn evaluate_willingness(
            &self,
            _: EntityHandle,
            _: &[EntityHandle],
            _: &[InternedId],
        ) -> crate::WillingnessResult {
            crate::WillingnessResult {
                accepted: true,
                score: 1.0,
                reason_tag: 0,
            }
        }
    }

    #[test]
    fn held_prop_wider_than_its_authored_pose_is_reseated_once_and_its_tip_socket_follows() {
        use backlot_bridge::{AttachedPropSnapshot, GameBridge, MockBridge, StampedCommand};

        // The pose and tip socket are authored for a 22 mm bottle; the game spawns a 34 mm flask.
        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.seat"
name = "Seat"
version = "0.1.0"
[assets]
anim_dicts = ["a@b"]

[sockets.vial_tip]
kind = "point"
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
offset_local = [-0.1159, -0.1576, -0.0360]
rotation_deg = [0.0, 0.0, 165.0]
entry_radius_m = 0.010
compliance = 0.0

[sockets.mouth_entry]
kind = "corridor"
parent_bone = "SKEL_Head"
entry_radius_m = 0.020
min_depth_m = 0.0
max_depth_m = 0.08
compliance = 0.0

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "pour"
display_name = "Pour"
entry_node = "pour"
[[scenes.roles]]
slot = "initiator"
allow_pelvis_compensation = false
[[scenes.roles]]
slot = "receiver"
allow_pelvis_compensation = false
[[scenes.nodes]]
id = "pour"
duration_sec = 4.0
looping = true
  [[scenes.nodes.contact_anchors]]
  kind = "corridor_align"
  source_role = "initiator"
  source_bone = "vial_tip"
  target_role = "receiver"
  target_bone = "mouth_entry"
  max_cone_deg = 35.0
  min_depth_m = 0.0
  max_depth_m = 0.08
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.keyframes]]
  time_sec = 0.0
  kind = "prop_attach"
  role = "initiator"
  params = { prop = "p_bottlemedicine01x", bone = "SKEL_R_Hand", offset = [-0.0877, -0.0523, -0.0360], rot_deg = [90.0, -15.0, -180.0] }
"#,
        )
        .expect("parse seat manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_recv = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);
        // Bring the prop hand up to the receiver's mouth so the corridor drives it.
        let recv_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        let head_tf = recv_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .unwrap();
        let (head_pos, head_rot) = (head_tf.position_vec3(), head_tf.rotation_quat());
        let mut init_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(
                    head_pos + head_rot * Vec3::new(0.0, -0.125, 0.045),
                    (head_rot * Quat::from_rotation_z(std::f32::consts::PI)).normalize(),
                );
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
        bridge.set_actor_bones(h_recv, recv_bones);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("receiver".into(), h_recv);
        runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.seat:pour"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let prop_hash = hash_canonical_str("p_bottlemedicine01x");
        let authored = Vec3::new(-0.0877, -0.0523, -0.0360);
        let attach_offsets = |cmds: &[SceneCommand]| -> Vec<Vec3> {
            cmds.iter()
                .filter_map(|c| match c {
                    SceneCommand::AttachProp {
                        actor,
                        prop_model_hash,
                        bone_id,
                        offset_local,
                        rotation_local_euler_deg,
                        ..
                    } if *actor == h_init && *prop_model_hash == prop_hash => {
                        assert_eq!(*bone_id, SKEL_R_HAND);
                        assert_eq!(*rotation_local_euler_deg, [90.0, -15.0, -180.0]);
                        Some(Vec3::from_array(*offset_local))
                    }
                    _ => None,
                })
                .collect()
        };
        let tip_offset = |cmds: &[SceneCommand]| -> Option<Vec3> {
            cmds.iter().find_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    source_offset_local,
                    position_weight,
                    ..
                } if *actor == h_init
                    && *source_bone_id == SKEL_R_HAND
                    && *position_weight > 0.5 =>
                {
                    Some(Vec3::from_array(*source_offset_local))
                }
                _ => None,
            })
        };

        // Tick 1: the keyframe attaches at the authored pose; nothing is measured yet.
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        let first = attach_offsets(&cmds);
        assert_eq!(first.len(), 1, "one attach from the keyframe: {first:?}");
        assert!((first[0] - authored).length() < 1e-6);

        // Tick 2: the game reports the flask. The attachment moves out of the palm, once.
        let measured = AttachedPropSnapshot::from_min_max(
            h_init,
            prop_hash,
            backlot_bridge::bones::PH_R_HAND,
            [-0.034, -0.033, 0.0],
            [0.034, 0.033, 0.218],
        );
        bridge.capture_snapshot(2, &mut world);
        world.delta_sec = 1.0 / 60.0;
        world.attached_props.push(measured.clone());
        cmds.clear();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        let reseated = attach_offsets(&cmds);
        assert_eq!(reseated.len(), 1, "one corrected attach: {reseated:?}");
        let seat = reseated[0] - authored;
        assert_eq!((seat.x, seat.y), (0.0, 0.0), "the push is along the palm normal");
        assert!((-0.0145..=-0.0110).contains(&seat.z), "seat {seat:?}");
        // The authored tip socket sits on the prop, so it moves by the same amount.
        let authored_tip = Vec3::new(-0.1159, -0.1576, -0.0360);
        let tip = tip_offset(&cmds).expect("corridor effector for the prop hand");
        assert!((tip - authored_tip - seat).length() < 1e-5, "tip {tip:?}");

        // Tick 3: same measurement, nothing more to send.
        bridge.capture_snapshot(3, &mut world);
        world.delta_sec = 1.0 / 60.0;
        world.attached_props.push(measured);
        cmds.clear();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        assert!(attach_offsets(&cmds).is_empty());
        let tip = tip_offset(&cmds).expect("corridor effector for the prop hand");
        assert!((tip - authored_tip - seat).length() < 1e-5, "tip stays seated: {tip:?}");

        // A prop the pose was authored for is left where the pack put it.
        bridge.capture_snapshot(4, &mut world);
        world.delta_sec = 1.0 / 60.0;
        world.attached_props.push(AttachedPropSnapshot::from_min_max(
            h_init,
            prop_hash,
            backlot_bridge::bones::PH_R_HAND,
            [-0.012, -0.012, 0.0],
            [0.012, 0.012, 0.218],
        ));
        cmds.clear();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        assert!(attach_offsets(&cmds).is_empty());
        let tip = tip_offset(&cmds).expect("corridor effector for the prop hand");
        assert!((tip - authored_tip).length() < 1e-5, "unseated tip {tip:?}");
    }

    #[test]
    fn single_source_prop_attach_emits_centroid_matching_six_dof_tip_offset() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.singlesrc"
name = "Single Source Prop Centroid"
version = "0.1.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
[sockets.tonic_vial_tip]
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
align_mode = "align_normal"
prop_model = "p_bottlemedicine01x"
prop_dimensions_m = [0.068, 0.066, 0.218]
prop_pivot_local_m = [0.0, 0.001, 0.109]
grip_station_fraction = 0.42
kind = "point"
entry_radius_m = 0.012
segment_radii_m = [0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012]
compliance = 0.0
[sockets.mouth_entry]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
offset_local = [0.0, -0.1106, 0.0357]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.065
[[scenes]]
id = "feed"
display_name = "Feed"
entry_node = "loop"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "receiver"
[[scenes.nodes]]
id = "loop"
duration_sec = 4.0
looping = true
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "receiver"
  kind = "corridor_align"
  source_bone = "tonic_vial_tip"
  target_bone = "mouth_entry"
  max_cone_deg = 38.0
  min_depth_m = 0.0
  max_depth_m = 0.065
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.keyframes]]
  time_sec = 0.0
  kind = "prop_attach"
  role = "initiator"
  params = { prop = "p_bottlemedicine01x", bone = "SKEL_R_Hand" }
"#,
        )
        .expect("parse single source manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_recv = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);
        let recv_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        let head_tf = recv_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .unwrap();
        let (head_pos, head_rot) = (head_tf.position_vec3(), head_tf.rotation_quat());
        let mut init_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(
                    head_pos + head_rot * Vec3::new(0.0, -0.125, 0.045),
                    (head_rot * Quat::from_rotation_z(std::f32::consts::PI)).normalize(),
                );
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
        bridge.set_actor_bones(h_recv, recv_bones);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("receiver".into(), h_recv);
        runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.singlesrc:feed"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);

        let prop_hash = hash_canonical_str("p_bottlemedicine01x");
        let (centroid_off, rot_deg) = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::AttachProp {
                    actor,
                    prop_model_hash,
                    offset_local,
                    rotation_local_euler_deg,
                    ..
                } if *actor == h_init && *prop_model_hash == prop_hash => {
                    Some((Vec3::from_array(*offset_local), *rotation_local_euler_deg))
                }
                _ => None,
            })
            .expect("single-source AttachProp emitted");
        let tip_off = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    source_offset_local,
                    position_weight,
                    ..
                } if *actor == h_init
                    && *source_bone_id == SKEL_R_HAND
                    && *position_weight > 0.5 =>
                {
                    Some(Vec3::from_array(*source_offset_local))
                }
                _ => None,
            })
            .expect("SetSixDofEffector emitted");

        assert!(
            centroid_off.x < 0.0,
            "Right-hand canonical PH_R_Hand centroid must have negative X (thumb/palm -X in z_up_rh), got {centroid_off:?}"
        );
        let rot_q = euler_deg_to_quat(rot_deg);
        let reconstructed_tip = centroid_off + rot_q * Vec3::new(0.0, 0.0, 0.5 * 0.218);
        assert!(
            (reconstructed_tip - tip_off).length() < 1e-4,
            "AttachProp centroid ({centroid_off:?}) + half-length must match 6-DoF tip ({tip_off:?}), got {reconstructed_tip:?}"
        );
    }

    #[test]
    fn stage2_landmark_corridor_grasp_facial_and_role_scoped_springs_behave_cleanly() {
        use backlot_bridge::{AttachedPropSnapshot, GameBridge, MockBridge, StampedCommand};

        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.stage2-oral"
name = "Stage2 Oral Care"
version = "0.1.0"
[assets]
anim_dicts = ["a@b"]

[sockets.tonic_hand]
kind = "point"
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
entry_radius_m = 0.022
compliance = 0.0

[sockets.mouth_entry]
kind = "corridor"
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
entry_radius_m = 0.020
min_depth_m = 0.0
max_depth_m = 0.08
compliance = 0.0

[[spring_bones]]
id = "jaw_soft_tissue"
bone = "@role:face.jaw"
target_role = "receiver"
freq_hz = 5.0
damping = 0.36
response = 0.45

[[spring_bones]]
id = "cheek_l_soft_tissue"
bone = "@role:face.cheek_l"
freq_hz = 5.0
damping = 0.36
response = 0.45

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "oral_care"
display_name = "Oral Care"
entry_node = "pour"
[[scenes.roles]]
slot = "initiator"
allow_pelvis_compensation = false
[[scenes.roles]]
slot = "receiver"
allow_pelvis_compensation = false
[[scenes.nodes]]
id = "pour"
duration_sec = 4.0
looping = true
  [[scenes.nodes.contact_anchors]]
  kind = "corridor_align"
  source_role = "initiator"
  source_bone = "tonic_hand"
  target_role = "receiver"
  target_bone = "mouth_entry"
  max_cone_deg = 35.0
  min_depth_m = 0.0
  max_depth_m = 0.08
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse stage2 manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_recv = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);

        let mut recv_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        let head_tf = recv_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .unwrap();
        let head_pos = head_tf.position_vec3();
        let head_rot = head_tf.rotation_quat();
        let lip_u = head_pos + head_rot * Vec3::new(0.0, -0.095, 0.015);
        let lip_l = head_pos + head_rot * Vec3::new(0.0, -0.092, -0.005);
        let live_mouth = 0.5 * (lip_u + lip_l);
        recv_bones.push((resolve_bone_id("@role:face.lip_upper"), TransformPod::from_glam(lip_u, head_rot)));
        recv_bones.push((resolve_bone_id("@role:face.lip_lower"), TransformPod::from_glam(lip_l, head_rot)));
        recv_bones.push((
            resolve_bone_id("@role:face.lip_corner_l"),
            TransformPod::from_glam(live_mouth + head_rot * Vec3::new(0.025, 0.004, 0.0), head_rot),
        ));
        recv_bones.push((
            resolve_bone_id("@role:face.lip_corner_r"),
            TransformPod::from_glam(live_mouth + head_rot * Vec3::new(-0.025, 0.004, 0.0), head_rot),
        ));
        recv_bones.push((
            resolve_bone_id("@role:face.nose_tip"),
            TransformPod::from_glam(head_pos + head_rot * Vec3::new(0.0, -0.115, 0.045), head_rot),
        ));

        let mut init_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(
                    live_mouth + head_rot * Vec3::new(0.0, -0.03, 0.04),
                    (head_rot * Quat::from_rotation_z(std::f32::consts::PI)).normalize(),
                );
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
        bridge.set_actor_bones(h_recv, recv_bones);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("receiver".into(), h_recv);
        let _sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.stage2-oral:oral_care"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        world.attached_props.push(AttachedPropSnapshot::from_min_max(
            h_init,
            hash_canonical_str("p_bottlemedicine01x"),
            backlot_bridge::bones::PH_R_HAND,
            [-0.022, -0.022, -0.015],
            [0.022, 0.022, 0.145],
        ));

        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);

        // 1. Grasp synthesizer emits >= 10 active curled fingers for the initiator.
        let grasp_clip = hash_canonical_str("__backlot_grasp_fingers:clip");
        let grasp_mask = hash_canonical_str("__backlot_grasp_fingers");
        let finger_overrides = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    bone_mask,
                    overrides,
                    ..
                } if *actor == h_init && *clip_hash == grasp_clip && *bone_mask == grasp_mask => {
                    Some(overrides.clone())
                }
                _ => None,
            })
            .expect("synthesized grasp finger layer must emit for initiator");
        assert!(
            finger_overrides.len() >= 10,
            "expected >= 10 synthesized finger overrides, got {}",
            finger_overrides.len()
        );

        // 2. Landmark-anchored SetSixDofEffector uses live mouth_center (< 15 mm from lip midpoint)
        //    AND adopts synthesized prop tip offset in hand space!
        let (eff_offset, eff_target) = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    source_offset_local,
                    target_world,
                    position_weight,
                    ..
                } if *actor == h_init
                    && *source_bone_id == SKEL_R_HAND
                    && *position_weight > 0.5 =>
                {
                    Some((Vec3::from_array(*source_offset_local), Vec3::from_array(*target_world)))
                }
                _ => None,
            })
            .expect("SetSixDofEffector must emit for calibrated prop hand");
        assert!(
            eff_offset.length() > 0.04,
            "synthesized prop_tip_offset_in_hand_m should be adopted: {eff_offset:?}"
        );
        let to_target = eff_target - live_mouth;
        let inward = (head_rot * Vec3::Y).normalize();
        let axial_m = to_target.dot(inward);
        let radial_mm = (to_target - inward * axial_m).length() * 1000.0;
        assert!(
            radial_mm < 10.0 && (-0.005..=0.085).contains(&axial_m),
            "corridor target must lie cleanly along live mouth_center centerline (radial={radial_mm:.2} mm, axial={axial_m:.4} m)"
        );

        // 3. Anatomical facial solver emits strictly on receiver with local_scale == None (never initiator).
        let face_clip = hash_canonical_str("__backlot_anatomical_facial:clip");
        let face_mask = hash_canonical_str("__backlot_anatomical_facial");
        assert!(!cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                ..
            } if *actor == h_init && *clip_hash == face_clip && *bone_mask == face_mask
        )));
        let face_overrides = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    bone_mask,
                    overrides,
                    ..
                } if *actor == h_recv && *clip_hash == face_clip && *bone_mask == face_mask => {
                    Some(overrides.clone())
                }
                _ => None,
            })
            .expect("anatomical facial layer must emit for receiver");
        assert!(face_overrides.iter().all(|o| o.local_scale.is_none()));

        // 4. Tier 2 facial deform fields registered strictly for receiver (not initiator).
        let recv_slot = runner
            .active_deform_buffer()
            .actors
            .iter()
            .find(|e| e.actor_id == h_recv)
            .expect("receiver registered in active_deform_buffer");
        assert!(recv_slot.primitive_count >= 1);
        assert!(
            runner
                .active_deform_buffer()
                .actors
                .iter()
                .all(|e| e.actor_id != h_init),
            "initiator must not receive receiver facial DeformFieldPod primitives"
        );

        // 5. Neither target_role="receiver" nor unscoped facial springs bleed onto initiator!
        let spring_clip = hash_canonical_str("__backlot_spring_bones:clip");
        let spring_mask = hash_canonical_str("__backlot_spring_bones");
        let init_springs = cmds.iter().find_map(|c| match c {
            SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                overrides,
                ..
            } if *actor == h_init && *clip_hash == spring_clip && *bone_mask == spring_mask => {
                Some(overrides.clone())
            }
            _ => None,
        });
        let face_jaw_id = resolve_bone_id("@role:face.jaw");
        let face_cheek_id = resolve_bone_id("@role:face.cheek_l");
        if let Some(ovs) = init_springs {
            assert!(
                ovs.iter()
                    .all(|o| o.bone_id != face_jaw_id && o.bone_id != face_cheek_id),
                "facial spring_bones leaked onto initiator: {ovs:?}"
            );
        }
    }

    #[test]
    fn stage2_world_perception_adapts_paired_staging_around_obstacles_and_kneeling_slope() {
        use backlot_bridge::mock::MockObstacle;
        use backlot_bridge::perception::{ObstacleKind, WorldObstacle};
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.stage2-world"
name = "Stage2 World Adaptation"
version = "0.1.0"
[assets]
anim_dicts = ["a@b"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "kneel_adapt"
display_name = "Kneel Adapt"
entry_node = "hold"
[scenes.approach]
pair_align_facing = true
pair_separation_m = 0.70
warp_duration_sec = 0.40
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 3.0
looping = true
posture_in = "kneeling"
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "a@b"
  anim_clip = "d"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse stage2 world manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        bridge.set_terrain_slope_deg(12.0);
        // Place a solid wall directly along default `-Y` partner B slot `(0, -0.75, 0)` so
        // `solve_obstacle_free_paired_staging` must rotate/offset away from it.
        bridge.set_mock_obstacles(vec![MockObstacle::new(
            ObstacleKind::Wall,
            [0.0, -0.75, 0.75],
            [0.45, 0.30, 1.25],
        )
        .with_entity(EntityHandle::new(9001, 1))]);
        let skel = SkeletonMetrics::preset_average();
        let h_a = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_b = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, -0.70, 0.0), Quat::IDENTITY),
            skel,
            false,
        );

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        assert!(
            world
                .world_perception
                .obstacles
                .iter()
                .any(|o| matches!(o.kind, ObstacleKind::Wall)),
            "MockBridge must populate wall obstacle in world_perception"
        );

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_a);
        roles.insert("target".into(), h_b);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.stage2-world:kneel_adapt"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        // Advance `PairAlignBlend` to completion and inspect final actor root placement clear of wall.
        let mut cmds = Vec::new();
        for tick in 1..=35 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
            let stamped_step: Vec<_> = cmds
                .iter()
                .cloned()
                .map(|command| StampedCommand {
                    issued_tick: tick,
                    command,
                })
                .collect();
            bridge.execute_commands(tick, &stamped_step);
        }

        bridge.capture_snapshot(36, &mut world);
        let wall: &WorldObstacle = world
            .world_perception
            .obstacles
            .iter()
            .find(|o| matches!(o.kind, ObstacleKind::Wall))
            .unwrap();
        let actor_b = world.actors.iter().find(|a| a.handle == h_b).unwrap();
        let b_pos = actor_b.root.position_vec3();
        let inside_wall = (b_pos.x - wall.center_world[0]).abs() < wall.half_extents[0] + 0.10
            && (b_pos.y - wall.center_world[1]).abs() < wall.half_extents[1] + 0.10;
        assert!(
            !inside_wall,
            "PairAlignBlend must stage partner B clear of perceived wall AABB: b_pos={b_pos:?}, center={:?}, he={:?}, scene={sid}",
            wall.center_world,
            wall.half_extents
        );
    }

    #[test]
    fn epic18_stage2_custom_landmark_pelvic_soft_tissue_and_elliptical_deform_buffer() {
        use backlot_bridge::{AnatomyIdentityKey, GameBridge, MockBridge, StampedCommand};
        use crate::body_profile::parse_body_profile_toml;
        use crate::deform_field::{DeformPrimitiveKind, DEFORM_FLAG_ANISOTROPIC_ELLIPSE};

        let profile_toml = r#"
[body]
id = "acme.pelvic-custom"
name = "Pelvic Custom Body"
version = "1.0.0"

[match]
ped_model_hashes = [2]

[aux_bones]
"@role:aux.labia_l" = "AUX_Labia_L"
"@role:aux.labia_r" = "AUX_Labia_R"

[custom_landmarks."pelvis.custom_entry"]
parent_bone = "SKEL_Pelvis"
offset_local_m = [0.0, -0.055, -0.035]
forward_local = [0.0, -1.0, 0.0]
up_local = [0.0, 0.0, 1.0]
default_opening_radii_m = [0.012, 0.026]

[soft_tissue_profiles.pelvic_tight]
preset = "pelvic_vaginal"
entry_radii_m = [0.012, 0.026]
yield_threshold = 0.05
compliance = 0.78
"#;
        let profile_spec = parse_body_profile_toml(profile_toml).expect("parse body profile");
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.e18-pelvic"
name = "Epic 18 Pelvic"
version = "1.0.0"
[assets]

[sockets.probe_hand]
kind = "point"
parent_bone = "SKEL_R_Hand"
entry_radius_m = 0.022
compliance = 0.0

[sockets.pelvic_entry]
kind = "corridor"
parent_bone = "SKEL_Pelvis"
anchor_landmark = "pelvis.custom_entry"
entry_radius_m = 0.018
entry_radius_x_m = 0.012
entry_radius_z_m = 0.026
funnel_depth_m = 0.07
funnel_flare_ratio = 2.2
keep_out_normal_local = [0.0, 0.0, -1.0]
keep_out_clearance_m = 0.015
entry_yield_threshold = 0.05
min_depth_m = 0.0
max_depth_m = 0.14
soft_tissue_profile = "pelvic_tight"
compliance = 0.0

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "pelvic_check"
display_name = "Pelvic Check"
entry_node = "engage"
[scenes.approach]
capture_radius_m = 2.5
[[scenes.roles]]
slot = "initiator"
allow_pelvis_compensation = false
[[scenes.roles]]
slot = "receiver"
allow_pelvis_compensation = false
[[scenes.nodes]]
id = "engage"
duration_sec = 4.0
looping = true
  [[scenes.nodes.contact_anchors]]
  kind = "corridor_align"
  source_role = "initiator"
  source_bone = "probe_hand"
  target_role = "receiver"
  target_bone = "pelvic_entry"
  max_cone_deg = 45.0
  min_depth_m = 0.0
  max_depth_m = 0.14
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse pelvic manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        runner.body_profiles.register_author_profile(profile_spec);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_recv = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, -0.45, 0.0), Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
            false,
        );
        bridge.set_actor_anatomy_key(
            h_recv,
            AnatomyIdentityKey {
                ped_model_hash: 2,
                ..Default::default()
            },
        );

        let mut recv_bones = default_biped_bones(
            TransformPod::from_glam(Vec3::new(0.0, -0.45, 0.0), Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
        );
        let pel_tf = recv_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_PELVIS).then_some(tf))
            .unwrap();
        let pel_pos = pel_tf.position_vec3();
        let pel_rot = pel_tf.rotation_quat();
        recv_bones.push((
            resolve_bone_id("AUX_Labia_L"),
            TransformPod::from_glam(pel_pos + pel_rot * Vec3::new(0.012, -0.055, -0.035), pel_rot),
        ));
        recv_bones.push((
            resolve_bone_id("AUX_Labia_R"),
            TransformPod::from_glam(pel_pos + pel_rot * Vec3::new(-0.012, -0.055, -0.035), pel_rot),
        ));

        let landmark_pos = pel_pos + pel_rot * Vec3::new(0.0, -0.055, -0.035);
        let mut init_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(
                    landmark_pos + pel_rot * Vec3::new(0.0, 0.03, 0.0),
                    Quat::from_rotation_z(std::f32::consts::PI),
                );
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
        bridge.set_actor_bones(h_recv, recv_bones);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("receiver".into(), h_recv);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.e18-pelvic:pelvic_check"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let init_stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_stamped);

        let mut world = WorldSnapshot::with_capacity(2, 96, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        let _ = sid;

        let soft_cmd = cmds.iter().find_map(|c| match c {
            SceneCommand::ApplyBonePoseOverrides {
                actor,
                bone_mask,
                overrides,
                ..
            } if *actor == h_recv && *bone_mask == hash_canonical_str("__backlot_anatomical_soft_tissue") => {
                Some(overrides)
            }
            _ => None,
        });
        let soft_overrides = soft_cmd.expect("must emit generalized soft-tissue bone overrides");
        assert!(
            soft_overrides.iter().all(|o| o.local_scale.is_none()),
            "soft-tissue overrides must strictly enforce local_scale: None"
        );
        let labia_l = resolve_bone_id("AUX_Labia_L");
        let labia_r = resolve_bone_id("AUX_Labia_R");
        assert!(
            soft_overrides.iter().any(|o| o.bone_id == labia_l)
                && soft_overrides.iter().any(|o| o.bone_id == labia_r),
            "expected AUX_Labia_L/R overrides, got {soft_overrides:?}"
        );

        let prims = runner.active_deform_buffer().primitives_for_actor(h_recv);
        assert!(
            prims.iter().any(|p| {
                p.primitive_kind() == DeformPrimitiveKind::RadialStretch
                    && (p.flags & DEFORM_FLAG_ANISOTROPIC_ELLIPSE) != 0
            }),
            "expected anisotropic elliptical RadialStretch primitive in active_deform_buffer"
        );
    }

    #[test]
    fn epic18_stage2_hand_body_wrap_contact_synth_emits_fingers_surface_indent_and_micro_life() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};
        use crate::deform_field::DeformPrimitiveKind;

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.e18-contact"
name = "Epic 18 Contact"
version = "1.0.0"
[assets]

[sockets.chest_wrap]
kind = "surface_patch"
parent_bone = "SKEL_Spine3"
proxy_part = "chest"
offset_local = [0.0, -0.14, 0.02]
contact_archetype = "hand_body_wrap"
max_squish_mm = 10.0

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "touch_chest"
display_name = "Touch Chest"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 2.5
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "receiver"
[[scenes.nodes]]
id = "hold"
duration_sec = 4.0
looping = true
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "receiver"
  target_bone = "chest_wrap"
  weight_curve = [[0.0, 1.0], [4.0, 1.0]]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse contact manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_recv = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, -0.55, 0.0), Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
            false,
        );

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("receiver".into(), h_recv);
        let _sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.e18-contact:touch_chest"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let init_stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_stamped);

        let mut world = WorldSnapshot::with_capacity(2, 96, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);

        let finger_cmds = cmds.iter().find_map(|c| match c {
            SceneCommand::ApplyBonePoseOverrides {
                actor,
                bone_mask,
                overrides,
                ..
            } if *actor == h_init && *bone_mask == hash_canonical_str("__backlot_contact_synth") => {
                Some(overrides)
            }
            _ => None,
        });
        let overrides = finger_cmds.unwrap_or_else(|| panic!("must emit contact_synth finger overrides; cmds={cmds:?}"));
        assert!(overrides.len() >= 10, "expected >= 10 curled finger phalanges");
        assert!(overrides.iter().all(|o| o.local_scale.is_none()));

        let prims = runner.active_deform_buffer().primitives_for_actor(h_recv);
        assert!(
            prims.iter().any(|p| p.primitive_kind() == DeformPrimitiveKind::Indent),
            "expected live SurfaceIndent DeformPrimitiveKind::Indent from HandBodyWrap"
        );

        // Live micro_life must also drive eye gaze + spine breathing in `__backlot_micro_life`.
        let micro_mask = hash_canonical_str("__backlot_micro_life");
        let micro_cmds = cmds.iter().find_map(|c| match c {
            SceneCommand::ApplyBonePoseOverrides {
                actor,
                bone_mask,
                overrides,
                ..
            } if *actor == h_init && *bone_mask == micro_mask => Some(overrides),
            _ => None,
        });
        let micro_ovs = micro_cmds.expect("micro_life must emit breathing + gaze overrides");
        let l_eye = resolve_bone_id("FACIAL_L_Eye");
        assert!(
            micro_ovs.iter().any(|o| o.bone_id == l_eye)
                && micro_ovs.iter().any(|o| o.bone_id == SKEL_SPINE1)
                && micro_ovs.iter().any(|o| o.bone_id == SKEL_NECK_1),
            "expected live GazeArbiter + FullChainBreathingState overrides, got {micro_ovs:?}"
        );
    }

    #[test]
    fn epic18_stage2_pelvis_height_normalized_bclip_and_affordance_staging() {
        use backlot_bridge::perception::PerceivedAffordance;
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};
        use crate::bclip::{Bclip, BclipHeader, BclipTrack, BCLIP_VERSION};

        // 1. Height-normalized SKEL_Pelvis translation scaling via BclipHeader::reserved.
        let mut hdr = BclipHeader {
            version: BCLIP_VERSION,
            flags: BclipFlags::LOOPING,
            fps: 30,
            bone_count: 1,
            frame_count: 2,
            marker_count: 0,
            reserved: 0,
            duration_ms: 1000,
            clip_id_hash: 42,
        };
        assert_eq!(hdr.source_pelvis_height_mm(), None);
        hdr.set_source_pelvis_height_mm(900);
        assert_eq!(hdr.source_pelvis_height_mm(), Some(900));

        let mut clip = Bclip {
            header: hdr,
            tracks: vec![BclipTrack {
                bone_id: SKEL_PELVIS,
                translations: Some(vec![[0.0, 0.0, 0.50], [0.0, 0.0, 0.50]]),
                rotations: Some(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]]),
            }],
            root_motion: None,
            markers: Vec::new(),
        };
        let bytes = clip.to_bytes();
        let decoded = Bclip::from_bytes(&bytes).expect("decode bclip");
        assert_eq!(decoded.header.source_pelvis_height_mm(), Some(900));

        let mut lib = BclipLibrary::new();
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.e18-bclip"
name = "Epic 18 Bclip & Affordance"
version = "1.0.0"
[assets]

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]

[[scenes]]
id = "wall_lean"
display_name = "Wall Lean"
entry_node = "idle"
allowed_anchors = ["wall"]
[scenes.approach]
capture_radius_m = 2.5
pair_align_facing = true
warp_duration_sec = 0.30
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "receiver"
[[scenes.nodes]]
id = "idle"
duration_sec = 2.0
looping = true
inertialize_half_life_sec = 0.0
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/tall_scale.bclip"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse wall manifest");
        lib.insert_for_pack("acme.e18-bclip", "clips/tall_scale.bclip", Arc::new(decoded));

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);

        let mut tall_skel = SkeletonMetrics::preset_average();
        tall_skel.pelvis_height_mm = 1080; // 1.20x of 900 mm!
        tall_skel.recompute_hash();
        let avg_skel = SkeletonMetrics::preset_average();

        let h_a = bridge.spawn_actor(1, TransformPod::IDENTITY, tall_skel, false);
        let h_b = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, -0.9, 0.0), Quat::IDENTITY),
            avg_skel,
            false,
        );
        // Perceived wall affordance at X=1.2, normal (-1, 0, 0) (facing back toward origin).
        bridge.set_mock_affordances(vec![PerceivedAffordance {
            id: 501,
            kind: "wall".into(),
            edge_world: [1.20, 0.0, 2.2],
            normal: [-1.0, 0.0, 0.0],
            span_m: 2.5,
            height_above_ground_m: 2.2,
            free_depth_m: 1.5,
            parent_entity: None,
        }]);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_a);
        roles.insert("receiver".into(), h_b);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.e18-bclip:wall_lean"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let init_stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_stamped);

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        let mut cmds = Vec::new();
        runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&lib), &mut cmds);

        // Advance `PairAlignBlend` and inertializer to steady state (~0.45s).
        for tick in 2..=30 {
            let stamped: Vec<_> = cmds
                .iter()
                .cloned()
                .map(|command| StampedCommand {
                    issued_tick: tick - 1,
                    command,
                })
                .collect();
            bridge.execute_commands(tick - 1, &stamped);
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            cmds.clear();
            runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&lib), &mut cmds);
        }

        // Tall ped pelvis translation must settle to exact 1080/900 = 1.2x (0.50 -> 0.60 m)!
        let bclip_pelvis_z = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides { actor, overrides, .. } if *actor == h_a => {
                    overrides
                        .iter()
                        .find(|o| o.bone_id == SKEL_PELVIS)
                        .and_then(|o| o.local_translation)
                        .map(|t| t[2])
                }
                _ => None,
            })
            .expect("expected scaled SKEL_Pelvis translation");
        assert!(
            (bclip_pelvis_z - 0.60).abs() < 0.005,
            "expected 1.2x scaled pelvis Z = 0.60 m, got {bclip_pelvis_z}"
        );

        let stamped: Vec<_> = cmds
            .iter()
            .cloned()
            .map(|command| StampedCommand {
                issued_tick: 30,
                command,
            })
            .collect();
        bridge.execute_commands(30, &stamped);
        bridge.capture_snapshot(31, &mut world);
        let a_pos = world.actors.iter().find(|a| a.handle == h_a).unwrap().root.position;
        assert!(
            a_pos[0] > 0.40,
            "expected wall affordance auto-staging to snap actor A near x≈0.82, got {a_pos:?} (sid={sid})"
        );
        // Keep `clip` variable cleanly referenced for 0-reserved fallback check too.
        clip.header.set_source_pelvis_height_mm(0);
        assert_eq!(clip.header.source_pelvis_height_mm(), None);
    }

    #[test]
    fn limb_pre_entry_axial_reach_assist_bridges_setback_without_withdrawal_latch() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.stage2-axial-assist"
name = "Axial Reach Assist Test"
version = "0.1.0"
[assets]
anim_dicts = ["a@b"]

[sockets.vial_tip]
kind = "point"
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.12, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
entry_radius_m = 0.012
compliance = 0.0

[sockets.mouth_entry]
kind = "corridor"
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.065
compliance = 0.0

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "feed"
display_name = "Feed"
entry_node = "loop_feed"
[scenes.approach]
capture_radius_m = 2.0
warp_duration_sec = 0.0
[[scenes.roles]]
slot = "initiator"
allow_pelvis_compensation = false
[[scenes.roles]]
slot = "receiver"
allow_pelvis_compensation = false
[[scenes.nodes]]
id = "loop_feed"
duration_sec = 4.0
looping = true
  [[scenes.nodes.contact_anchors]]
  kind = "corridor_align"
  source_role = "initiator"
  source_bone = "vial_tip"
  target_role = "receiver"
  target_bone = "mouth_entry"
  max_cone_deg = 38.0
  min_depth_m = 0.0
  max_depth_m = 0.065
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse axial assist manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);

        let mut init_skel = SkeletonMetrics::preset_average();
        init_skel.chest_depth_mm = 310;
        init_skel.arm_span_mm = 1900;
        init_skel.shoulder_width_mm = 400;
        let recv_skel = SkeletonMetrics::preset_average();

        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            init_skel,
            false,
        );
        let h_recv = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, 0.65, 0.05), Quat::IDENTITY),
            recv_skel,
            false,
        );

        let mut recv_bones = default_biped_bones(
            TransformPod::from_glam(Vec3::new(0.0, 0.65, 0.05), Quat::IDENTITY),
            recv_skel,
        );
        let head_tf = recv_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .unwrap();
        let head_pos = head_tf.position_vec3();
        let head_rot = head_tf.rotation_quat();
        let mouth_center = head_pos + head_rot * Vec3::new(0.0, -0.09, 0.0);
        let lip_u = mouth_center + Vec3::new(0.0, 0.0, 0.01);
        let lip_l = mouth_center + Vec3::new(0.0, 0.0, -0.01);
        for (bid, pos) in [
            ("@role:face.lip_upper", lip_u),
            ("@role:face.lip_lower", lip_l),
            (
                "@role:face.lip_corner_l",
                mouth_center + Vec3::new(0.025, 0.004, 0.0),
            ),
            (
                "@role:face.lip_corner_r",
                mouth_center + Vec3::new(-0.025, 0.004, 0.0),
            ),
            (
                "@role:face.jaw",
                mouth_center + Vec3::new(0.0, 0.02, -0.03),
            ),
            (
                "@role:face.tongue",
                mouth_center + Vec3::new(0.0, 0.02, -0.005),
            ),
        ] {
            recv_bones.push((resolve_bone_id(bid), TransformPod::from_glam(pos, head_rot)));
        }
        bridge.set_actor_bones(h_recv, recv_bones);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("receiver".into(), h_recv);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.stage2-axial-assist:feed"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let base_init_bones = default_biped_bones(
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            init_skel,
        );
        let tip_off = Vec3::new(0.0, 0.12, 0.0);
        let mut live_tip = mouth_center + Vec3::new(0.0, -0.28, 0.0);
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);

        let mut step_live_tick = |tick: u64, raw_depth_m: f32, cur_live_tip: &mut Vec3| {
            let raw_tip = mouth_center + Vec3::new(0.0, raw_depth_m, 0.0);
            let mut ib = base_init_bones.clone();
            let shoulder_pos = mouth_center + Vec3::new(0.16, -0.46, 0.0);
            for (id, tf) in &mut ib {
                if *id == SKEL_R_UPPER_ARM {
                    *tf = TransformPod::from_glam(shoulder_pos, Quat::IDENTITY);
                } else if *id == SKEL_R_HAND {
                    *tf = TransformPod::from_glam(*cur_live_tip - tip_off, Quat::IDENTITY);
                }
            }
            bridge.set_actor_bones(h_init, ib);
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            let pre_start = world.pre_ik_bones.len() as u32;
            let mut pre_ib = base_init_bones.clone();
            for (id, tf) in &mut pre_ib {
                if *id == SKEL_R_UPPER_ARM {
                    *tf = TransformPod::from_glam(shoulder_pos, Quat::IDENTITY);
                } else if *id == SKEL_R_HAND {
                    *tf = TransformPod::from_glam(raw_tip - tip_off, Quat::IDENTITY);
                }
            }
            let pre_len = pre_ib.len() as u16;
            world.pre_ik_bones.extend(pre_ib);
            for actor in &mut world.actors {
                if actor.handle == h_init {
                    actor
                        .flags
                        .insert(backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE);
                    actor.pre_ik_bone_slice = (pre_start, pre_len);
                }
            }
            let mut cmds = Vec::new();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
            let eff = cmds.iter().rev().find_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    target_world,
                    position_weight,
                    ..
                } if *actor == h_init && *source_bone_id == SKEL_R_HAND => {
                    Some((Vec3::from_array(*target_world), *position_weight))
                }
                _ => None,
            });
            *cur_live_tip = match eff {
                Some((tw, pw)) if pw > 1e-4 => raw_tip.lerp(tw, pw.clamp(0.0, 1.0)),
                _ => raw_tip,
            };
            let entry_contact = runner
                .corridor_telemetry(sid, "mouth_entry")
                .is_some_and(|t| t.entry_contact);
            (cmds, eff, entry_contact)
        };

        // 1. Withdrawn (-0.28 m): zero suction / effector emission.
        for t in 1..=5 {
            let (cmds, eff, _) = step_live_tick(t, -0.28, &mut live_tip);
            assert!(
                !eff.is_some_and(|(_, pw)| pw > 1e-4),
                "withdrawn probe at -0.28 m must not pull into corridor: {eff:?}"
            );
            assert!(
                (live_tip.y - (mouth_center.y - 0.28)).abs() < 1e-4,
                "live tip should remain withdrawn, cmds={}",
                cmds.len()
            );
        }

        // 2. Approach (-0.075 -> 0.005 m): C^1 Hermite lead-in converges cleanly onto corridor
        //    entry with zero axial suction offset and active facial response.
        live_tip = mouth_center + Vec3::new(0.0, -0.075, 0.0);
        let mut last_cmds = Vec::new();
        for t in 6..=35 {
            let u = (t - 5) as f32 / 30.0;
            let raw_d = -0.075 + 0.080 * u;
            let (cmds, _, _) = step_live_tick(t, raw_d, &mut live_tip);
            last_cmds = cmds;
        }
        let converged_depth = live_tip.y - mouth_center.y;
        let radial_mm = (live_tip.x - mouth_center.x).hypot(live_tip.z - mouth_center.z) * 1000.0;
        assert!(
            (-0.002..=0.030).contains(&converged_depth),
            "expected Hermite lead-in convergence at C(0) without suction over-shoot, got {converged_depth:.4} m"
        );
        assert!(
            radial_mm < 5.0,
            "expected radial centering < 5 mm, got {radial_mm:.2} mm"
        );
        let face_clip = hash_canonical_str("__backlot_anatomical_facial:clip");
        assert!(
            last_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, overrides, .. }
                    if *actor == h_recv && *clip_hash == face_clip && !overrides.is_empty()
            )),
            "expected anatomical facial overrides on receiver during assisted contact"
        );

        // 3. Withdrawal (-0.075 -> -0.28 m over 35 ticks): cleanly withdraws without latching.
        let mut prev_eff_active = true;
        for step in 1..=35 {
            let u = step as f32 / 35.0;
            let raw_d = -0.075 + (-0.28 - (-0.075)) * u;
            let (_cmds, eff, _) = step_live_tick(35 + step, raw_d, &mut live_tip);
            prev_eff_active = eff.is_some_and(|(_, pw)| pw > 1e-4);
        }
        let withdrawn_depth = live_tip.y - mouth_center.y;
        assert!(
            withdrawn_depth < -0.18 && !prev_eff_active,
            "expected clean non-latching withdrawal (< -0.18 m, no active effector), got depth={withdrawn_depth:.4} m active={prev_eff_active}"
        );

        // 4. Already-reaching NPC (+0.035 m raw depth): zero extra axial assist perturbation.
        live_tip = mouth_center + Vec3::new(0.0, 0.035, 0.0);
        for t in 71..=76 {
            let (_cmds, eff, _) = step_live_tick(t, 0.035, &mut live_tip);
            let (tw, _) = eff.expect("in-corridor effector active");
            assert!(
                ((tw.y - mouth_center.y) - 0.035).abs() < 0.002,
                "expected zero perturbation at +0.035 m, got target depth={:.4} m",
                tw.y - mouth_center.y
            );
        }
    }

    #[test]
    fn grip_binding_uses_only_the_winning_command_in_this_pass() {
        let actor = EntityHandle::new(1, 1);
        let first = (actor, EntityHandle::new(2, 1), 10, 20);
        let last = (actor, EntityHandle::new(3, 1), 10, 30);
        let selection = |index, key| CorridorSelection {
            name: "entry".to_owned(),
            solved: None,
            grip_command: Some((index, key)),
        };
        let mut selections = BTreeMap::from([(0, selection(4, first)), (1, selection(5, last))]);
        assert_eq!(selected_grip_key(&selections, 5), Some(last));
        // A later non-corridor command supersedes both grips.
        assert_eq!(selected_grip_key(&selections, 6), None);
        for s in selections.values_mut() {
            s.grip_command = None;
        }
        assert_eq!(selected_grip_key(&selections, 5), None);
    }

    #[test]
    fn geometry_setback_bridges_heavy_pair_separation_without_withdrawal_latch() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 2
[pack]
id = "acme.stage2-geom-setback"
name = "Geometry Setback Bridge Test"
version = "0.1.0"
[assets]
anim_dicts = ["a@b"]

[sockets.vial_tip]
kind = "point"
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.12, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
entry_radius_m = 0.012
compliance = 0.0

[sockets.mouth_entry]
kind = "corridor"
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.065
compliance = 0.0

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "feed"
display_name = "Feed"
entry_node = "loop_feed"
[scenes.approach]
capture_radius_m = 2.0
warp_duration_sec = 0.0
pair_separation_m = 0.645
[[scenes.roles]]
slot = "initiator"
allow_pelvis_compensation = false
[[scenes.roles]]
slot = "receiver"
allow_pelvis_compensation = false
[[scenes.nodes]]
id = "loop_feed"
duration_sec = 4.0
looping = true
  [scenes.nodes.postures.initiator]
  posture = "standing"
  [scenes.nodes.postures.receiver]
  posture = "standing"
  [[scenes.nodes.contacts]]
  kind = "corridor_align"
  source_role = "initiator"
  source_socket = "vial_tip"
  target_role = "receiver"
  target_socket = "mouth_entry"
  max_cone_deg = 38.0
  min_depth_m = 0.0
  max_depth_m = 0.065
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse geom setback manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);

        let init_skel = SkeletonMetrics::preset_average();
        let recv_skel = SkeletonMetrics::preset_heavy();

        // Actors staged at `sep = 0.775 m` (`+0.13 m` wider than authored `pair_separation_m = 0.645 m`).
        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            init_skel,
            false,
        );
        let h_recv = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, 0.775, 0.0), Quat::IDENTITY),
            recv_skel,
            false,
        );
        let mut recv_bones = default_biped_bones(
            TransformPod::from_glam(Vec3::new(0.0, 0.775, 0.0), Quat::IDENTITY),
            recv_skel,
        );
        let head_tf = recv_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .unwrap();
        let mouth_center = head_tf.position_vec3() + head_tf.rotation_quat() * Vec3::new(0.0, -0.09, 0.0);
        for (bid, pos) in [
            ("@role:face.lip_upper", mouth_center + Vec3::new(0.0, 0.0, 0.01)),
            ("@role:face.lip_lower", mouth_center + Vec3::new(0.0, 0.0, -0.01)),
            ("@role:face.jaw", mouth_center + Vec3::new(0.0, 0.02, -0.03)),
            ("@role:face.tongue", mouth_center + Vec3::new(0.0, 0.02, -0.005)),
        ] {
            recv_bones.push((resolve_bone_id(bid), TransformPod::from_glam(pos, head_tf.rotation_quat())));
        }
        bridge.set_actor_bones(h_recv, recv_bones);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("receiver".into(), h_recv);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.stage2-geom-setback:feed"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &stamped);

        let base_init_bones = default_biped_bones(
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            init_skel,
        );
        let tip_off = Vec3::new(0.0, 0.12, 0.0);
        let shoulder_pos = mouth_center + Vec3::new(0.16, -0.56, 0.04);
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);

        let mut live_tip = mouth_center + Vec3::new(0.05, -0.105, -0.04);
        let observed_rotation = std::cell::Cell::new(Some(Quat::IDENTITY.to_array()));
        let mut step_raw = |tick: u64, raw_depth_m: f32, rad_off: Vec3, cur_live_tip: &mut Vec3| {
            let raw_tip = mouth_center + Vec3::new(rad_off.x, raw_depth_m, rad_off.z);
            let mut post_ib = base_init_bones.clone();
            let mut pre_ib = base_init_bones.clone();
            for (id, tf) in &mut post_ib {
                if *id == SKEL_R_UPPER_ARM {
                    *tf = TransformPod::from_glam(shoulder_pos, Quat::IDENTITY);
                } else if *id == SKEL_R_HAND {
                    *tf = TransformPod::from_glam(*cur_live_tip - tip_off, Quat::IDENTITY);
                    if let Some(rotation) = observed_rotation.get() {
                        tf.rotation = rotation;
                    }
                }
            }
            if observed_rotation.get().is_none() {
                post_ib.retain(|(id, _)| *id != SKEL_R_HAND);
            }
            for (id, tf) in &mut pre_ib {
                if *id == SKEL_R_UPPER_ARM {
                    *tf = TransformPod::from_glam(shoulder_pos, Quat::IDENTITY);
                } else if *id == SKEL_R_HAND {
                    *tf = TransformPod::from_glam(raw_tip - tip_off, Quat::IDENTITY);
                }
            }
            bridge.set_actor_bones(h_init, post_ib);
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            let pre_start = world.pre_ik_bones.len() as u32;
            let pre_len = pre_ib.len() as u16;
            world.pre_ik_bones.extend(pre_ib);
            for actor in &mut world.actors {
                if actor.handle == h_init {
                    actor.flags.insert(backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE);
                    actor.pre_ik_bone_slice = (pre_start, pre_len);
                    if tick >= 20 {
                        // Match the authored separation. There is no base bclip
                        // or arm deficit to trigger a fallback observation.
                        actor.root.position[1] = 0.13;
                        if tick == 22 {
                            actor.flags.remove(backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE);
                            actor.flags.insert(backlot_bridge::ActorStateFlags::BONES_REFERENCE_FALLBACK);
                        }
                    }
                }
            }
            let mut cmds = Vec::new();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
            let eff = cmds.iter().rev().find_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    target_world,
                    position_weight,
                    ..
                } if *actor == h_init && *source_bone_id == SKEL_R_HAND => {
                    Some((Vec3::from_array(*target_world), *position_weight))
                }
                _ => None,
            });
            *cur_live_tip = match eff {
                Some((tw, pw)) if pw > 1e-4 => raw_tip.lerp(tw, pw.clamp(0.0, 1.0)),
                _ => raw_tip,
            };
            let sample = runner.corridor_telemetry(sid, "mouth_entry");
            let pair = runner.corridor_telemetry_for_pair(sid, h_init, h_recv, "mouth_entry");
            assert_eq!(sample, pair);
            if (20..=24).contains(&tick) {
                // Same authored +35 mm target throughout. Only the recovered
                // live sample should drive a traveling bulge at that station.
                let wall = runner.active_deform_buffer().primitives_for_actor(h_recv);
                let at_target = wall.iter().any(|p| {
                    p.primitive_kind() == crate::deform_field::DeformPrimitiveKind::CorridorBulge
                        && (p.center_world[1] - mouth_center.y - raw_depth_m).abs() < 0.001
                });
                assert_eq!(at_target, tick == 23, "tick {tick}: {wall:?}");
            }
            if tick == 21 {
                let observed = sample.as_ref().unwrap();
                assert!((observed.depth_m + 0.04).abs() < 1e-5);
                assert_eq!(observed.axial_velocity_mps, 0.0);
            }
            if tick == 19 {
                let exit = sample.as_ref().unwrap();
                assert!((exit.depth_m - 0.063).abs() < 0.001);
                assert!(exit.axial_velocity_mps > 1.0);
                assert_eq!(exit.capture_state, crate::corridor::CorridorCaptureState::Disengaged);
                assert!(!exit.is_sliding);
                assert_eq!(exit.impact_impulse, 0.0);
                assert_eq!(exit.rub_intensity, 0.0);
                assert_eq!(exit.stroke_drag_m, 0.0);
                assert_eq!(exit.follow_through_m, 0.0);
                assert_eq!(exit.deep_bulge_factor, 0.0);
            }
            if (14..=17).contains(&tick) || matches!(tick, 20 | 22) {
                assert!(sample.is_none(), "invalid sample at tick {tick}");
                let scene = runner.active_scene(sid).unwrap();
                let key = (h_init, h_recv, "mouth_entry".to_owned());
                assert!(!scene.prev_corridor_depths.contains_key(&key));
                let history = &scene.corridor_hysteresis[&key];
                assert_eq!(history.observed, CorridorHysteresisState::default());
                assert!((history.authored_depth_m.unwrap() - raw_depth_m).abs() < 0.001);
                let target = eff.expect("authored target survives observation loss").0;
                assert!((target.y - mouth_center.y - raw_depth_m).abs() < 0.001);
            }
            let entry_contact = sample.is_some_and(|t| t.entry_contact);
            (eff, entry_contact)
        };

        // 1. Open-loop peak stops at `raw_depth = -0.105 m` due to `+0.13 m` wider heavy staging:
        //    geometry setback bridges cleanly into `entry_contact = true` and `< 5 mm` radial error.
        let mut last_eff = None;
        let mut last_contact = false;
        for t in 1..=10 {
            let (eff, ec) = step_raw(t, -0.105, Vec3::new(0.05, 0.0, -0.04), &mut live_tip);
            last_eff = eff;
            last_contact = ec;
        }
        let (tw, pw) = last_eff.expect("assisted effector active at setback peak");
        assert!(pw > 0.9, "expected full engagement weight, got {pw:.3}");
        assert!(last_contact, "expected entry_contact = true via geometry setback bridge");
        let rad_mm = (tw.x - mouth_center.x).hypot(tw.z - mouth_center.z) * 1000.0;
        let depth_mm = (tw.y - mouth_center.y) * 1000.0;
        // Thin 12 mm tip inside 24 mm mouth preserves bounded `play_max = (24 - 12) / 2 = 6.0 mm`.
        assert!(rad_mm < 7.0, "expected radial centering within 6 mm lumen play + 1 mm, got {rad_mm:.2} mm");
        assert!(
            (5.0..=45.0).contains(&depth_mm),
            "expected positive mouth entry depth in [5, 45] mm, got {depth_mm:.2} mm"
        );

        // An authored tip already inside the corridor needs no extra reach,
        // even at the same wide separation. A centered live hand held short
        // must not inherit positive depth from the open-loop tip.
        live_tip = mouth_center - 0.04 * Vec3::Y;
        let (inside, premature) =
            step_raw(11, 0.035, Vec3::new(0.05, 0.0, -0.04), &mut live_tip);
        assert!(!premature);
        let (tip, _) = inside.expect("in-range effector");
        assert!(((tip.y - mouth_center.y) - 0.035).abs() < 0.001, "{tip:?}");
        let (_, aligned) = step_raw(12, 0.035, Vec3::new(0.05, 0.0, -0.04), &mut live_tip);
        assert!(aligned);

        // A centered authored tip already passes the open-loop test.
        // A short, invalid or missing measured tip must still veto contact.
        live_tip = mouth_center - 0.04 * Vec3::Y;
        assert!(!step_raw(13, 0.035, Vec3::ZERO, &mut live_tip).1);
        for (tick, rotation) in [
            (14, Some([0.0; 4])),
            (15, Some([f32::NAN; 4])),
            (16, Some([f32::MAX; 4])),
            (17, None),
        ] {
            observed_rotation.set(rotation);
            live_tip = mouth_center + 0.035 * Vec3::Y;
            assert!(!step_raw(tick, 0.035, Vec3::ZERO, &mut live_tip).1, "tick {tick}");
        }
        observed_rotation.set(Some(Quat::IDENTITY.to_array()));

        let (recovered, contact) = step_raw(18, 0.035, Vec3::ZERO, &mut live_tip);
        assert!(contact);
        let target = recovered.expect("recovered effector").0;
        assert!((target.y - mouth_center.y - 0.035).abs() < 0.001);

        // The live hand still overlaps while the authored clip withdraws.
        // Keep its real depth but never latch or pull on that residual.
        live_tip = mouth_center + 0.063 * Vec3::Y;
        let (w_eff, w_contact) = step_raw(19, -0.26, Vec3::ZERO, &mut live_tip);

        assert!(!w_contact, "withdrawn probe must not report entry_contact");
        assert!(
            !w_eff.is_some_and(|(_, p)| p > 1e-4),
            "withdrawn probe at -0.26 m must not latch: {w_eff:?}"
        );

        observed_rotation.set(None);
        assert!(!step_raw(20, 0.035, Vec3::ZERO, &mut live_tip).1);
        observed_rotation.set(Some(Quat::IDENTITY.to_array()));
        live_tip = mouth_center - 0.04 * Vec3::Y;
        assert!(!step_raw(21, 0.035, Vec3::ZERO, &mut live_tip).1);
        live_tip = mouth_center + 0.035 * Vec3::Y;
        assert!(!step_raw(22, 0.035, Vec3::ZERO, &mut live_tip).1);
        live_tip = mouth_center + 0.035 * Vec3::Y;
        assert!(step_raw(23, 0.035, Vec3::ZERO, &mut live_tip).1);
        // Positive axial depth alone must not drive the wall on a radial miss.
        live_tip = mouth_center + Vec3::new(0.20, 0.035, 0.0);
        assert!(!step_raw(24, 0.035, Vec3::ZERO, &mut live_tip).1);
    }

    pub(super) const SHARED_PAIR: &str = r#"
schema_version = 2
[pack]
id = "test.origin"
name = "Origin"
version = "1.0.0"
[bone_masks.shared_origin_full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
[[scenes]]
id = "pair"
display_name = "Pair"
entry_node = "take"
tags = ["shared_origin"]
allowed_anchors = ["open_ground"]
[scenes.approach]
capture_radius_m = 1.25
pair_align_facing = false
[[scenes.roles]]
slot = "a"
[[scenes.roles]]
slot = "b"
[[scenes.nodes]]
id = "take"
duration_sec = 0.10
looping = false
[scenes.nodes.postures.a]
posture = "standing"
anchor_slot = "open_ground"
[scenes.nodes.postures.b]
posture = "kneeling"
anchor_slot = "open_ground"
[[scenes.nodes.clips]]
role = "a"
bclip_path = "a.bclip"
bone_mask = "shared_origin_full_body"
[[scenes.nodes.clips]]
role = "b"
bclip_path = "b.bclip"
bone_mask = "shared_origin_full_body"
"#;

    fn paired_hands_manifest() -> String {
        format!("{SHARED_PAIR}
[scenes.nodes.paired_hands]
role='b'
bone='SKEL_R_Hand'
other_role='a'
other_bone='SKEL_L_Hand'
offset_m=[0.1,0.0,0.0]
other_offset_m=[0.0,0.0,0.0]
from_sec=0.03
to_sec=0.07
blend_sec=0.02
max_correction_m=0.20")
    }

    #[test]
    fn paired_hands_keep_yielding_bone_and_socket_targets_fixed() {
        use backlot_bridge::{GameBridge, MockBridge};
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let a = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        let b = bridge.spawn_actor(2, TransformPod::from_glam(Vec3::X, Quat::IDENTITY), skel, false);
        let roles = BTreeMap::from([("a".to_string(), a), ("b".to_string(), b)]);
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        for (target, weight, yields) in [
            ("SKEL_R_Hand", 0.5, false),
            ("palm_socket", 0.5, false),
            ("SKEL_L_Hand", 0.5, true),
            ("SKEL_L_Hand", 0.0, false),
        ] {
            let input = format!("{}\n[[scenes.nodes.effectors]]
source_role='a'
source_bone='SKEL_R_Hand'
target_kind='role_bone'
target_role='b'
target_bone='{target}'
[sockets.palm_socket]
parent_bone='SKEL_R_Hand'
offset_local=[0.0,0.02,0.0]", paired_hands_manifest());
            let mut pack = parse_manifest_toml(&input).unwrap();
            pack.scenes[0].roles[1].yield_weight = weight;
            let mut cmds = Vec::new();
            let snapshot = ManifestManager::new(&[pack], &mut cmds).current();
            let spec = &snapshot.scenes[&hash_canonical_str("test.origin:pair")];
            let ctx = EffectorEmitCtx {
                spec,
                node: &spec.nodes[0],
                pack_id: "test.origin",
                snapshot: &snapshot,
                anchor_id: None,
                elapsed_sec: 0.05,
                roles: &roles,
                actor_profiles: &BTreeMap::new(),
                actor_garments: &BTreeMap::new(),
                world: &world,
            };
            let mut active = BTreeSet::new();
            SceneRunner::emit_node_effectors(&ctx, &mut active, &mut cmds);
            assert!(active.contains(&(a, SKEL_R_HAND)));
            assert_eq!(active.contains(&(b, SKEL_L_HAND)), yields, "{target}");
            assert!(!active.contains(&(b, SKEL_R_HAND)), "{target}");
        }
    }

    #[test]
    fn paired_hands_audit_uses_sampled_clock_and_counts_partial_layers() {
        use backlot_bridge::bones::{SKEL_L_CLAVICLE, SKEL_R_CLAVICLE, SKEL_SPINE3};
        let mut lib = BclipLibrary::new();
        for (name, y, yaw) in [("a.bclip", -0.5, std::f32::consts::PI), ("b.bclip", 0.5, 0.0)] {
            let mut clip = make_static_spine_bclip(name, yaw);
            clip.header.flags = BclipFlags::TPOSE_REFERENCE;
            clip.tracks[0].bone_id = SKEL_PELVIS;
            let keys = clip.header.frame_count as usize;
            clip.tracks[0].translations = Some(vec![[0.0, y, 0.0]; keys]);
            for bone_id in [
                SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3,
                SKEL_L_CLAVICLE, SKEL_L_UPPER_ARM, SKEL_L_FOREARM, SKEL_L_HAND,
                SKEL_R_CLAVICLE, SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND,
            ] {
                clip.tracks.push(crate::bclip::BclipTrack {
                    bone_id, rotations: Some(vec![Quat::IDENTITY.to_array(); keys]), translations: None,
                });
            }
            clip.header.bone_count = clip.tracks.len() as u16;
            lib.insert_for_pack("test.origin", name, Arc::new(clip));
        }
        for blend in [0.0, 0.3] {
            let manifest = paired_hands_manifest()
                .replace("duration_sec = 0.10", "duration_sec = 0.30")
                .replace("from_sec=0.03", "from_sec=0.35")
                .replace("to_sec=0.07", "to_sec=0.49")
                .replace("max_correction_m=0.20", "max_correction_m=0.001")
                .replace("[[scenes.nodes.clips]]",
                    &format!("[[scenes.nodes.clips]]\nrate=2.0\nblend_in_sec={blend}"));
            let pack = parse_manifest_toml(&manifest).unwrap();
            let report = crate::audit_pack_set(&[pack], Some(&lib), &crate::AuditConfig::default());
            for pair in &report.scenes[0].pairs {
                let summary = pair.paired_fit.as_ref().unwrap();
                assert!(summary.hold_samples > 0, "{summary:?} {:?}", pair.issues);
                assert_eq!(summary.limit_mm, 1.0);
                assert_eq!(summary.role, "b");
                if blend > 0.0 {
                    assert_eq!(summary.hold_samples, summary.skipped_layer);
                    assert!(summary.worst.is_none());
                } else {
                    assert_eq!(summary.hold_samples, summary.cap_samples, "{summary:?}");
                    let worst = summary.worst.as_ref().unwrap();
                    assert!((0.35..=0.49).contains(&worst.clip_time_sec));
                    assert!(worst.actual_mm.iter().all(|&mm| mm <= 1.002));
                    assert!(worst.residual_mm > 100.0);
                }
            }
        }
    }

    #[test]
    fn paired_hands_validate_roles_timing_and_ownership() {
        let input = paired_hands_manifest();
        let manifest = parse_manifest_toml(&input).unwrap();
        let hands = manifest.scenes[0].nodes[0].paired_hands.as_ref().unwrap();
        assert_eq!(hands.marker("a"), Some((0, [0.0; 3])));
        assert_eq!(hands.marker("b"), Some((1, [0.1, 0.0, 0.0])));
        for (from, to) in [
            ("schema_version = 2", "schema_version = 1"),
            ("other_role='a'", "other_role='b'"),
            ("other_role='a'", "other_role='c'"),
            ("SKEL_L_Hand", "PH_L_Hand"),
            ("[0.1,", "[nan,"),
            ("[0.1,0.0,", "[0.2,0.2,"),
            ("0.03", "0.01"),
            ("0.07", "0.09"),
            ("0.02", "0.0"),
            ("0.20", "0.36"),
            ("0.20", "0.20\nextra=true"),
        ] {
            assert!(parse_manifest_toml(&input.replace(from, to)).is_err(), "{to}");
        }
        let alias = format!("{input}\n[[scenes.nodes.effectors]]\nsource_role='a'\nsource_bone='palm_socket'\ntarget_kind='world_ground'");
        assert!(parse_manifest_toml(&alias).is_err());
        for block in [
            "[[scenes.nodes.ik_pins]]\nsource_role='b'\nlimb='right_hand'",
            "[[scenes.nodes.effectors]]\nsource_role='b'\nsource_bone='SKEL_R_Forearm'",
        ] {
            let conflict = format!("{input}\n{block}\ntarget_kind='world_ground'");
            assert!(parse_manifest_toml(&conflict).is_err());
            assert!(parse_manifest_toml(&conflict.replace("source_role='b'", "source_role='a'")).is_ok());
        }
    }

    #[test]
    fn shared_origin_rejects_conflicting_manifest_and_bindings() {
        for (from, to) in [
            ("looping = false", "looping = true"),
            ("duration_sec = 0.10", "duration_sec = 0.0"),
            ("duration_sec = 0.10", "duration_sec = inf"),
            ("duration_sec = 0.10", "duration_sec = nan"),
            ("pair_align_facing = false", "pair_align_facing = true"),
            ("open_ground", "on_surface"),
            ("allowed_anchors = [\"open_ground\"]", ""),
            ("anchor_slot = \"open_ground\"", ""),
            ("capture_radius_m = 1.25", "capture_radius_m = 1e30"),
            ("capture_radius_m = 1.25", "warp_duration_sec = 1e30"),
            ("slot = \"b\"", "slot = \"a\""),
            ("role = \"b\"", "role = \"a\""),
            ("tags = [\"shared_origin\"]", "tags = []"),
        ] {
            assert!(parse_manifest_toml(&SHARED_PAIR.replace(from, to)).is_err());
        }
        let mut cmds = Vec::new();
        let cyclic = format!("{SHARED_PAIR}\n[[scenes.edges]]\nfrom='take'\nto='take'\ntrigger='on_complete'");
        assert!(parse_manifest_toml(&cyclic).is_err());
        let mut manager = ManifestManager::new(&[parse_manifest_toml(SHARED_PAIR).unwrap()], &mut cmds);
        let mut runner = SceneRunner::new(1);
        let hash = hash_canonical_str("test.origin:pair");
        let a = EntityHandle::new(1, 1);
        let b = EntityHandle::new(2, 1);
        let mut roles = BTreeMap::from([("a".to_string(), a)]);
        assert!(runner.start_scene(&mut manager, hash, roles.clone(), None, &mut cmds).is_none());
        roles.insert("b".into(), a);
        assert!(runner.start_scene(&mut manager, hash, roles.clone(), None, &mut cmds).is_none());
        roles.insert("b".into(), b);
        assert!(runner.start_scene(&mut manager, hash, roles, Some(1), &mut cmds).is_none());
    }

    #[test]
    fn motion_expect_endpoint_and_review_capture_use_the_weighted_clip_clock() {
        use crate::audit::{audit_pack_set, AuditConfig, MotionExpectations};
        let manifest = SHARED_PAIR
            .replace("duration_sec = 0.10", "duration_sec = 0.60")
            .replace("[[scenes.nodes.clips]]", "[[scenes.nodes.clips]]\nblend_in_sec = 0.0");
        let packs = [parse_manifest_toml(&manifest).unwrap()];
        let mut lib = BclipLibrary::new();
        for (name, y, yaw) in [("a.bclip", -0.5, std::f32::consts::PI), ("b.bclip", 0.5, 0.0)] {
            let mut clip = make_static_spine_bclip(name, yaw);
            clip.header.flags = BclipFlags::TPOSE_REFERENCE;
            clip.header.bone_count = 2;
            clip.tracks[0].bone_id = SKEL_PELVIS;
            let keys = clip.header.frame_count as usize;
            let mut positions = vec![[0.0, y, 0.0]; keys];
            if y < 0.0 {
                positions[keys / 2][0] = 0.10;
            }
            clip.tracks[0].translations = Some(positions);
            clip.tracks.push(crate::bclip::BclipTrack {
                bone_id: SKEL_HEAD,
                rotations: Some(vec![Quat::from_rotation_z(if y < 0.0 { 0.2 } else { 0.0 }).to_array(); keys]),
                translations: None,
            });
            lib.insert_for_pack("test.origin", name, Arc::new(clip));
        }
        let text = r#"
schema_version = 1
pack_id = "test.origin"
scene_id = "pair"
[[rotation]]
id = "turn"
role = "a"
bone = "SKEL_Head"
at_sec = 0.6
degrees_xyz = [0, 0, 11.459]
tolerance_deg = 0.1
"#;
        let parse = |text: &str| MotionExpectations::parse(text, &packs, &lib);
        for invalid in [
            text.replace("SKEL_Head", "SKEL_Spine2"),
            text.replace("SKEL_Head", "unknown"),
            text.replace("at_sec = 0.6", "at_sec = nan"),
            text.replace("at_sec = 0.6", "at_sec = 0.61"),
            text.replace("pair", "wrong"),
            format!("{text}extra = 0"),
            format!("{text}[[rotation]]{}", text.split_once("[[rotation]]").unwrap().1),
        ] {
            assert!(parse(&invalid).is_err(), "{invalid}");
        }
        let mut cfg = AuditConfig {
            motion: Some(parse(text).unwrap()),
            review_frames: true,
            sample_stride_ticks: 1000,
            ..AuditConfig::default()
        };
        let run = |cfg: &AuditConfig| audit_pack_set(&packs, Some(&lib), cfg);
        let report = run(&cfg);
        for pair in &report.scenes[0].pairs {
            let check = &pair.motion_checks[0];
            assert!(check.passed, "{check:?} {:?}", pair.issues);
            let times: Vec<_> = pair.keyframes.iter().filter_map(|k| k.clip_time_sec).collect();
            assert!(times[0] > 0.0 && times[0] < 0.1);
            assert_eq!(times.last(), Some(&0.6));
            assert_eq!(check.at_sec, Some(0.6));
            assert_eq!(check.degrees_xyz, Some([0.0, 0.0, 11.459]));
            assert!(check.witness_m.is_none());
        }
        let plant = r#"
[[plant]]
id = "slide"
role = "a"
bone = "SKEL_Pelvis"
from_sec = 0.0
to_sec = 0.6
max_drift_mm = 10.0
"#;
        cfg.motion = Some(parse(&format!("{text}{plant}{}", plant.replace("slide", "duplicate"))).unwrap());
        let review = run(&cfg);
        for pair in &review.scenes[0].pairs {
            let peak = &pair.motion_checks[1];
            assert_eq!(peak.tick, pair.motion_checks[2].tick);
            assert!(peak.at_sec.is_some_and(|t| t > 0.1 && t < 0.5), "{peak:?}");
            let [a, b] = peak.witness_m.unwrap().map(Vec3::from_array);
            assert_eq!(Some(a.distance(b) * 1000.0), peak.measured);
            assert_eq!(pair.keyframes.iter().filter(|f| Some(f.tick) == peak.tick).count(), 1);
            let first = peak.first_excess.as_ref().unwrap();
            assert_eq!(peak.first_excess, pair.motion_checks[2].first_excess);
            assert!(first.tick < peak.tick.unwrap());
            assert_eq!(pair.keyframes.iter().filter(|f| f.tick == first.tick).count(), 1);
            assert_eq!(pair.keyframes.iter().filter(|f| f.reason == "motion_check").count(), 2);
        }
        cfg.review_frames = false;
        let sparse = run(&cfg);
        assert!(sparse.scenes[0].pairs.iter().flat_map(|p| &p.keyframes)
            .all(|f| f.clip_time_sec.is_none() && f.reason != "motion_check"));
        cfg.review_frames = true;
        cfg.motion = Some(parse(&text.replace("role = \"a\"", "role = \"b\"")).unwrap());
        let swapped = run(&cfg);
        assert!(!swapped.passed);
        assert!(swapped.scenes[0].pairs.iter().all(|p| !p.motion_checks[0].passed));
        // The audit allows at least 60 ticks. At 120 Hz this ends before 0.60 s
        // even without alignment. Restore the valid role so only the cut can fail.
        cfg.motion = Some(parse(text).unwrap());
        cfg.fps = 120;
        cfg.max_ticks = 60;
        let truncated = run(&cfg);
        assert!(!truncated.passed);
        assert!(truncated.scenes[0].pairs.iter().all(|p| {
            let c = &p.motion_checks[0];
            !c.passed && c.sample_count == 0 && c.issue.as_deref().is_some_and(|e| e.contains("incomplete"))
        }));
    }

    #[test]
    fn shared_origin_audit_rejects_missing_pair_instead_of_passing_idle_frames() {
        let pack = parse_manifest_toml(SHARED_PAIR).unwrap();
        let report = crate::audit_pack_set(&[pack], None, &crate::AuditConfig::default());
        assert!(report.total_pairs > 0);
        assert_eq!(report.passed_pairs, 0);
        assert!(report.scenes[0].pairs.iter().all(|pair| {
            pair.issues.iter().any(|issue| issue.contains("did not play both motion tracks"))
        }));
    }

    #[test]
    fn shared_origin_checks_final_placement_and_holds_short_take_until_aligned() {
        use backlot_bridge::{mock::MockObstacle, GameBridge, MockBridge};

        let pack = parse_manifest_toml(SHARED_PAIR).unwrap();
        let spec = pack.scenes[0].clone();
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::new(1);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let a = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        let dest = Vec3::new(0.72, 0.0, 0.0);
        let b = bridge.spawn_actor(2, TransformPod::from_glam(dest, Quat::IDENTITY), skel, false);
        let roles = BTreeMap::from([("a".to_string(), a), ("b".to_string(), b)]);
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        let mut lib = BclipLibrary::new();
        let pelvis = |name, y, yaw| {
            let mut clip = make_static_spine_bclip(name, yaw);
            clip.header.flags = BclipFlags::TPOSE_REFERENCE;
            clip.tracks[0].bone_id = SKEL_PELVIS;
            clip.header.frame_count = 4;
            clip.header.duration_ms = 100;
            clip.tracks[0].rotations.as_mut().unwrap().truncate(4);
            clip.tracks[0].translations = Some(vec![[0.0, y, -0.15]; 4]);
            Arc::new(clip)
        };
        let first = pelvis("a", -0.2, std::f32::consts::PI);
        let mut raw = (*first).clone();
        raw.header.flags = BclipFlags::empty();
        assert!(PairReference::read(&raw).is_none());
        lib.insert_for_pack("test.origin", "a.bclip", first);
        lib.insert("b.bclip", Arc::new(make_static_spine_bclip("wrong-pack", 0.0)));
        let mut degenerate = lib.clone();
        degenerate.insert_for_pack("test.origin", "b.bclip", pelvis("b", -0.2, 0.0));
        let mut mismatched = lib.clone();
        let mut late = (*pelvis("b", 0.1, 0.0)).clone();
        late.header.fps = 24;
        mismatched.insert_for_pack("test.origin", "b.bclip", Arc::new(late));
        for clips in [None, Some(&lib), Some(&degenerate), Some(&mismatched)] {
            let missing = runner.start_scene(
                &mut manager, hash_canonical_str("test.origin:pair"), roles.clone(), None, &mut cmds,
            ).unwrap();
            cmds.clear();
            runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, clips, &mut cmds);
            assert!(!runner.active.contains_key(&missing));
            assert!(!cmds.iter().any(|c| matches!(c,
                SceneCommand::SetActorRootTransform { .. }
                    | SceneCommand::NavigateToAnchor { .. }
                    | SceneCommand::SetKinematicSceneShell { enabled: true, .. }
            )));
        }
        lib.insert_for_pack("test.origin", "b.bclip", pelvis("b", 0.1, 0.0));
        let mut clock = check_shared_clips(&lib, "test.origin", &spec).unwrap();
        let mut elapsed = 0.0;
        for _ in 0..599 {
            elapsed = clock.advance(elapsed, 1.0 / 60.0, 10.0);
            assert!(elapsed < 10.0);
        }
        assert_eq!(clock.advance(elapsed, 1.0 / 60.0, 10.0), 10.0);
        let mut old = lib.clone();
        old.insert_for_pack("test.origin", "a.bclip", Arc::new(raw));
        assert!(check_shared_clips(&old, "test.origin", &spec).unwrap_err().contains("TPOSE_REFERENCE"));
        let mut take = spec.nodes[0].clone();
        let valid = |node: &NodeSpec| PairReference::pair(&lib, "test.origin", &spec, node).is_some();
        assert!(valid(&take));
        take.duration_sec = 0.05;
        assert!(!valid(&take));
        for clip in &mut take.clips {
            clip.rate = 2.0;
        }
        assert!(valid(&take));
        let mut looping = lib.clone();
        for (name, y) in [("a", -0.2), ("b", 0.1)] {
            let mut clip = (*pelvis(name, y, 0.0)).clone();
            clip.header.flags |= BclipFlags::LOOPING;
            looping.insert_for_pack("test.origin", &format!("{name}.bclip"), Arc::new(clip));
        }
        assert!(PairReference::pair(&looping, "test.origin", &spec, &take).is_none());
        let id = runner.start_scene(
            &mut manager, hash_canonical_str("test.origin:pair"), roles, None, &mut cmds,
        ).unwrap();
        bridge.set_mock_obstacles(vec![MockObstacle::new(
            ObstacleKind::Wall, [0.72, 0.0, 0.75], [0.45, 0.30, 1.25],
        )]);
        bridge.capture_snapshot(1, &mut world);
        let scene = runner.active.get_mut(&id).unwrap();
        assert_eq!(scene.stage_replans, 0);
        cmds.clear();
        let rejected = |scene: &mut ActiveScene, world: &WorldSnapshot, cmds: &mut Vec<SceneCommand>| {
            assert!(matches!(SceneRunner::try_enter_playing(
                scene, &spec, &spec.nodes[0], world, &Stage2DummyCtx, Some(&lib), cmds,
            ), StageEntry::Rejected));
            assert!(cmds.is_empty());
        };
        rejected(scene, &world, &mut cmds);
        world.world_perception.obstacles.clear();
        // A bystander in the middle of the sweep can be absent from the obstacle list.
        let mut bystander = world.actors[0].clone();
        bystander.handle = EntityHandle::new(99, 1);
        bystander.root.position = [0.36, 0.0, 0.0];
        world.actors.push(bystander);
        rejected(scene, &world, &mut cmds);
        world.actors.pop();
        for position in [
            [1.28, 0.0, 0.0],
            [0.72, 0.0, 0.32],
            [0.72, 0.0, -0.32],
            [0.72, 0.0, 0.36],
            [f32::NAN, 0.0, 0.0],
        ] {
            world.actors.iter_mut().find(|s| s.handle == b).unwrap().root.position = position;
            rejected(scene, &world, &mut cmds);
        }
        world.actors.iter_mut().find(|s| s.handle == b).unwrap().root.position = dest.to_array();
        world.delta_sec = 1.0 / 60.0;
        for tick in 1..=180 {
            world.tick = tick;
            cmds.clear();
            runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&lib), &mut cmds);
            let scene = &runner.active[&id];
            assert_eq!(scene.node_elapsed_sec, 0.0);
            assert!(!cmds.iter().any(|c| matches!(c, SceneCommand::SetPelvisOffset { .. })));
            for layer in scene.last_emitted_bclips.values() {
                let pelvis = layer.overrides.iter().find(|ov| ov.bone_id == SKEL_PELVIS).unwrap();
                let [x, y, _] = pelvis.local_translation.unwrap();
                assert!(x.hypot(y) < 1e-5);
                let rotation = Quat::from_array(pelvis.local_rotation.unwrap());
                assert!(rotation.angle_between(Quat::IDENTITY) < 1e-3);
            }
            if scene.pair_align_blend.as_ref().is_some_and(|b| b.elapsed_sec >= b.duration_sec) {
                assert!(tick > 6);
                for (h, pos, facing) in [(a, dest - Vec3::X * 0.3, Vec3::X), (b, dest, -Vec3::X)] {
                    assert!(cmds.iter().any(|c| matches!(c,
                        SceneCommand::SetActorRootTransform { actor, position, rotation, .. }
                        if *actor == h && Vec3::from_array(*position).distance(pos) < 1e-5
                            && (Quat::from_array(*rotation) * Vec3::NEG_Y).distance(facing) < 1e-5
                    )));
                }
                break;
            }
        }
        let blend = runner.active[&id].pair_align_blend.as_ref().unwrap();
        assert!(blend.elapsed_sec >= blend.duration_sec);
        cmds.clear();
        world.actors.iter_mut().find(|s| s.handle == a).unwrap().root.position =
            (dest - Vec3::X * 0.3).to_array();
        let exit = runner.active[&id].shared_origin_exit.unwrap();
        for x in [2.75, f32::MAX, f32::NAN] {
            let mut bad = exit;
            bad.poses[0].1.position[0] = x;
            assert!(!bad.clear(&world, 0.0));
        }
        let original = world.actors[0].handle;
        world.actors[0].handle = EntityHandle::new(original.raw, original.gen + 1);
        assert!(!exit.still_bound(&world));
        world.actors[0].handle = original;
        assert!(runner.stop_scene_graceful(&mut manager, id, Some(&world), &mut cmds));
        let unlock = cmds.iter().position(|c| matches!(c,
            SceneCommand::SetKinematicSceneShell { enabled: false, .. }
        )).unwrap();
        for (h, expected) in [(a, Vec3::ZERO), (b, dest)] {
            assert!(cmds[..unlock].iter().any(|c| matches!(c,
                SceneCommand::SetActorRootTransform { actor, position, .. }
                if *actor == h && *position == expected.to_array()
            )));
            assert!(cmds.iter().any(|c| matches!(c,
                SceneCommand::SetKinematicSceneShell { actor, enabled: false, .. } if *actor == h
            )));
            assert!(cmds.iter().any(|c| matches!(c,
                SceneCommand::SetPedIkControl { actor, disable_leg_ik: false, .. } if *actor == h
            )));
        }

        // Recreate the captured exit and exercise immediate cancellation independently
        // of the tick's normal interruption checks.
        for reason in ["safe", "absent", "moved", "ragdoll", "missing", "wall"] {
            let mut current = world.clone();
            match reason {
                "moved" => current.actors[0].root.position = [8.0, 0.0, 0.0],
                "ragdoll" => current.actors[1].flags |= ActorStateFlags::RAGDOLL,
                "missing" => { current.actors.pop(); }
                "wall" => bridge.capture_snapshot(1, &mut current),
                _ => {}
            }
            let roles = BTreeMap::from([("a".to_string(), a), ("b".to_string(), b)]);
            let sid = runner.start_scene(
                &mut manager, hash_canonical_str("test.origin:pair"), roles, None, &mut cmds,
            ).unwrap();
            runner.active.get_mut(&sid).unwrap().shared_origin_exit = Some(exit);
            cmds.clear();
            assert!(runner.abort_scene_with_world(
                &mut manager, sid, (reason != "absent").then_some(&current), &mut cmds,
            ));
            assert_eq!(cmds.iter().filter(|cmd| matches!(cmd,
                SceneCommand::SetActorRootTransform { .. }
            )).count(), if reason == "safe" { 2 } else { 0 }, "{reason}");
            for h in [a, b] {
                assert!(cmds.iter().any(|cmd| matches!(cmd,
                    SceneCommand::SetAmbientAiLock { actor, locked: false } if *actor == h
                )));
            }
        }

        // Vanilla actors, both role orders. The partner update arrives one
        // dispatch late. An uneven final step must never skip or clear the endpoint.
        for (init, target, dt) in [(a, b, 0.25), (b, a, 0.069)] {
            bridge.set_mock_obstacles(vec![]);
            bridge.capture_snapshot(world.tick + 1, &mut world);
            let roles = BTreeMap::from([("a".to_string(), init), ("b".to_string(), target)]);
            let sid = runner.start_scene(
                &mut manager, hash_canonical_str("test.origin:pair"), roles, None, &mut cmds,
            ).unwrap();
            world.delta_sec = 0.05;
            for _ in 0..60 {
                world.tick += 1;
                cmds.clear();
                runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&lib), &mut cmds);
                if runner.active[&sid].pair_align_blend.as_ref().is_some_and(|b| b.elapsed_sec >= b.duration_sec) {
                    break;
                }
            }
            let entries = runner.active[&sid].pair_align_blend.as_ref().unwrap().entries.clone();
            for (h, _, _, pos, rot) in entries {
                world.actors.iter_mut().find(|s| s.handle == h).unwrap().root = TransformPod::from_glam(pos, rot);
                world.tick += 1;
                cmds.clear();
                world.delta_sec = 0.031;
                runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&lib), &mut cmds);
                assert_eq!(runner.active[&sid].node_elapsed_sec, if h == init { 0.0 } else { 0.031 });
            }
            world.tick += 1;
            world.delta_sec = dt;
            cmds.clear();
            runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&lib), &mut cmds);
            let end = &runner.active[&sid];
            assert_eq!(end.node_elapsed_sec, 0.1);
            for (h, path) in [(init, "a.bclip"), (target, "b.bclip")] {
                let hash = hash_canonical_str(path);
                assert_eq!(end.prev_bclip_times[&(h, hash)], 0.1);
                assert_eq!(cmds.iter().filter(|c| matches!(c,
                    SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, weight, overrides, .. }
                    if *actor == h && *clip_hash == hash && *weight == 1.0 && !overrides.is_empty()
                )).count(), 1);
            }
            assert!(!cmds.iter().any(|c| matches!(c, SceneCommand::SetAmbientAiLock { locked: false, .. })));
            world.tick += 1;
            cmds.clear();
            runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&lib), &mut cmds);
            assert!(!runner.active.contains_key(&sid));
            assert_eq!(runner.active_fading_release_count(), 0);
            assert!(!cmds.iter().any(|c| matches!(c,
                SceneCommand::ApplyBonePoseOverrides { overrides, .. } if !overrides.is_empty()
            )));
            assert_eq!(cmds.iter().filter(|c| matches!(c, SceneCommand::SetAmbientAiLock { locked: false, .. })).count(), 2);
        }
        bridge.capture_snapshot(world.tick + 1, &mut world);

        // Reload while both layers are live. A global fallback and a compatible
        // replacement must both abort before either actor samples a new pose.
        let mut missing = BclipLibrary::new();
        missing.insert_for_pack("test.origin", "a.bclip", lib.get("test.origin:a.bclip").unwrap().clone());
        missing.insert("b.bclip", pelvis("global", 0.365, 0.0));
        let mut replaced = missing.clone();
        replaced.insert_for_pack("test.origin", "b.bclip", pelvis("changed", 0.365, 0.0));
        world.actors.iter_mut().find(|s| s.handle == a).unwrap().root.position = [0.0; 3];
        let hash = hash_canonical_str("test.origin:pair");
        let prepared = SharedPreview::prepare(&manager.current(), hash, &lib, &world, [a, b]).unwrap();
        let roles = BTreeMap::from([("a".to_string(), a), ("b".to_string(), b)]);
        let sid = runner.start_shared_preview(&mut manager, prepared, roles, &mut cmds).unwrap();
        cmds.clear();
        world.tick += 1;
        runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&replaced), &mut cmds);
        assert!(!runner.active.contains_key(&sid));
        assert!(!cmds.iter().any(|c| matches!(c,
            SceneCommand::SetActorRootTransform { .. } | SceneCommand::NavigateToAnchor { .. }
        )));
        for reloaded in [Some(&missing), Some(&replaced), None] {
            let roles = BTreeMap::from([("a".to_string(), a), ("b".to_string(), b)]);
            let id = runner.start_scene(
                &mut manager, hash_canonical_str("test.origin:pair"), roles, None, &mut cmds,
            ).unwrap();
            for _ in 0..180 {
                world.tick += 1;
                cmds.clear();
                runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, Some(&lib), &mut cmds);
                if runner.active[&id].last_emitted_bclips.len() == 2 {
                    break;
                }
            }
            assert_eq!(runner.active[&id].last_emitted_bclips.len(), 2);
            cmds.clear();
            world.tick += 1;
            runner.tick_with_clips(&world, &mut manager, &Stage2DummyCtx, None, reloaded, &mut cmds);
            assert!(!runner.active.contains_key(&id));
            assert_eq!(runner.active_fading_release_count(), 0);
            assert!(!cmds.iter().any(|c| matches!(c,
                SceneCommand::ApplyBonePoseOverrides { overrides, .. } if !overrides.is_empty()
            )));
            for h in [a, b] {
                assert!(cmds.iter().any(|c| matches!(c,
                    SceneCommand::SetAmbientAiLock { actor, locked: false } if *actor == h
                )));
                assert!(cmds.iter().any(|c| matches!(c,
                    SceneCommand::SetKinematicSceneShell { actor, enabled: false, .. } if *actor == h
                )));
            }
        }
    }

    #[test]
    fn pair_align_blend_anchors_both_actors_against_residual_approach_velocity() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let toml = r#"
schema_version = 1

[pack]
id = "acme.pair-align-dual-anchor"
name = "PairAlignBlend Dual Actor Anchor Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "dual_anchor"
display_name = "Dual Anchor"
entry_node = "hold"
priority = 50
allowed_anchors = ["open_ground"]

[scenes.approach]
capture_radius_m = 1.25
pair_align_facing = true
pair_separation_m = 0.65
warp_duration_sec = 0.40

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "a@b"
  anim_clip = "d"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#;
        let loaded = parse_manifest_toml(toml).expect("manifest parses");
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[loaded], &mut init_cmds);
        let mut runner = SceneRunner::new(4);

        let skel = SkeletonMetrics::preset_average();
        let expected_sep =
            (0.65 + compute_pair_torso_separation_delta_m(skel, skel)).clamp(0.30, 2.50);
        // The pair stands just inside the no-walk gate: 0.10 m wider than the stage separation.
        let targ_y = -(expected_sep + 0.10);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        let h_targ = bridge.spawn_actor(
            2,
            TransformPod::from_glam(
                Vec3::new(0.0, targ_y, 0.0),
                Quat::from_rotation_z(std::f32::consts::PI),
            ),
            skel,
            false,
        );

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.pair-align-dual-anchor:dual_anchor"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let mut world = WorldSnapshot::with_capacity(2, 48, 1, 1);
        let mut cmds = Vec::new();
        let mut saw_init_anchor_cmd = false;
        let mut saw_targ_anchor_cmd = false;

        for tick in 1..=25u64 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            // On tick 1 (entering Playing after Stage-1 walk), initiator already faces target
            // (`Quat::IDENTITY`) at `init_dest`, but still carries forward Stage-1 walk momentum.
            if tick == 1 {
                if let Some(a) = world.actors.iter_mut().find(|a| a.handle == h_init) {
                    a.velocity = [0.0, -1.2, 0.0];
                }
            }
            cmds.clear();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
            for cmd in &cmds {
                if let SceneCommand::SetActorRootTransform { actor, .. } = cmd {
                    if *actor == h_init {
                        saw_init_anchor_cmd = true;
                    } else if *actor == h_targ {
                        saw_targ_anchor_cmd = true;
                    }
                }
            }
            let stamped_step: Vec<_> = cmds
                .iter()
                .cloned()
                .map(|command| StampedCommand {
                    issued_tick: tick,
                    command,
                })
                .collect();
            bridge.execute_commands(tick, &stamped_step);
        }

        assert!(
            saw_init_anchor_cmd,
            "PairAlignBlend must anchor initiator even when already facing target (scene={sid})"
        );
        assert!(
            saw_targ_anchor_cmd,
            "PairAlignBlend must anchor the target too (scene={sid})"
        );
        let final_init = bridge.actor_root(h_init).expect("initiator root");
        let final_targ = bridge.actor_root(h_targ).expect("target root");
        let sep = Vec3::from_array(final_init.position).distance(Vec3::from_array(final_targ.position));
        assert!(
            (sep - expected_sep).abs() <= 0.02,
            "expected converged separation ~{expected_sep:.4} m, got {sep:.4} m"
        );
        // The residual belongs to the mover (initiator): the stationary target is anchored where
        // it stands and the initiator closes the remaining 0.10 m.
        assert!(
            Vec3::from_array(final_targ.position).distance(Vec3::new(0.0, targ_y, 0.0)) <= 0.005,
            "stationary target must stay where it stands, got {:?}",
            final_targ.position
        );
        assert!(
            Vec3::from_array(final_init.position).distance(Vec3::new(0.0, -0.10, 0.0)) <= 0.02,
            "initiator must close the residual, got {:?}",
            final_init.position
        );
    }

    #[test]
    fn cooperative_head_aim_converges_monotonically_without_nyquist_oscillation() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let toml = r#"
schema_version = 1

[pack]
id = "acme.coop-aim-nyquist"
name = "Cooperative Head Aim Nyquist Regression"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.vial_tip]
kind = "point"
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.12, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
entry_radius_m = 0.012
compliance = 0.0

[sockets.mouth_entry]
kind = "corridor"
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
entry_radius_m = 0.024
rotation_deg = [0.0, 0.0, 0.0]

[[scenes]]
id = "feed"
display_name = "Feed"
entry_node = "loop_feed"
[scenes.approach]
capture_radius_m = 2.0
warp_duration_sec = 0.0
[[scenes.roles]]
slot = "initiator"
allow_pelvis_compensation = false
[[scenes.roles]]
slot = "receiver"
allow_pelvis_compensation = false
[[scenes.nodes]]
id = "loop_feed"
duration_sec = 4.0
looping = true
  [[scenes.nodes.contact_anchors]]
  kind = "corridor_align"
  source_role = "initiator"
  source_bone = "vial_tip"
  target_role = "receiver"
  target_bone = "mouth_entry"
  max_cone_deg = 38.0
  min_depth_m = 0.0
  max_depth_m = 0.065
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#;
        let pack = parse_manifest_toml(toml).expect("parse coop aim manifest");
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);

        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
            false,
        );
        let h_recv = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, 0.65, 0.05), Quat::IDENTITY),
            skel,
            false,
        );

        let base_recv_bones = default_biped_bones(
            TransformPod::from_glam(Vec3::new(0.0, 0.65, 0.05), Quat::IDENTITY),
            skel,
        );
        let head_tf = base_recv_bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .unwrap();
        let base_head_pos = head_tf.position_vec3();
        let base_head_rot = head_tf.rotation_quat();

        // Initiator bottle angled ~24 deg off receiver mouth forward axis.
        let mut init_bones = default_biped_bones(
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
        );
        let probe_rot = Quat::from_rotation_z(24.0_f32.to_radians());
        let tip_off = Vec3::new(0.0, 0.12, 0.0);
        let target_tip = base_head_pos + base_head_rot * Vec3::new(0.0, -0.09, 0.0) + Vec3::new(0.0, 0.02, 0.0);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_UPPER_ARM {
                *tf = TransformPod::from_glam(target_tip + Vec3::new(0.16, -0.40, 0.0), Quat::IDENTITY);
            } else if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(target_tip - probe_rot * tip_off, probe_rot);
            }
        }
        bridge.set_actor_bones(h_init, init_bones);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("receiver".into(), h_recv);
        runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.coop-aim-nyquist:feed"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let head_aim_clip = hash_canonical_str("__backlot_corridor_head_aim:clip");
        let neck_id = resolve_bone_id("SKEL_Neck_1");
        let mut applied_sec = Quat::IDENTITY;
        let mut applied_pri = Quat::IDENTITY;
        let mut head_angles_deg = Vec::with_capacity(40);
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);

        for tick in 1..=40u64 {
            // Simulate game engine reading back post-additive world bone transforms for receiver.
            let combined_rot = (applied_pri * applied_sec * base_head_rot).normalize();
            let mouth_c = base_head_pos + combined_rot * Vec3::new(0.0, -0.09, 0.0);
            let mut rb = base_recv_bones.clone();
            for (id, tf) in &mut rb {
                if *id == neck_id {
                    *tf = TransformPod::from_glam(tf.position_vec3(), (applied_sec * tf.rotation_quat()).normalize());
                } else if *id == SKEL_HEAD {
                    *tf = TransformPod::from_glam(base_head_pos, combined_rot);
                }
            }
            for (bid, off) in [
                ("@role:face.lip_upper", Vec3::new(0.0, 0.0, 0.01)),
                ("@role:face.lip_lower", Vec3::new(0.0, 0.0, -0.01)),
                ("@role:face.lip_corner_l", Vec3::new(0.025, 0.004, 0.0)),
                ("@role:face.lip_corner_r", Vec3::new(-0.025, 0.004, 0.0)),
                ("@role:face.jaw", Vec3::new(0.0, 0.02, -0.03)),
                ("@role:face.tongue", Vec3::new(0.0, 0.02, -0.005)),
            ] {
                rb.push((
                    resolve_bone_id(bid),
                    TransformPod::from_glam(mouth_c + combined_rot * off, combined_rot),
                ));
            }
            bridge.set_actor_bones(h_recv, rb);
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            for actor in &mut world.actors {
                actor
                    .flags
                    .insert(backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE);
            }

            let mut cmds = Vec::new();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);

            let (mut next_sec, mut next_pri) = (Quat::IDENTITY, Quat::IDENTITY);
            for cmd in &cmds {
                if let SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    overrides,
                    ..
                } = cmd
                {
                    if *actor == h_recv && *clip_hash == head_aim_clip {
                        for ov in overrides {
                            if ov.bone_id == neck_id {
                                if let Some(r) = ov.local_rotation {
                                    next_sec = Quat::from_array(r).normalize();
                                }
                            } else if ov.bone_id == SKEL_HEAD {
                                if let Some(r) = ov.local_rotation {
                                    next_pri = Quat::from_array(r).normalize();
                                }
                            }
                        }
                    }
                }
            }
            applied_sec = next_sec;
            applied_pri = next_pri;
            head_angles_deg.push(Quat::IDENTITY.angle_between(next_pri).to_degrees());
        }

        // Verify steady monotonic rise without high-frequency sawtooth/Nyquist oscillation.
        let max_step_delta = head_angles_deg
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        let tail_jitter = head_angles_deg[25..]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            head_angles_deg.last().copied().unwrap_or(0.0) > 1.5,
            "expected cooperative head aim to engage (>1.5 deg), series={head_angles_deg:?}"
        );
        assert!(
            max_step_delta < 1.5,
            "head aim jumped too abruptly ({max_step_delta:.3} deg/tick): {head_angles_deg:?}"
        );
        assert!(
            tail_jitter < 0.25,
            "expected settled cooperative head aim with zero Nyquist jitter (<0.25 deg/tick), got {tail_jitter:.3}: {head_angles_deg:?}"
        );
    }

    #[test]
    fn downhill_slope_and_height_mismatch_keep_six_dof_effector_active_and_sum_pelvis_drop() {
        use backlot_bridge::{GameBridge, MockBridge, ProbeEntityKind, StampedCommand, TickId, WorldProbeHit};
        use crate::WillingnessResult;

        struct SlopeCtx;
        impl ActorContextView for SlopeCtx {
            fn tick(&self) -> TickId { 1 }
            fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> { Some(0.5) }
            fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> { None }
            fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool { false }
            fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 { 0.5 }
            fn evaluate_willingness(
                &self,
                _: EntityHandle,
                _: &[EntityHandle],
                _: &[InternedId],
            ) -> WillingnessResult {
                WillingnessResult { accepted: true, score: 1.0, reason_tag: 0 }
            }
        }

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.vs1-slope"
name = "VS1 Slope & Height Invariance"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[sockets.bottle_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.14, 0.0]
kind = "point"
entry_radius_m = 0.014

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.07, -0.02]
kind = "corridor"
entry_radius_m = 0.032
min_depth_m = 0.0
max_depth_m = 0.12

[[scenes]]
id = "slope_feed"
display_name = "Slope Feed"
entry_node = "engage"
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "engage"
duration_sec = 2.0
looping = true
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "bottle_tip"
  target_bone = "mouth_entry"
  max_cone_deg = 25.0
  min_depth_m = 0.0
  max_depth_m = 0.12
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse slope_feed");

        for (scale_label, init_scale, targ_scale, z_drop) in [
            ("tall_init_on_21cm_slope", 1.12_f32, 0.88_f32, -0.21_f32),
            ("short_init_on_25cm_slope", 0.86_f32, 1.14_f32, -0.25_f32),
        ] {
            let mut init_cmds = Vec::new();
            let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut init_cmds);
            let mut runner = SceneRunner::new(4);
            let mut bridge = MockBridge::new(1.0 / 60.0);

            let mut skel_init = SkeletonMetrics::preset_average();
            skel_init.pelvis_height_mm = (skel_init.pelvis_height_mm as f32 * init_scale) as u16;
            skel_init.shoulder_height_mm = (skel_init.shoulder_height_mm as f32 * init_scale) as u16;
            skel_init.arm_span_mm = (skel_init.arm_span_mm as f32 * init_scale) as u16;
            let mut skel_targ = SkeletonMetrics::preset_average();
            skel_targ.pelvis_height_mm = (skel_targ.pelvis_height_mm as f32 * targ_scale) as u16;
            skel_targ.shoulder_height_mm = (skel_targ.shoulder_height_mm as f32 * targ_scale) as u16;

            let init_root = TransformPod::IDENTITY;
            let targ_root = TransformPod::from_glam(
                Vec3::new(0.0, -0.52, z_drop),
                Quat::from_rotation_z(std::f32::consts::PI),
            );
            let h_init = bridge.spawn_actor(1, init_root, skel_init, false);
            let h_targ = bridge.spawn_actor(2, targ_root, skel_targ, false);
            let mut init_bones = default_biped_bones(init_root, skel_init);
            let shoulder_z = init_bones
                .iter()
                .find_map(|&(bid, tf)| (bid == SKEL_R_UPPER_ARM).then_some(tf.position_vec3().z))
                .unwrap_or(1.30);
            // Put initiator right hand at raised feeding height & contact approach depth (-0.10 m)
            // pointing toward `-Y` while displaced by the 21-25 cm slope + height mismatch.
            for (bid, tf) in &mut init_bones {
                if *bid == SKEL_R_HAND {
                    *tf = TransformPod::from_glam(
                        Vec3::new(0.0, -0.21, shoulder_z),
                        Quat::from_rotation_z(std::f32::consts::PI),
                    );
                }
            }
            let targ_bones = default_biped_bones(targ_root, skel_targ);
            bridge.set_actor_bones(h_init, init_bones);
            bridge.set_actor_bones(h_targ, targ_bones.clone());
            // Terrain sample drops initiator feet by -0.05 m (L0 terrain pelvis compensation).
            let foot_hit = |x: f32| WorldProbeHit {
                position: [x, 0.0, -0.05],
                normal: [0.0, 0.0, 1.0],
                distance: 0.05,
                hit_entity: None,
                entity_kind: ProbeEntityKind::default(),
                entity_transform: None,
                material_hash: 0,
            };
            let mut ground_probes = BTreeMap::new();
            ground_probes.insert(
                h_init,
                [None, None, Some(foot_hit(-0.10)), Some(foot_hit(0.10))],
            );

            let head_tf = targ_bones
                .iter()
                .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
                .unwrap();
            let mouth_entry_pos =
                head_tf.position_vec3() + head_tf.rotation_quat() * Vec3::new(0.0, -0.07, -0.02);
            let mouth_inward = head_tf.rotation_quat() * Vec3::Y;
            let expected_target =
                mouth_entry_pos + mouth_inward * (0.35_f32 * 0.12).clamp(0.015, 0.030);

            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), h_init);
            roles.insert("target".into(), h_targ);
            runner
                .start_scene(
                    &mut manager,
                    hash_canonical_str("acme.vs1-slope:slope_feed"),
                    roles,
                    None,
                    &mut init_cmds,
                )
                .expect("start scene");
            let stamped: Vec<_> = init_cmds
                .into_iter()
                .map(|command| StampedCommand { issued_tick: 0, command })
                .collect();
            bridge.execute_commands(0, &stamped);

            let mut world = WorldSnapshot::with_capacity(2, 48, 2, 1);
            bridge.capture_snapshot(1, &mut world);
            world.delta_sec = 1.0 / 60.0;
            let mut cmds = Vec::new();
            runner.tick_with_ground_probes(
                &world,
                &mut manager,
                &SlopeCtx,
                None,
                None,
                Some(&ground_probes),
                &mut cmds,
            );

            let eff = cmds.iter().find_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    target_world,
                    position_weight,
                    ..
                } if *actor == h_init && *source_bone_id == SKEL_R_HAND => {
                    Some((*target_world, *position_weight))
                }
                _ => None,
            });
            let (tw, pw) = eff.unwrap_or_else(|| {
                panic!("{scale_label}: SetSixDofEffector must stay active outside 15cm funnel!")
            });
            assert!(
                pw > 0.5,
                "{scale_label}: expected continuous 6-DoF effector weight > 0.5 on slope, got {pw:.3}"
            );
            let initial_tip_world =
                Vec3::new(0.0, -0.21, shoulder_z) + Quat::from_rotation_z(std::f32::consts::PI) * Vec3::new(0.0, 0.14, 0.0);
            let lead_dist = Vec3::from_array(tw).distance(mouth_entry_pos);
            let init_dist = initial_tip_world.distance(mouth_entry_pos);
            assert!(
                lead_dist < init_dist - 0.02,
                "{scale_label}: expected Hermite lead-in to advance smoothly toward mouth entry ({lead_dist:.3} m < {init_dist:.3} m)"
            );
            let _ = expected_target;

            // Verify L0 terrain pelvis drop isn't discarded when L2 emits a pelvis offset.
            let has_pelvis_drop = cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetPelvisOffset { actor, delta_world, .. }
                    if *actor == h_init && delta_world[2] < -0.02
            ));
            assert!(
                has_pelvis_drop,
                "{scale_label}: expected summed L0 terrain pelvis drop on {h_init:?}: {cmds:?}"
            );
        }
    }

    #[test]
    fn epic26_direct_touch_grab_and_xpbd_tether_drive_scene_runner_effectors() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};
        let manifest = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.epic26"
name = "Epic 26 Direct Touch QA"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "solo_hold"
display_name = "Solo Hold"
entry_node = "hold"

[[scenes.roles]]
slot = "actor"

[[scenes.nodes]]
id = "hold"
duration_sec = 4.0
looping = true
  [[scenes.nodes.clips]]
  role = "actor"
  anim_dict = "t@epic26"
  anim_clip = "hold"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let actor_h = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        bridge.set_actor_bones(actor_h, default_biped_bones(TransformPod::IDENTITY, skel));
        let mut roles = BTreeMap::new();
        roles.insert("actor".to_string(), actor_h);
        let scene_id = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.epic26:solo_hold"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start scene");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let tree_anchor = Vec3::new(0.0, -1.0, 1.2);
        assert!(runner.set_direct_touch_grab(
            scene_id,
            actor_h,
            SKEL_R_HAND,
            [0.35, -0.45, 1.25],
            1.0,
        ));
        assert!(runner.upsert_xpbd_tether(
            scene_id,
            XpbdTetherConstraint {
                id: 77,
                endpoint_a: TetherEndpoint::WorldPoint(tree_anchor),
                endpoint_b: TetherEndpoint::ActorBone {
                    actor: actor_h,
                    bone_id: SKEL_L_HAND,
                    inv_mass: 1.0,
                },
                max_length_m: 0.35,
                compliance: 0.0,
                unilateral_slack: true,
                visual_rope_slot: Some(1),
            },
        ));

        let mut world = WorldSnapshot::with_capacity(1, 32, 0, 0);
        let mut cmds = Vec::new();
        for tick_idx in 1..=3 {
            bridge.capture_snapshot(tick_idx, &mut world);
            world.delta_sec = 1.0 / 60.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        }

        let r_hand_eff = cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetSixDofEffector { actor, source_bone_id, position_weight, .. }
                if *actor == actor_h && *source_bone_id == SKEL_R_HAND && *position_weight > 0.9
        ));
        let l_hand_tether_eff = cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetSixDofEffector { actor, source_bone_id, target_world, position_weight, .. }
                if *actor == actor_h
                    && *source_bone_id == SKEL_L_HAND
                    && *position_weight > 0.9
                    && Vec3::from_array(*target_world).distance(tree_anchor) <= 0.351
        ));
        assert!(r_hand_eff, "Direct Touch grab must emit 6-DoF effector on SKEL_R_HAND");
        assert!(l_hand_tether_eff, "Taut XPBD tether must emit 6-DoF effector pulling SKEL_L_HAND within tether length");

        let tel = runner.tether_telemetry(scene_id);
        assert_eq!(tel.len(), 1);
        assert!(tel[0].taut);
        assert!(tel[0].distance_m <= 0.351);
        assert!(runner.remove_xpbd_tether(scene_id, 77));
    }

    #[test]
    fn epic26_bidirectional_momentum_transfer_propagates_to_opposing_actor() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};
        let manifest = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.epic26.momentum"
name = "Epic 26 Bidirectional Momentum QA"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "pair_contact"
display_name = "Pair Contact"
entry_node = "hold"

[[scenes.roles]]
slot = "actor_a"

[[scenes.roles]]
slot = "actor_b"

[[scenes.nodes]]
id = "hold"
duration_sec = 4.0
looping = true
  [[scenes.nodes.clips]]
  role = "actor_a"
  anim_dict = "t@epic26"
  anim_clip = "hold_a"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.clips]]
  role = "actor_b"
  anim_dict = "t@epic26"
  anim_clip = "hold_b"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let actor_a = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let a_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        let a_r_hand = a_bones
            .iter()
            .find(|(bid, _)| *bid == SKEL_R_HAND)
            .map(|(_, tf)| tf.position_vec3())
            .expect("actor_a r_hand");
        bridge.set_actor_bones(actor_a, a_bones);

        // Position actor_b so actor_b's spine sits ~10 cm from actor_a's rest right hand
        // (well within max_displacement_m = 0.45 m and the 0.14 m contact radius).
        let b_tf = TransformPod::from_glam(
            Vec3::new(a_r_hand.x, a_r_hand.y - 0.10, 0.0),
            glam::Quat::IDENTITY,
        );
        let actor_b = bridge.spawn_actor(2, b_tf, skel, false);
        let b_bones = default_biped_bones(b_tf, skel);
        let b_spine = b_bones
            .iter()
            .find(|(bid, _)| *bid == SKEL_SPINE3)
            .map(|(_, tf)| tf.position_vec3())
            .expect("actor_b spine3");
        bridge.set_actor_bones(actor_b, b_bones);

        let mut roles = BTreeMap::new();
        roles.insert("actor_a".to_string(), actor_a);
        roles.insert("actor_b".to_string(), actor_b);
        let scene_id = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.epic26.momentum:pair_contact"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start scene");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        // Drive actor_a's right hand straight toward actor_b's spine3 within 14 cm at >0.2 m/s.
        let hit_dir = (b_spine - a_r_hand).normalize_or_zero();
        let hit_target = (b_spine - hit_dir * 0.02).to_array();
        let imp = (hit_dir * 24.0).to_array();
        assert!(runner.set_direct_touch_grab(scene_id, actor_a, SKEL_R_HAND, hit_target, 3.0));
        assert!(runner.inject_direct_touch_impulse(
            scene_id,
            actor_a,
            SKEL_R_HAND,
            imp,
        ));

        let mut world = WorldSnapshot::with_capacity(2, 64, 0, 0);
        let mut cmds = Vec::new();
        let mut actor_b_effector_seen = false;
        for tick_idx in 1..=6 {
            bridge.capture_snapshot(tick_idx, &mut world);
            world.delta_sec = 1.0 / 60.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
            for cmd in &cmds {
                if let SceneCommand::SetSixDofEffector {
                    actor,
                    target_world,
                    position_weight,
                    ..
                } = cmd
                {
                    assert!(
                        target_world.iter().all(|v| v.is_finite()) && position_weight.is_finite(),
                        "momentum effector must stay finite: {cmd:?}"
                    );
                    if *actor == actor_b && *position_weight > 0.0 {
                        actor_b_effector_seen = true;
                    }
                }
            }
        }
        assert!(
            actor_b_effector_seen,
            "Actor A colliding hand velocity must inject bounded momentum impulse into Actor B's bones"
        );

        // High direct impulse (>18 N*s) must cleanly trigger Euphoria handoff without NaN.
        assert!(runner.inject_direct_touch_impulse(
            scene_id,
            actor_b,
            SKEL_SPINE3,
            [30.0, 0.0, 0.0],
        ));
        bridge.capture_snapshot(7, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        let euphoria_b = cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetEuphoriaStiffness { actor, stiffness, damping, .. }
                if *actor == actor_b && stiffness.is_finite() && damping.is_finite()
        ));
        assert!(
            euphoria_b,
            "High impulse on Actor B must emit SetEuphoriaStiffness on Actor B"
        );
    }

    #[test]
    fn non_looping_two_node_transition_never_dips_combined_clip_weight() {
        use backlot_bridge::GameBridge;
        let toml = r#"
schema_version = 1
[pack]
id = "acme.d3_crossfade"
name = "D3 Crossfade"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "two_stage"
display_name = "Two Stage"
entry_node = "stage_a"
allowed_anchors = ["open_ground"]
[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "stage_a"
duration_sec = 0.6
looping = false
posture_in = "standing"
posture_out = "standing"
[[scenes.nodes.clips]]
role = "initiator"
bclip_path = "clips/a.bclip"
bone_mask = "full"
blend_in_sec = 0.1
blend_out_sec = 0.2

[[scenes.nodes]]
id = "stage_b"
duration_sec = 0.6
looping = false
posture_in = "standing"
posture_out = "standing"
[[scenes.nodes.clips]]
role = "initiator"
bclip_path = "clips/b.bclip"
bone_mask = "full"
blend_in_sec = 0.2
blend_out_sec = 0.15

[[scenes.edges]]
from = "stage_a"
to = "stage_b"
trigger = "on_complete"
crossfade_sec = 0.2
"#;
        let pack = crate::manifest::parse_manifest_toml(toml).expect("valid pack");
        let mut init_cmds = Vec::new();
        let mut manager = crate::snapshot::ManifestManager::new(&[pack], &mut init_cmds);
        let mut clip_lib = BclipLibrary::new();
        let make_clip = |name: &str, yaw_rad: f32| {
            let rot = Quat::from_rotation_z(yaw_rad).to_array();
            Bclip {
                header: crate::bclip::BclipHeader {
                    version: crate::bclip::BCLIP_VERSION,
                    flags: BclipFlags::empty(),
                    fps: 30,
                    bone_count: 1,
                    frame_count: 19,
                    marker_count: 0,
                    reserved: 0,
                    duration_ms: 600,
                    clip_id_hash: hash_canonical_str(name),
                },
                tracks: vec![crate::bclip::BclipTrack {
                    bone_id: SKEL_SPINE2,
                    translations: None,
                    rotations: Some(vec![rot; 19]),
                }],
                root_motion: None,
                markers: Vec::new(),
            }
        };
        clip_lib.insert("clips/a.bclip", Arc::new(make_clip("clips/a.bclip", 0.0)));
        clip_lib.insert("clips/b.bclip", Arc::new(make_clip("clips/b.bclip", 0.6)));

        let mut bridge = backlot_bridge::MockBridge::new(1.0 / 30.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut world = WorldSnapshot::with_capacity(1, 32, 0, 0);
        bridge.capture_snapshot(0, &mut world);

        let mut runner = SceneRunner::default();
        let mut cmds = Vec::new();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        let scene_id = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.d3_crossfade:two_stage"),
                roles,
                None,
                &mut cmds,
            )
            .expect("scene should start");

        // Tick at 30 Hz across the entire 1.2s two-stage sequence (36 ticks).
        // After stage_a's initial 0.1s fade-in (tick >= 4) and before stage_b's final 0.15s
        // scene fade-out (tick <= 30), combined clip weight must never dip below 1.0.
        let mut saw_stage_b = false;
        let mut transition_tick = None;
        for tick in 1..=32u64 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 30.0;
            cmds.clear();
            runner.tick_with_clips(
                &world,
                &mut manager,
                &Stage2DummyCtx,
                None,
                Some(&clip_lib),
                &mut cmds,
            );
            let cur_node = runner
                .active
                .get(&scene_id)
                .map(|s| s.current_node_id.clone());
            if cur_node.as_deref() == Some("stage_b") {
                saw_stage_b = true;
                transition_tick.get_or_insert(tick);
            }
            if (5..=29).contains(&tick) {
                let mut clip_weight_sum = 0.0f32;
                let mut saw_clip_cmd = false;
                for cmd in &cmds {
                    if let SceneCommand::ApplyBonePoseOverrides {
                        actor: a,
                        additive: false,
                        weight,
                        ..
                    } = cmd
                    {
                        if *a == actor {
                            saw_clip_cmd = true;
                            clip_weight_sum += *weight;
                        }
                    }
                }
                assert!(saw_clip_cmd, "expected non-additive ApplyBonePoseOverrides at tick {tick}");
                assert!(
                    clip_weight_sum >= 0.999,
                    "combined clip weight dipped to {clip_weight_sum} at tick {tick} (node={cur_node:?}, transition_tick={transition_tick:?}, cmds={cmds:?})"
                );
            }
        }
        assert!(saw_stage_b, "scene must transition from stage_a into stage_b");
    }

    #[test]
    fn wave2_three_actor_dual_receiver_corridors_and_postures_stay_isolated() {
        use backlot_bridge::GameBridge;
        use crate::grounding::compute_posture_surface_support;

        // F3: Verify Supine, AllFours, and SideLying produce upright-entity root-tilt plans
        // with positive clearance above a raised 0.55 m bed surface.
        let skel = SkeletonMetrics::preset_average();
        for posture in [
            PostureState::Supine,
            PostureState::AllFours,
            PostureState::SideLying,
        ] {
            let plan = compute_posture_surface_support(posture, skel, 0.55);
            assert!(plan.pelvis_target_z_rel_root_m > 0.65, "{posture:?}: {plan:?}");
            assert!(!plan.support_bones.is_empty());
            let base = crate::pose_eval::posture_base_pose_overrides(skel, posture);
            assert!(!base.is_empty());
        }

        // F2: 3-actor scene where initiator drives two separate receivers that BOTH use
        // `mouth_entry` — composite corridor keying must keep both receivers independent.
        let toml = r#"
schema_version = 1
[pack]
id = "acme.wave2-trio"
name = "Wave 2 Trio"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
kind = "corridor"
offset_local = [0.0, -0.09, -0.02]
rotation_deg = [0.0, 0.0, 0.0]
entry_radius_m = 0.03
max_depth_m = 0.14

[[scenes]]
id = "trio_scene"
display_name = "Trio"
entry_node = "hold"
allowed_anchors = ["open_ground"]
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
gaze_target = "receiver_b"
[[scenes.roles]]
slot = "receiver_a"
[[scenes.roles]]
slot = "receiver_b"

[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
looping = true
posture_in = "supine"
posture_out = "supine"
clips = []
[[scenes.nodes.contact_anchors]]
kind = "corridor_align"
source_role = "initiator"
source_bone = "SKEL_L_Hand"
target_role = "receiver_a"
target_bone = "mouth_entry"
[[scenes.nodes.contact_anchors]]
kind = "corridor_align"
source_role = "initiator"
source_bone = "SKEL_R_Hand"
target_role = "receiver_b"
target_bone = "mouth_entry"
"#;
        let pack = crate::manifest::parse_manifest_toml(toml).expect("valid trio pack");
        let mut init_cmds = Vec::new();
        let mut manager = crate::snapshot::ManifestManager::new(&[pack], &mut init_cmds);
        let mut bridge = backlot_bridge::MockBridge::new(1.0 / 30.0);
        let init_h = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        let recv_a = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.45, -0.55, 0.0), Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
            false,
        );
        let recv_b = bridge.spawn_actor(
            3,
            TransformPod::from_glam(Vec3::new(-0.45, -0.55, 0.0), Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
            false,
        );
        let mut world = WorldSnapshot::with_capacity(3, 96, 0, 0);
        bridge.capture_snapshot(0, &mut world);

        let mut runner = SceneRunner::default();
        let mut cmds = Vec::new();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), init_h);
        roles.insert("receiver_a".to_string(), recv_a);
        roles.insert("receiver_b".to_string(), recv_b);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.wave2-trio:trio_scene"),
                roles,
                None,
                &mut cmds,
            )
            .expect("trio scene starts");
        for tick in 1..=5u64 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 30.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        }
        let tel_a = runner.corridor_telemetry_for_pair(sid, init_h, recv_a, "mouth_entry");
        let tel_b = runner.corridor_telemetry_for_pair(sid, init_h, recv_b, "mouth_entry");
        assert!(tel_a.is_some(), "receiver_a corridor telemetry must be tracked");
        assert!(tel_b.is_some(), "receiver_b corridor telemetry must be tracked");
        assert_eq!(
            runner.all_corridor_telemetry(sid).len(),
            2,
            "both receivers sharing `mouth_entry` must remain distinct in telemetry"
        );
        // F6: Verify neck, breast, and glute proxy parts exist on ActorBodyVolume.
        let rig = ActorRigPose {
            role: "initiator".to_string(),
            actor: init_h,
            root: TransformPod::IDENTITY,
            posture: PostureState::Standing,
            bones: default_biped_bones(TransformPod::IDENTITY, skel),
            ik_pins_applied: Vec::new(),
            pelvis_offset_m: [0.0; 3],
        };
        let vol = resolve_body_volume_for_actor(&rig, skel, None, GarmentRefitMode::Natural, None);
        assert!(vol.ellipsoid_by_name("l_breast").is_some());
        assert!(vol.ellipsoid_by_name("r_glute").is_some());
        assert!(vol.capsule_by_name("neck").is_some());
        let _self_hits = crate::body_proxy::check_actor_self_collisions(&vol);
    }

    const GARMENT_GATE_SCENE: &str = r#"
schema_version = 1
[pack]
id = "acme.wave3-garment-gate"
name = "Wave 3 Garment Gate"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvis_corridor]
parent_bone = "SKEL_Pelvis"
proxy_part = "pelvis"
kind = "corridor"
offset_local = [0.0, -0.05, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
entry_radius_m = 0.03
max_depth_m = 0.14
max_stretch_ratio = 1.65

[[scenes]]
id = "garment_gate_scene"
display_name = "Garment Gate"
entry_node = "hold"
allowed_anchors = ["open_ground"]
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "receiver"

[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
looping = true
clips = []
[[scenes.nodes.contact_anchors]]
kind = "corridor_align"
source_role = "initiator"
source_bone = "SKEL_Pelvis"
target_role = "receiver"
target_bone = "pelvis_corridor"
"#;

    #[test]
    fn generated_garment_probe_measures_rotated_live_zipper_point() {
        use backlot_bridge::GameBridge;
        let skel = SkeletonMetrics::preset_average();
        let toml = GARMENT_GATE_SCENE.replace("source_bone = \"SKEL_Pelvis\"", "source_bone = \"garment:zipper\"");
        let pack = crate::manifest::parse_manifest_toml(&toml).expect("valid pack");
        let mut cmds = Vec::new();
        let mut manager = crate::snapshot::ManifestManager::new(&[pack], &mut cmds);
        let mut bridge = backlot_bridge::MockBridge::new(1.0 / 30.0);
        let src = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        let dst = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);
        let mut runner = SceneRunner::default();
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.wave3-garment-gate:garment_gate_scene"),
                BTreeMap::from([("initiator".to_string(), src), ("receiver".to_string(), dst)]),
                None,
                &mut cmds,
            )
            .expect("scene starts");

        let point = standard_garment_socket("garment:zipper", skel, 0.0).unwrap();
        let spine = resolve_bone_id(&point.parent_bone);
        let offset = Vec3::from_array(point.offset_local);
        let entry = Vec3::new(0.0, -0.05, 1.0);
        let live_rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let live = entry + 0.04 * Vec3::Y - live_rot * offset;
        let authored = entry + 0.02 * Vec3::Y - offset;
        bridge.set_actor_bones(src, vec![(spine, TransformPod::from_glam(live, live_rot))]);
        bridge.set_actor_bones(dst, vec![(resolve_bone_id("SKEL_Pelvis"), TransformPod::from_glam(Vec3::Z, Quat::IDENTITY))]);
        let mut world = WorldSnapshot::with_capacity(2, 64, 0, 0);
        bridge.capture_snapshot(1, &mut world);
        let start = world.pre_ik_bones.len() as u32;
        world.pre_ik_bones.push((spine, TransformPod::from_glam(authored, Quat::IDENTITY)));
        for actor in &mut world.actors {
            actor.flags.insert(backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE);
            if actor.handle == src {
                actor.pre_ik_bone_slice = (start, 1);
            }
        }
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        let tel = runner.corridor_telemetry_for_pair(sid, src, dst, "pelvis_corridor").unwrap();
        assert!(tel.entry_contact && (tel.depth_m - 0.04).abs() < 1e-5, "{tel:?}");
        assert!(tel.radial_offset_m.iter().all(|v| v.abs() < 1e-5));
    }

    #[test]
    fn wave3_f13_worn_garment_gates_pelvic_corridor_until_removed() {
        use backlot_bridge::GameBridge;
        let skel = SkeletonMetrics::preset_average();
        let toml = GARMENT_GATE_SCENE;
        let pack = crate::manifest::parse_manifest_toml(toml).expect("valid pack");
        let mut init_cmds = Vec::new();
        let mut manager = crate::snapshot::ManifestManager::new(&[pack], &mut init_cmds);
        let mut bridge = backlot_bridge::MockBridge::new(1.0 / 30.0);
        let init_h = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        let recv_h = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, -0.02, 0.0), Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
            false,
        );
        let mut world = WorldSnapshot::with_capacity(2, 64, 0, 0);
        bridge.capture_snapshot(0, &mut world);

        let mut runner = SceneRunner::default();
        let mut cmds = Vec::new();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), init_h);
        roles.insert("receiver".to_string(), recv_h);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.wave3-garment-gate:garment_gate_scene"),
                roles,
                None,
                &mut cmds,
            )
            .expect("scene starts");

        // Mark receiver's Bottom garment as Worn -> blocks PelvisLower corridor engagement.
        runner
            .active
            .get_mut(&sid)
            .expect("active scene")
            .actor_garments
            .entry(recv_h)
            .or_default()
            .insert(GarmentSlot::Bottom, (GarmentState::Worn, 0, 0, 4.0));
        for tick in 1..=3u64 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 30.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        }
        let blocked_tel = runner
            .corridor_telemetry_for_pair(sid, init_h, recv_h, "pelvis_corridor")
            .expect("telemetry emitted while blocked");
        assert!(
            !blocked_tel.entry_contact
                && !blocked_tel.is_sliding
                && blocked_tel.impact_impulse == 0.0
                && blocked_tel.rub_intensity == 0.0
                && blocked_tel.radial_strain == 0.0
                && blocked_tel.capture_state == crate::corridor::CorridorCaptureState::Missed,
            "Worn Bottom garment must gate PelvisLower corridor engagement, got {:?}",
            blocked_tel
        );

        // Removing Bottom garment opens the corridor cleanly.
        runner
            .active
            .get_mut(&sid)
            .expect("active scene")
            .actor_garments
            .entry(recv_h)
            .or_default()
            .insert(GarmentSlot::Bottom, (GarmentState::Removed, 0, 0, 0.0));
        for tick in 4..=6u64 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 30.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        }
        let open_tel = runner
            .corridor_telemetry_for_pair(sid, init_h, recv_h, "pelvis_corridor")
            .expect("telemetry emitted after removal");
        assert_ne!(
            open_tel.capture_state,
            crate::corridor::CorridorCaptureState::Missed,
            "Removing Bottom garment must unlock PelvisLower corridor capture, got {:?}",
            open_tel
        );
    }

    #[test]
    fn pre_ik_corridor_stability_across_120_ticks_and_pelvis_dedup() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let manifest = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.pre-ik-120"
name = "Pre-IK 120-Tick Stability"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[sockets.hand_probe]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.14, 0.0]
kind = "point"
entry_radius_m = 0.014
compliance = 0.0

[sockets.pelvis_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.10, 0.0]
kind = "chain"
chain_bones = ["AUX_genital_01", "AUX_genital_02"]
entry_radius_m = 0.020
segment_radii_m = [0.020, 0.018]
segment_lengths_m = [0.05, 0.05]
compliance = 0.5

[sockets.mouth_corridor]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.0

[sockets.pelvic_corridor]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "pelvis.corridor_entry"
kind = "corridor"
entry_radius_m = 0.020
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.5

[[scenes]]
id = "pre_ik_test"
display_name = "Pre-IK Test"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 4.0
looping = true
  [[scenes.nodes.contact_anchors]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "hand_probe"
  target_bone = "mouth_corridor"
  max_cone_deg = 35.0
  min_depth_m = 0.0
  max_depth_m = 0.12
  [[scenes.nodes.contact_anchors]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "pelvis_probe"
  target_bone = "pelvic_corridor"
  max_cone_deg = 35.0
  min_depth_m = 0.0
  max_depth_m = 0.12
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .expect("parse pre_ik manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let init_root = TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI));
        let targ_root = TransformPod::from_glam(Vec3::new(0.0, 0.36, 0.0), Quat::IDENTITY);
        let h_init = bridge.spawn_actor(1, init_root, skel, false);
        let h_targ = bridge.spawn_actor(2, targ_root, skel, false);

        let targ_bones = default_biped_bones(targ_root, skel);
        let head_tf = targ_bones.iter().find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf)).unwrap();
        let mouth_world = head_tf.position_vec3() + head_tf.rotation_quat() * Vec3::new(0.0, -0.09, -0.02);
        let mut pre_init_bones = default_biped_bones(init_root, skel);
        for (id, tf) in &mut pre_init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(mouth_world + Vec3::new(0.02, -0.10, 0.01), Quat::from_rotation_z(15.0_f32.to_radians()));
            }
        }
        // Perturb `world.bones` strongly so only a runner truly reading `pre_ik_bones_for` stays invariant!
        let mut perturbed_bones = pre_init_bones.clone();
        for (id, tf) in &mut perturbed_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(mouth_world + Vec3::new(0.40, 0.25, 0.30), Quat::IDENTITY);
            }
        }
        bridge.set_actor_bones(h_init, perturbed_bones);
        bridge.set_actor_bones(h_targ, targ_bones.clone());

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        runner
            .start_scene(&mut manager, hash_canonical_str("acme.pre-ik-120:pre_ik_test"), roles, None, &mut init_cmds)
            .expect("start scene");
        let stamped: Vec<_> = init_cmds.into_iter().map(|command| StampedCommand { issued_tick: 0, command }).collect();
        bridge.execute_commands(0, &stamped);

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        let mut hand_targets = Vec::with_capacity(120);
        for tick in 1..=120u64 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            let pre_start = world.pre_ik_bones.len() as u32;
            world.pre_ik_bones.extend_from_slice(&pre_init_bones);
            let pre_len = pre_init_bones.len() as u16;
            let t_start = world.pre_ik_bones.len() as u32;
            world.pre_ik_bones.extend_from_slice(&targ_bones);
            let t_len = targ_bones.len() as u16;
            for actor in &mut world.actors {
                actor.flags.insert(backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE);
                if actor.handle == h_init {
                    actor.pre_ik_bone_slice = (pre_start, pre_len);
                } else if actor.handle == h_targ {
                    actor.pre_ik_bone_slice = (t_start, t_len);
                }
            }
            let mut cmds = Vec::new();
            runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
            let (tw, pw) = cmds
                .iter()
                .rev()
                .find_map(|c| match c {
                    SceneCommand::SetSixDofEffector {
                        actor,
                        source_bone_id,
                        target_world,
                        position_weight,
                        ..
                    } if *actor == h_init && *source_bone_id == SKEL_R_HAND => {
                        Some((Vec3::from_array(*target_world), *position_weight))
                    }
                    _ => None,
                })
                .expect("hand SetSixDofEffector must emit");
            assert!(
                (pw - 1.0).abs() < 1e-4,
                "tick {tick}: expected uncapped position_weight == 1.0, got {pw:.4}"
            );
            hand_targets.push(tw);

            // Pelvis translation must be deduplicated (`position_weight == 0.0` on SetSixDofEffector
            // when `allow_pelvis_split` already routes translation through `SetPelvisOffset`).
            if let Some(pelvis_pw) = cmds.iter().rev().find_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    position_weight,
                    ..
                } if *actor == h_init && *source_bone_id == SKEL_PELVIS => Some(*position_weight),
                _ => None,
            }) {
                assert!(
                    pelvis_pw == 0.0,
                    "tick {tick}: SKEL_Pelvis SetSixDofEffector must have position_weight == 0.0 when allow_pelvis_split is active, got {pelvis_pw}"
                );
            }
        }
        let max_tail_drift = hand_targets[60..]
            .windows(2)
            .map(|w| w[1].distance(w[0]))
            .fold(0.0_f32, f32::max);
        assert!(
            max_tail_drift < 1e-4,
            "120-tick pre-IK steady state must have zero drift/oscillation (< 0.1 mm/tick), got {max_tail_drift:.5} m"
        );
    }

    #[test]
    fn epic34_phase1_kinematic_shell_engages_and_drops_immediately_on_damage() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.epic34-p1"
name = "Epic34 Phase1 Shell"
version = "0.1.0"
[assets]
anim_dicts = ["a@p1"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "shell_pair"
display_name = "Shell Pair"
entry_node = "hold"
[scenes.approach]
pair_align_facing = true
pair_separation_m = 0.45
warp_duration_sec = 0.25
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@p1"
  anim_clip = "c_a"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.30
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "a@p1"
  anim_clip = "c_b"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.30
"#,
        )
        .expect("parse epic34 p1 manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_a = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_b = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, -0.45, 0.0), Quat::IDENTITY),
            skel,
            false,
        );
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_a);
        roles.insert("target".into(), h_b);
        let _sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.epic34-p1:shell_pair"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);

        // Candidate B1 shell must engage for BOTH actors BEFORE any root transform on entry.
        let first_shell_idx = cmds
            .iter()
            .position(|c| {
                matches!(
                    c,
                    SceneCommand::SetKinematicSceneShell {
                        enabled: true,
                        disable_native_ik: true,
                        ..
                    }
                )
            })
            .expect("Candidate B1 SetKinematicSceneShell(enabled=true) must emit on entry");
        if let Some(first_root_idx) = cmds
            .iter()
            .position(|c| matches!(c, SceneCommand::SetActorRootTransform { .. }))
        {
            assert!(
                first_shell_idx < first_root_idx,
                "SetKinematicSceneShell(enabled=true) must precede SetActorRootTransform"
            );
        }
        for h in [h_a, h_b] {
            assert!(
                cmds.iter().any(|c| matches!(
                    c,
                    SceneCommand::SetKinematicSceneShell {
                        actor,
                        enabled: true,
                        disable_native_ik: true,
                    } if *actor == h
                )),
                "actor {h:?} must receive SetKinematicSceneShell(enabled=true)"
            );
        }
        let step1: Vec<_> = cmds
            .iter()
            .cloned()
            .map(|command| StampedCommand {
                issued_tick: 1,
                command,
            })
            .collect();
        bridge.execute_commands(1, &step1);
        assert!(bridge.is_kinematic_shell_active(h_a));
        assert!(bridge.is_kinematic_shell_active(h_b));

        // Simulate bullet/melee hit on actor A (`health_norm: 1.0 -> 0.85`): smart interruptible
        // lock must abort in 1 tick with ZERO fade delay and release both kinematic shells!
        bridge.capture_snapshot(2, &mut world);
        world.delta_sec = 1.0 / 60.0;
        for a in &mut world.actors {
            if a.handle == h_a {
                a.health_norm = 0.85;
            }
        }
        cmds.clear();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        assert_eq!(runner.active_count(), 0, "damage must abort scene in 1 tick");
        assert_eq!(
            runner.active_fading_release_count(),
            0,
            "damage abort must be instant (zero fade delay)"
        );
        for h in [h_a, h_b] {
            assert!(
                cmds.iter().any(|c| matches!(
                    c,
                    SceneCommand::SetKinematicSceneShell {
                        actor,
                        enabled: false,
                        disable_native_ik: false,
                    } if *actor == h
                )),
                "actor {h:?} must release SetKinematicSceneShell(enabled=false) on damage abort"
            );
        }
        let step2: Vec<_> = cmds
            .iter()
            .cloned()
            .map(|command| StampedCommand {
                issued_tick: 2,
                command,
            })
            .collect();
        bridge.execute_commands(2, &step2);
        assert!(!bridge.is_kinematic_shell_active(h_a));
        assert!(!bridge.is_kinematic_shell_active(h_b));
    }

    #[test]
    fn epic34_phase1_scenario_extraction_yields_one_tick_then_enters_cleanly() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.epic34-ext"
name = "Epic34 Extract"
version = "0.1.0"
[assets]
anim_dicts = ["a@ext"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "open_pair"
display_name = "Open Pair"
entry_node = "hold"
allowed_anchors = ["open_ground"]
[scenes.approach]
pair_align_facing = true
pair_separation_m = 0.55
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@ext"
  anim_clip = "c_a"
  bone_mask = "full"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "a@ext"
  anim_clip = "c_b"
  bone_mask = "full"
"#,
        )
        .expect("parse extract manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_a = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        // Seat NPC B facing `+Y` (toward Arthur) so the front-normal `+0.55 m` step-out places it
        // exactly at the stage separation from Arthur: no Stage-1 walk is needed afterwards.
        let stage_sep = (0.55 + compute_pair_torso_separation_delta_m(skel, skel)).clamp(0.15, 2.50);
        let h_b = bridge.spawn_actor(
            2,
            TransformPod::from_glam(
                Vec3::new(0.0, -(stage_sep + 0.55), 0.0),
                Quat::from_rotation_z(std::f32::consts::PI),
            ),
            skel,
            false,
        );
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_a);
        roles.insert("target".into(), h_b);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.epic34-ext:open_pair"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        // Tick 1: NPC B is seated/prop-attached -> emits ExtractFromScenario and yields 1 tick.
        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        for a in &mut world.actors {
            if a.handle == h_b {
                a.flags
                    .insert(ActorStateFlags::USING_SCENARIO | ActorStateFlags::ATTACHED_TO_PROP);
            }
        }
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::ExtractFromScenario {
                    actor,
                    step_out_pos: Some(_),
                    ..
                } if *actor == h_b
            )),
            "tick 1 must emit atomic ExtractFromScenario with step_out_pos for attached NPC"
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, SceneCommand::SetKinematicSceneShell { .. })),
            "tick 1 must yield 1 tick before engaging Candidate B1 shell"
        );
        let step1: Vec<_> = cmds
            .iter()
            .cloned()
            .map(|command| StampedCommand {
                issued_tick: 1,
                command,
            })
            .collect();
        bridge.execute_commands(1, &step1);
        assert_eq!(bridge.scenario_extraction_count(h_b), 1);

        // Tick 2: NPC B is now clear -> transitions cleanly to Playing & engages shell without re-extracting.
        bridge.capture_snapshot(2, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, SceneCommand::ExtractFromScenario { .. })),
            "tick 2 must not emit duplicate ExtractFromScenario"
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetKinematicSceneShell {
                    actor,
                    enabled: true,
                    ..
                } if *actor == h_b
            )),
            "tick 2 must enter Playing and engage Candidate B1 shell for scene {sid}"
        );
    }

    #[test]
    fn epic34_phase1_contextual_bench_ignores_prop_obb_and_boxed_in_declines() {
        use backlot_bridge::mock::MockObstacle;
        use backlot_bridge::perception::{ObstacleKind, PerceivedAffordance};
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.epic34-stage"
name = "Epic34 Staging"
version = "0.1.0"
[assets]
anim_dicts = ["a@st"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "bench_pair"
display_name = "Bench Pair"
entry_node = "hold"
allowed_anchors = ["bench", "open_ground"]
[scenes.approach]
pair_align_facing = true
pair_separation_m = 0.65
warp_duration_sec = 0.25
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@st"
  anim_clip = "c_a"
  bone_mask = "full"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "a@st"
  anim_clip = "c_b"
  bone_mask = "full"

[[scenes]]
id = "open_only"
display_name = "Open Only"
entry_node = "hold"
allowed_anchors = ["open_ground"]
[scenes.approach]
pair_align_facing = true
pair_separation_m = 0.65
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@st"
  anim_clip = "c_a"
  bone_mask = "full"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "a@st"
  anim_clip = "c_b"
  bone_mask = "full"
"#,
        )
        .expect("parse staging manifest");

        // Part A: Contextual bench staging must ignore the matched bench's own OBB!
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let bench_ent = EntityHandle::new(888, 1);
        bridge.set_mock_obstacles(vec![MockObstacle::new(
            ObstacleKind::Furniture,
            [0.0, 0.0, 0.45],
            [0.75, 0.35, 0.45],
        )
        .with_entity(bench_ent)]);
        let skel = SkeletonMetrics::preset_average();
        let h_a = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, -0.50, 0.0), Quat::IDENTITY),
            skel,
            false,
        );
        let h_b = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_a);
        roles.insert("target".into(), h_b);
        let _sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.epic34-stage:bench_pair"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("bench scene starts");
        let stamped: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        world.world_perception.affordances.push(PerceivedAffordance {
            id: 77,
            kind: "bench".to_string(),
            edge_world: [0.0, 0.0, 0.48],
            normal: [0.0, -1.0, 0.0],
            height_above_ground_m: 0.48,
            span_m: 1.50,
            free_depth_m: 1.40,
            parent_entity: Some(bench_ent),
        });
        for a in &mut world.actors {
            if a.handle == h_b {
                a.flags
                    .insert(ActorStateFlags::USING_SCENARIO | ActorStateFlags::ATTACHED_TO_PROP);
            }
        }
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);
        assert_eq!(runner.active_count(), 1, "contextual bench scene must stay active");
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, SceneCommand::ExtractFromScenario { .. })),
            "contextual bench scene must keep seated anchor actor on bench"
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetKinematicSceneShell { enabled: true, .. }
            )),
            "contextual bench scene must enter Playing immediately with bench OBB ignored"
        );

        // Part B: Boxed-in clutter covering the full 6.0 m search radius must decline cleanly.
        let mut runner_box = SceneRunner::new(4);
        let mut bridge_box = MockBridge::new(1.0 / 60.0);
        bridge_box.set_mock_obstacles(vec![MockObstacle::new(
            ObstacleKind::Wall,
            [0.0, 0.0, 1.0],
            [7.5, 7.5, 1.5],
        )]);
        let b_a = bridge_box.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let b_b = bridge_box.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, -0.60, 0.0), Quat::IDENTITY),
            skel,
            false,
        );
        let mut roles_box = BTreeMap::new();
        roles_box.insert("initiator".into(), b_a);
        roles_box.insert("target".into(), b_b);
        let mut box_init = Vec::new();
        let _sid_box = runner_box
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.epic34-stage:open_only"),
                roles_box,
                None,
                &mut box_init,
            )
            .expect("boxed scene starts before pre-flight decline");
        let st_box: Vec<_> = box_init
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge_box.execute_commands(0, &st_box);
        let mut world_box = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge_box.capture_snapshot(1, &mut world_box);
        world_box.delta_sec = 1.0 / 60.0;
        let mut cmds_box = Vec::new();
        runner_box.tick(&mut manager, &world_box, &Stage2DummyCtx, &mut cmds_box);
        assert_eq!(
            runner_box.active_count(),
            0,
            "boxed-in clutter within 6.0 m must decline cleanly before Stage 2"
        );
        assert!(
            !cmds_box
                .iter()
                .any(|c| matches!(c, SceneCommand::SetKinematicSceneShell { enabled: true, .. })),
            "declined scene must never engage Candidate B1 shell"
        );
    }

    #[test]
    fn epic34_phase2_runner_emits_pre_expression_ik_with_zero_forearm_twist_and_clean_teardown() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand};

        let pack = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.epic34-p2"
name = "Epic34 Phase2 PreExpr IK"
version = "0.1.0"
[assets]
anim_dicts = ["a@p2"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "arm_reach"
display_name = "Arm Reach"
entry_node = "hold"
[scenes.approach]
pair_align_facing = true
pair_separation_m = 0.65
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@p2"
  anim_clip = "c_a"
  bone_mask = "full"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "a@p2"
  anim_clip = "c_b"
  bone_mask = "full"
  [[scenes.nodes.effectors]]
  source_role = "initiator"
  source_bone = "SKEL_R_Hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Head"
  align_mode = "align_normal"
  position_weight_curve = [[0.0, 1.0], [1.0, 1.0]]
  orientation_weight_curve = [[0.0, 1.0], [1.0, 1.0]]
"#,
        )
        .expect("parse p2 manifest");

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_a = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let h_b = bridge.spawn_actor(
            2,
            TransformPod::from_glam(
                Vec3::new(0.0, -0.55, 0.0),
                Quat::from_rotation_z(std::f32::consts::PI),
            ),
            skel,
            false,
        );
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_a);
        roles.insert("target".into(), h_b);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.epic34-p2:arm_reach"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let st0: Vec<_> = init_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &st0);

        let mut world = WorldSnapshot::with_capacity(2, 64, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &Stage2DummyCtx, &mut cmds);

        let pre_expr_ovs = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    bone_mask,
                    additive: false,
                    weight,
                    overrides,
                } if *actor == h_a
                    && *clip_hash == PRE_EXPR_IK_CLIP_HASH
                    && *bone_mask == PRE_EXPR_IK_MASK_HASH
                    && *weight > 0.99 =>
                {
                    Some(overrides)
                }
                _ => None,
            })
            .expect("runner must emit Stage-1 PRE_EXPR_IK_CLIP_HASH overrides for right arm");
        assert!(
            pre_expr_ovs.iter().any(|o| o.bone_id == SKEL_R_UPPER_ARM)
                && pre_expr_ovs.iter().any(|o| o.bone_id == SKEL_R_FOREARM)
                && pre_expr_ovs.iter().any(|o| o.bone_id == SKEL_R_HAND),
            "PRE_EXPR_IK must emit SKEL_R_UpperArm, SKEL_R_Forearm, and SKEL_R_Hand"
        );

        // Teardown must zero PRE_EXPR_IK_CLIP_HASH cleanly with zero leaks.
        cmds.clear();
        assert!(runner.abort_scene(&mut manager, sid, &mut cmds));
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    bone_mask,
                    weight,
                    ..
                } if *actor == h_a
                    && *clip_hash == PRE_EXPR_IK_CLIP_HASH
                    && *bone_mask == PRE_EXPR_IK_MASK_HASH
                    && *weight == 0.0
            )),
            "abort must emit zero-weight cleanup for PRE_EXPR_IK_CLIP_HASH"
        );
    }

    #[test]
    fn island_base_layer_selection_prefers_the_pelvis_owner_regardless_of_mask_order() {
        let actor = EntityHandle::new(77, 1);
        let other = EntityHandle::new(78, 1);
        let layer = |actor: EntityHandle, clip_hash: InternedId, bone_mask: InternedId, additive: bool, bones: &[u16]| {
            EmittedBclipLayer {
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight: 0.5,
                blend_out_sec: 0.0,
                overrides: bones
                    .iter()
                    .map(|&bone_id| BonePoseOverride {
                        bone_id,
                        local_translation: None,
                        local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                        local_scale: None,
                        weight: 1.0,
                    })
                    .collect(),
            }
        };
        const OVERLAY_CLIP: InternedId = 1001;
        const BASE_CLIP: InternedId = 1002;
        // The arm overlay drives more bones than the base and, in the first ordering, also sorts
        // first: "first non-additive match" used to hand the solver the overlay as its base pose.
        for (overlay_mask, base_mask) in [(10u64, 20u64), (20, 10)] {
            let mut layers: BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer> = BTreeMap::new();
            layers.insert(
                (actor, overlay_mask),
                layer(
                    actor,
                    OVERLAY_CLIP,
                    overlay_mask,
                    false,
                    &[SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_L_UPPER_ARM],
                ),
            );
            layers.insert(
                (actor, base_mask),
                layer(actor, BASE_CLIP, base_mask, false, &[SKEL_PELVIS, SKEL_SPINE0]),
            );
            // Never eligible: additive, the solver's own layer, another actor's base.
            layers.insert((actor, 5), layer(actor, 1003, 5, true, &[SKEL_PELVIS, SKEL_SPINE0, SKEL_SPINE1]));
            layers.insert((actor, 6), layer(actor, PRE_EXPR_IK_CLIP_HASH, 6, false, &[SKEL_PELVIS]));
            layers.insert((other, 1), layer(other, 1004, 1, false, &[SKEL_PELVIS]));
            let chosen = SceneRunner::select_island_base_layer(&layers, actor).expect("base layer");
            assert_eq!(
                chosen.clip_hash, BASE_CLIP,
                "overlay_mask={overlay_mask} base_mask={base_mask}: the pelvis-owning clip is the base"
            );
        }
        // Without a pelvis owner the layer driving the most bones wins, again in either order.
        for (small_mask, big_mask) in [(10u64, 20u64), (20, 10)] {
            let mut layers: BTreeMap<(EntityHandle, InternedId), EmittedBclipLayer> = BTreeMap::new();
            layers.insert((actor, small_mask), layer(actor, OVERLAY_CLIP, small_mask, false, &[SKEL_R_HAND]));
            layers.insert(
                (actor, big_mask),
                layer(actor, BASE_CLIP, big_mask, false, &[SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2]),
            );
            let chosen = SceneRunner::select_island_base_layer(&layers, actor).expect("base layer");
            assert_eq!(chosen.clip_hash, BASE_CLIP);
        }
        assert!(SceneRunner::select_island_base_layer(&BTreeMap::new(), actor).is_none());
    }

    #[test]
    fn epic34_phase4_zero_effector_thrash_and_single_reconciled_pelvis_offset_per_tick() {
        let h_a = EntityHandle::new(501, 1);
        let h_other_scene = EntityHandle::new(502, 1);

        // 1) `reconcile_active_effectors` must NEVER emit spurious zero-weight commands for
        // effectors re-emitted on the current tick (corridors / DirectTouch / XpbdTether), while
        // still cleanly zeroing genuinely disengaged effectors once.
        let mut active_eff: BTreeSet<(EntityHandle, u16)> =
            [(h_a, SKEL_R_HAND), (h_a, SKEL_L_HAND)].into_iter().collect();
        let tick_eff: BTreeSet<(EntityHandle, u16)> = [(h_a, SKEL_R_HAND)].into_iter().collect();
        let mut cmds = Vec::new();
        SceneRunner::reconcile_active_effectors(&mut active_eff, &tick_eff, &mut cmds);
        assert_eq!(active_eff, tick_eff);
        let zeroed: Vec<u16> = cmds
            .iter()
            .filter_map(|c| match c {
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    position_weight,
                    orientation_weight,
                    ..
                } if *actor == h_a && *position_weight == 0.0 && *orientation_weight == 0.0 => {
                    Some(*source_bone_id)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            zeroed,
            vec![SKEL_L_HAND],
            "only disengaged SKEL_L_HAND should be zeroed; active SKEL_R_HAND must have zero thrash"
        );

        // 2) `merge_pelvis_offset_cmd` must:
        //    - never touch an earlier scene's command before `scene_cmds_start`,
        //    - replace a mid-tick zero-clear in-place (zero zero-then-reemit thrash), and
        //    - accumulate companion + corridor + grounding deltas into ONE SetPelvisOffset per tick.
        cmds.clear();
        cmds.push(SceneCommand::SetPelvisOffset {
            actor: h_a,
            delta_world: [0.0, 0.0, 0.50],
            weight: 1.0,
        });
        let scene_cmds_start = cmds.len();
        cmds.push(SceneCommand::SetPelvisOffset {
            actor: h_a,
            delta_world: [0.0, 0.0, 0.0],
            weight: 0.0,
        });
        let mut active_pelvis = BTreeSet::new();
        let mut last_pelvis = BTreeMap::new();
        SceneRunner::merge_pelvis_offset_cmd(
            &mut cmds,
            scene_cmds_start,
            &mut active_pelvis,
            Some(&mut last_pelvis),
            h_a,
            [0.02, -0.01, 0.04],
            1.0,
            0.35,
            (-0.35, 0.85),
        );
        SceneRunner::merge_pelvis_offset_cmd(
            &mut cmds,
            scene_cmds_start,
            &mut active_pelvis,
            Some(&mut last_pelvis),
            h_a,
            [0.01, 0.03, 0.06],
            1.0,
            0.35,
            (-0.35, 0.85),
        );
        SceneRunner::merge_pelvis_offset_cmd(
            &mut cmds,
            scene_cmds_start,
            &mut active_pelvis,
            Some(&mut last_pelvis),
            h_other_scene,
            [0.0, 0.0, -0.05],
            0.8,
            0.35,
            (-0.35, 0.85),
        );
        // Earlier scene command at index 0 must remain untouched.
        assert!(matches!(
            cmds[0],
            SceneCommand::SetPelvisOffset { actor, delta_world, .. }
                if actor == h_a && (delta_world[2] - 0.50).abs() < 1e-6
        ));
        let tick_pelvis_a: Vec<([f32; 3], f32)> = cmds[scene_cmds_start..]
            .iter()
            .filter_map(|c| match c {
                SceneCommand::SetPelvisOffset {
                    actor,
                    delta_world,
                    weight,
                } if *actor == h_a => Some((*delta_world, *weight)),
                _ => None,
            })
            .collect();
        assert_eq!(
            tick_pelvis_a.len(),
            1,
            "must emit exactly ONE reconciled SetPelvisOffset for h_a on this tick (no zero-then-reemit thrash): {tick_pelvis_a:?}"
        );
        let (d, w) = tick_pelvis_a[0];
        assert!((d[0] - 0.03).abs() < 1e-5 && (d[1] - 0.02).abs() < 1e-5 && (d[2] - 0.10).abs() < 1e-5);
        assert!((w - 1.0).abs() < 1e-5);
        assert_eq!(last_pelvis.get(&h_a).copied(), Some((d, w)));
    }
}
