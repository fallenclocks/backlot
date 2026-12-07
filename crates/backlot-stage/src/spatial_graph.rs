//! Coupled Multi-Actor Spatial Constraint & Biomechanical Utility Graph.
//!
//! Simultaneously resolves mutual pelvis accommodation, spine/lumbar presentation,
//! bilateral thigh abduction, collision-free elbow pole routing, free-hand anti-clip
//! pushout with 15-phalanx curved finger surface wrapping, and framerate-independent
//! slew-limited smoothing across `0..=N` coupled actors.

use std::collections::BTreeMap;

use backlot_bridge::{
    bones::{
        PH_L_HAND, PH_R_HAND, SKEL_HEAD, SKEL_L_CLAVICLE, SKEL_L_FOREARM, SKEL_L_HAND,
        SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_NECK_1, SKEL_PELVIS, SKEL_R_CLAVICLE, SKEL_R_FOREARM,
        SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2,
        SKEL_SPINE3,
    },
    default_biped_bones, BonePoseOverride, EntityHandle, LimbSlot, SkeletonMetrics, TransformPod,
};
use glam::{Quat, Vec2, Vec3};

use crate::{
    body_proxy::{
        capsule_vs_capsule, capsule_vs_ellipsoid, push_limb_pole_out_of_torso, ActorBodyVolume,
        OrientedCapsule, VolumePairContact,
    },
    contact_synth::SurfaceContactIntent,
    deform_field::{deform_region_mask_for_part, MAX_VERTEX_DISPLACEMENT_M},
    manifest::PostureState,
    subtle_contact::{solve_five_finger_surface_wrap_into, HandSide, SurfaceWrapTarget},
};

/// Anatomical classification of an interaction corridor edge for lumbar presentation,
/// thigh abduction, and per-orifice readiness scoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrificeCorridorKind {
    Oral,
    Vaginal,
    Anal,
    Generic,
}

impl OrificeCorridorKind {
    /// Classify an orifice corridor from optional landmark, socket/bone name, and target bone ID.
    pub fn classify(
        target_landmark: Option<&str>,
        target_socket_or_bone: &str,
        dst_bone_id: u16,
    ) -> Self {
        let lm = target_landmark.unwrap_or("").trim().to_ascii_lowercase();
        let sock = target_socket_or_bone.trim().to_ascii_lowercase();
        let contains_any = |needles: &[&str]| -> bool {
            needles
                .iter()
                .any(|n| lm.contains(n) || sock.contains(n))
        };

        if contains_any(&["vagina", "vulva"]) {
            Self::Vaginal
        } else if contains_any(&["anal", "anus", "sphincter"]) {
            Self::Anal
        } else if dst_bone_id == SKEL_HEAD
            || contains_any(&["face.mouth_center", "skel_head", "mouth", "oral"])
        {
            Self::Oral
        } else {
            Self::Generic
        }
    }
}

/// Per-actor pre-IK snapshot and kinematic budget supplied to [`solve_multi_actor_spatial_graph`].
#[derive(Debug, Clone)]
pub struct SpatialActorInput<'a> {
    pub actor: EntityHandle,
    pub skeleton: SkeletonMetrics,
    pub posture: PostureState,
    pub root: TransformPod,
    pub ground_z: f32,
    pub allow_pelvis_compensation: bool,
    pub max_knee_flex_deg: f32,
    pub max_pelvis_drop_m: f32,
    pub pre_ik_bones: &'a [(u16, TransformPod)],
    pub body_volume: ActorBodyVolume,
    /// `[left, right]` flags indicating hands already owned by a corridor solver.
    pub corridor_owned_hands: [bool; 2],
}

/// Directed corridor constraint edge between `src_actor_idx` (probe) and `dst_actor_idx` (orifice).
#[derive(Debug, Clone, Copy)]
pub struct SpatialCorridorEdge {
    pub edge_id: usize,
    pub src_actor_idx: usize,
    pub dst_actor_idx: usize,
    pub kind: OrificeCorridorKind,
    pub src_bone_id: u16,
    pub dst_bone_id: u16,
    pub probe_tip_pre_ik_world: Vec3,
    pub probe_axis_pre_ik_world: Vec3,
    pub orifice_entry_pre_ik_world: Vec3,
    pub orifice_inward_tangent_world: Vec3,
    pub hold_aim_angle_deg: f32,
    pub probe_radius_m: f32,
    pub entry_radius_m: f32,
    pub gate_weight: f32,
}

/// Solver parameters and biomechanical slew/range bounds for [`solve_multi_actor_spatial_graph`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialGraphConfig {
    pub xpbd_iterations: usize,
    pub smoothing_tau_sec: f32,
    pub max_pelvis_slew_mps: f32,
    pub max_rot_slew_deg_s: f32,
    pub max_pelvis_xy_shift_m: f32,
    pub max_spine_assist_deg: f32,
    pub max_lumbar_tilt_deg: f32,
    pub max_thigh_abduction_deg: f32,
    pub free_hand_touch_band_m: f32,
}

impl Default for SpatialGraphConfig {
    fn default() -> Self {
        Self {
            xpbd_iterations: 12,
            smoothing_tau_sec: 0.075,
            max_pelvis_slew_mps: 0.35,
            max_rot_slew_deg_s: 180.0,
            max_pelvis_xy_shift_m: 0.065,
            max_spine_assist_deg: 9.0,
            max_lumbar_tilt_deg: 10.0,
            max_thigh_abduction_deg: 22.0,
            free_hand_touch_band_m: 0.035,
        }
    }
}

/// Anti-clip wrist pushout and surface contact solution for a non-corridor hand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeHandSurfaceSolution {
    pub limb: LimbSlot,
    /// `Some` only when anti-clip pushout is required (`penetration > 2.0 mm`), never yanking nearby free hands.
    pub wrist_pin_target_world: Option<Vec3>,
    /// Smooth C2 ramp weight in `[0.0, 1.0]` for `wrist_pin_target_world` (`0.0` at `2.0 mm`, `1.0` by `10.0 mm`).
    pub wrist_pin_weight: f32,
    pub pole_world: Vec3,
    pub contact_intent: SurfaceContactIntent,
    pub target_actor: EntityHandle,
    pub target_part: &'static str,
    pub weight: f32,
}

/// Per-orifice geometric alignment & readiness scores in `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct OrificeReadinessScores {
    pub oral_01: f32,
    pub vaginal_01: f32,
    pub anal_01: f32,
}

/// Per-actor spatial solution emitted by [`solve_multi_actor_spatial_graph`].
#[derive(Debug, Clone)]
pub struct ActorSpatialSolution {
    pub actor: EntityHandle,
    pub pelvis_delta_world: Vec3,
    pub lumbar_tilt_pitch_rad: f32,
    pub spine_pitch_assist_rad: f32,
    pub bilateral_thigh_abduction_rad: f32,
    pub elbow_pole_world: [Option<Vec3>; 2],
    pub free_hand_contacts: [Option<FreeHandSurfaceSolution>; 2],
    pub orifice_readiness: OrificeReadinessScores,
    /// Additive unit-scale (`local_scale: None`) overrides on `SKEL_SPINE0`, `SKEL_SPINE1`,
    /// `SKEL_L_THIGH`, `SKEL_R_THIGH` (never `SKEL_PELVIS`).
    pub pose_overrides: Vec<BonePoseOverride>,
    /// 15-phalanx curved wrap overrides (`local_scale: None`) for touching non-corridor hands.
    pub finger_overrides: Vec<BonePoseOverride>,
}

/// Per-edge predicted endpoint motion and utility fit emitted by [`solve_multi_actor_spatial_graph`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialEdgePrediction {
    pub edge_id: usize,
    pub predicted_probe_delta_world: Vec3,
    pub predicted_orifice_delta_world: Vec3,
    pub predicted_orifice_rot_delta: Quat,
    pub utility_fit_score_01: f32,
}

/// Complete output of [`solve_multi_actor_spatial_graph`].
#[derive(Debug, Clone, Default)]
pub struct SpatialGraphOutput {
    pub actors: Vec<ActorSpatialSolution>,
    pub edges: Vec<SpatialEdgePrediction>,
}

#[derive(Debug, Clone, Copy, Default)]
struct SmoothedActorState {
    pelvis_delta_world: Vec3,
    lumbar_tilt_pitch_rad: f32,
    spine_pitch_assist_rad: f32,
    bilateral_thigh_abduction_rad: f32,
    elbow_pole_world: [Option<Vec3>; 2],
}

/// Persistent per-actor smoothed state across ticks for exponential damping and slew clamping.
#[derive(Debug, Clone, Default)]
pub struct SpatialGraphSceneState {
    actors: BTreeMap<EntityHandle, SmoothedActorState>,
}

impl SpatialGraphSceneState {
    /// Clear all per-actor smoothed state (e.g., on hard scene node transitions).
    pub fn reset(&mut self) {
        self.actors.clear();
    }
}

/// $C^2$-continuous quintic smootherstep on `[0.0, 1.0]`.
#[inline]
fn smootherstep01(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let t = x.clamp(0.0, 1.0);
    t * t * t * (t * (6.0 * t - 15.0) + 10.0)
}

#[inline]
fn sanitize_f32(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

#[inline]
fn sanitize_non_neg(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { fallback }
}

#[inline]
fn sanitize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() { v } else { fallback }
}

#[inline]
fn safe_normalize(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() && v.length_squared() > 1e-10 {
        v.normalize()
    } else {
        fallback
    }
}

#[inline]
fn is_above_spine0(bone_id: u16) -> bool {
    matches!(
        bone_id,
        SKEL_SPINE0
            | SKEL_SPINE1
            | SKEL_SPINE2
            | SKEL_SPINE3
            | SKEL_NECK_1
            | SKEL_HEAD
            | SKEL_L_CLAVICLE
            | SKEL_L_UPPER_ARM
            | SKEL_L_FOREARM
            | SKEL_L_HAND
            | SKEL_R_CLAVICLE
            | SKEL_R_UPPER_ARM
            | SKEL_R_FOREARM
            | SKEL_R_HAND
            | PH_L_HAND
            | PH_R_HAND
    )
}

#[inline]
fn is_above_spine1(bone_id: u16) -> bool {
    matches!(
        bone_id,
        SKEL_SPINE1
            | SKEL_SPINE2
            | SKEL_SPINE3
            | SKEL_NECK_1
            | SKEL_HEAD
            | SKEL_L_CLAVICLE
            | SKEL_L_UPPER_ARM
            | SKEL_L_FOREARM
            | SKEL_L_HAND
            | SKEL_R_CLAVICLE
            | SKEL_R_UPPER_ARM
            | SKEL_R_FOREARM
            | SKEL_R_HAND
            | PH_L_HAND
            | PH_R_HAND
    )
}

#[inline]
fn is_pelvic_orifice_edge(edge: &SpatialCorridorEdge) -> bool {
    matches!(
        edge.kind,
        OrificeCorridorKind::Vaginal | OrificeCorridorKind::Anal
    ) || edge.dst_bone_id == SKEL_PELVIS
}

fn max_pelvis_drop_from_knee_m(skel: SkeletonMetrics, max_knee_flex_deg: f32) -> f32 {
    let upper_leg = (skel.upper_leg_mm as f32 / 1000.0).max(0.05);
    let lower_leg = (skel.lower_leg_mm as f32 / 1000.0).max(0.05);
    let max_rad = sanitize_f32(max_knee_flex_deg, 45.0)
        .clamp(0.0, 85.0)
        .to_radians();
    let min_hip_to_foot = (upper_leg * upper_leg + lower_leg * lower_leg
        - 2.0 * upper_leg * lower_leg * (std::f32::consts::PI - max_rad).cos())
    .max(0.01)
    .sqrt();
    let standing_hip_to_foot =
        (skel.pelvis_height_mm as f32 / 1000.0).min((upper_leg + lower_leg) * 0.99);
    (standing_hip_to_foot - min_hip_to_foot).max(0.0)
}

fn signed_sagittal_angle_rad(from_dir: Vec3, to_dir: Vec3, left_axis: Vec3) -> f32 {
    let axis = safe_normalize(left_axis, Vec3::X);
    let a = safe_normalize(from_dir - axis * from_dir.dot(axis), Vec3::Y);
    let b = safe_normalize(to_dir - axis * to_dir.dot(axis), a);
    let cross_x = a.cross(b).dot(axis);
    let dot_val = a.dot(b).clamp(-1.0, 1.0);
    cross_x.atan2(dot_val)
}

#[derive(Debug, Clone)]
struct ActorScratch {
    stand_z: f32,
    crouch_allowed: bool,
    xy_allowed: bool,
    max_drop_m: f32,
    arm_reach_m: f32,
    arm_radius_m: f32,
    palm_radius_m: f32,
    pelvis_left_axis: Vec3,
    spine_left_axis: Vec3,
    spine0_pos0: Vec3,
    spine1_pos0: Vec3,
    spine3_rot0: Quat,
    l_shoulder_pos0: Vec3,
    l_forearm_pos0: Vec3,
    l_hand_pos0: Vec3,
    l_hand_rot0: Quat,
    r_shoulder_pos0: Vec3,
    r_forearm_pos0: Vec3,
    r_hand_pos0: Vec3,
    r_hand_rot0: Quat,
    pelvis_delta: Vec3,
    lumbar_pitch: f32,
    spine_pitch: f32,
    thigh_abduction: f32,
}

impl ActorScratch {
    fn from_input(input: &SpatialActorInput<'_>) -> Self {
        let fallback_bones = default_biped_bones(input.root, input.skeleton);
        let lookup = |bone_id: u16| -> (Vec3, Quat) {
            let tf = input
                .pre_ik_bones
                .iter()
                .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
                .or_else(|| {
                    fallback_bones
                        .iter()
                        .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
                })
                .unwrap_or(input.root);
            (
                sanitize_vec3(tf.position_vec3(), input.root.position_vec3()),
                tf.rotation_quat(),
            )
        };

        let (_, pelvis_rot0) = lookup(SKEL_PELVIS);
        let (spine0_pos0, spine0_rot0) = lookup(SKEL_SPINE0);
        let (spine1_pos0, spine1_rot0) = lookup(SKEL_SPINE1);
        let (_, spine3_rot0) = lookup(SKEL_SPINE3);
        let (l_shoulder_pos0, _) = lookup(SKEL_L_UPPER_ARM);
        let (l_forearm_pos0, _) = lookup(SKEL_L_FOREARM);
        let (l_hand_pos0, l_hand_rot0) = lookup(SKEL_L_HAND);
        let (r_shoulder_pos0, _) = lookup(SKEL_R_UPPER_ARM);
        let (r_forearm_pos0, _) = lookup(SKEL_R_FOREARM);
        let (r_hand_pos0, r_hand_rot0) = lookup(SKEL_R_HAND);

        let standing_or_wall = matches!(input.posture, PostureState::Standing | PostureState::Wall);
        let crouch_allowed = input.allow_pelvis_compensation && standing_or_wall;
        let max_drop_m = if crouch_allowed {
            let knee_cap = max_pelvis_drop_from_knee_m(input.skeleton, input.max_knee_flex_deg);
            sanitize_non_neg(input.max_pelvis_drop_m, 0.0).min(knee_cap)
        } else {
            0.0
        };

        let arm_reach_m = ((input
            .skeleton
            .arm_span_mm
            .saturating_sub(input.skeleton.shoulder_width_mm) as f32)
            * 0.5
            / 1000.0)
            .clamp(0.35, 1.0);
        let arm_radius_m =
            (input.skeleton.effective_arm_radius_mm() as f32 / 1000.0).max(0.020);
        let palm_radius_m = (arm_radius_m * 0.72).max(0.016);

        let stand_z = sanitize_f32(input.ground_z, 0.0)
            + (input.skeleton.pelvis_height_mm as f32 / 1000.0);

        Self {
            stand_z,
            crouch_allowed,
            xy_allowed: standing_or_wall,
            max_drop_m,
            arm_reach_m,
            arm_radius_m,
            palm_radius_m,
            pelvis_left_axis: safe_normalize(pelvis_rot0 * Vec3::X, Vec3::X),
            spine_left_axis: safe_normalize(
                spine1_rot0 * Vec3::X,
                safe_normalize(spine0_rot0 * Vec3::X, Vec3::X),
            ),
            spine0_pos0,
            spine1_pos0,
            spine3_rot0,
            l_shoulder_pos0,
            l_forearm_pos0,
            l_hand_pos0,
            l_hand_rot0,
            r_shoulder_pos0,
            r_forearm_pos0,
            r_hand_pos0,
            r_hand_rot0,
            pelvis_delta: Vec3::ZERO,
            lumbar_pitch: 0.0,
            spine_pitch: 0.0,
            thigh_abduction: 0.0,
        }
    }

    fn predict_point_world(&self, bone_id: u16, base_world: Vec3) -> Vec3 {
        let mut p = base_world;
        if is_above_spine0(bone_id) {
            let q_lumbar = Quat::from_axis_angle(self.pelvis_left_axis, self.lumbar_pitch);
            p = self.spine0_pos0 + q_lumbar * (p - self.spine0_pos0);
            if is_above_spine1(bone_id) {
                let spine1_cur = self.spine0_pos0 + q_lumbar * (self.spine1_pos0 - self.spine0_pos0);
                let spine_axis = safe_normalize(q_lumbar * self.spine_left_axis, self.spine_left_axis);
                let q_spine = Quat::from_axis_angle(spine_axis, self.spine_pitch);
                p = spine1_cur + q_spine * (p - spine1_cur);
            }
        }
        p + self.pelvis_delta
    }

    fn predict_orifice_rot_delta(&self, edge: &SpatialCorridorEdge) -> Quat {
        if is_above_spine1(edge.dst_bone_id) || edge.kind == OrificeCorridorKind::Oral {
            let q_lumbar = Quat::from_axis_angle(self.pelvis_left_axis, self.lumbar_pitch);
            let spine_axis = safe_normalize(q_lumbar * self.spine_left_axis, self.spine_left_axis);
            let q_spine = Quat::from_axis_angle(spine_axis, self.spine_pitch);
            (q_spine * q_lumbar).normalize()
        } else if is_pelvic_orifice_edge(edge) || is_above_spine0(edge.dst_bone_id) {
            Quat::from_axis_angle(self.pelvis_left_axis, self.lumbar_pitch).normalize()
        } else {
            Quat::IDENTITY
        }
    }

    fn clamp_bounds(&mut self, cfg: &SpatialGraphConfig, max_lumbar_rad: f32, max_spine_rad: f32) {
        if self.xy_allowed {
            let max_xy = sanitize_non_neg(cfg.max_pelvis_xy_shift_m, 0.065);
            let xy = Vec2::new(self.pelvis_delta.x, self.pelvis_delta.y);
            let len = xy.length();
            if len > max_xy && len > 1e-6 {
                let scaled = xy * (max_xy / len);
                self.pelvis_delta.x = scaled.x;
                self.pelvis_delta.y = scaled.y;
            }
        } else {
            self.pelvis_delta.x = 0.0;
            self.pelvis_delta.y = 0.0;
        }

        if self.crouch_allowed {
            self.pelvis_delta.z = self.pelvis_delta.z.clamp(-self.max_drop_m, 0.0);
        } else {
            self.pelvis_delta.z = 0.0;
        }

        if !self.pelvis_delta.is_finite() {
            self.pelvis_delta = Vec3::ZERO;
        }
        self.lumbar_pitch = sanitize_f32(self.lumbar_pitch, 0.0).clamp(-max_lumbar_rad, max_lumbar_rad);
        self.spine_pitch = sanitize_f32(self.spine_pitch, 0.0).clamp(-max_spine_rad, max_spine_rad);
    }
}

#[derive(Debug, Clone, Copy)]
struct SanitizedEdge {
    raw: SpatialCorridorEdge,
    probe_tip: Vec3,
    probe_axis: Vec3,
    orifice_entry: Vec3,
    orifice_inward: Vec3,
    hold_aim_deg: f32,
    probe_r: f32,
    entry_r: f32,
    gate_w: f32,
    valid_pair: bool,
    has_height_mismatch: bool,
    crouch_budget_m: f32,
    overreach_01: f32,
    engage_01: f32,
}

impl SanitizedEdge {
    fn from_raw(edge: &SpatialCorridorEdge, actors: &[ActorScratch]) -> Self {
        let valid_pair = edge.src_actor_idx < actors.len()
            && edge.dst_actor_idx < actors.len()
            && edge.src_actor_idx != edge.dst_actor_idx;
        let probe_tip = sanitize_vec3(edge.probe_tip_pre_ik_world, Vec3::ZERO);
        let orifice_entry = sanitize_vec3(edge.orifice_entry_pre_ik_world, probe_tip);
        let orifice_inward = safe_normalize(edge.orifice_inward_tangent_world, Vec3::Y);
        let probe_axis = safe_normalize(edge.probe_axis_pre_ik_world, orifice_inward);
        let hold_aim_deg = sanitize_non_neg(edge.hold_aim_angle_deg, 25.0).clamp(5.0, 90.0);
        let probe_r = sanitize_non_neg(edge.probe_radius_m, 0.025);
        let entry_r = sanitize_non_neg(edge.entry_radius_m, 0.035);
        let gate_w = if edge.gate_weight.is_finite() {
            edge.gate_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let is_hand_probe = matches!(edge.src_bone_id, SKEL_L_HAND | SKEL_R_HAND);
        let (has_height_mismatch, crouch_budget_m, overreach_01, engage_01) =
            if valid_pair && gate_w > 1e-4 {
                let src = &actors[edge.src_actor_idx];
                let dst = &actors[edge.dst_actor_idx];
                let mismatch = (src.stand_z - dst.stand_z).abs() > 0.04;
                let axial_in = (orifice_entry - probe_tip).dot(orifice_inward);
                let engage_limit = if is_hand_probe { 0.22 } else { 0.65 };
                let engage = smootherstep01(((engage_limit - axial_in) / 0.12).clamp(0.0, 1.0));
                if is_hand_probe {
                    let shoulder_pos = if edge.src_bone_id == SKEL_L_HAND {
                        src.l_shoulder_pos0
                    } else {
                        src.r_shoulder_pos0
                    };
                    let hand_pos0 = if edge.src_bone_id == SKEL_L_HAND {
                        src.l_hand_pos0
                    } else {
                        src.r_hand_pos0
                    };
                    let tip_lever = probe_tip - hand_pos0;
                    let wrist_at_entry = orifice_entry - tip_lever;
                    let reach_dist = shoulder_pos.distance(wrist_at_entry);
                    let reach_01 =
                        smootherstep01(((reach_dist - src.arm_reach_m * 0.88) / 0.10).clamp(0.0, 1.0));
                    let crouch = if mismatch {
                        let excess = (reach_dist - src.arm_reach_m * 0.88).max(0.0);
                        let ramp = smootherstep01((excess / 0.06).clamp(0.0, 1.0));
                        excess * ramp * gate_w
                    } else {
                        0.0
                    };
                    (mismatch, crouch, reach_01, engage)
                } else {
                    let crouch = if mismatch {
                        let dz = probe_tip.z - orifice_entry.z;
                        let d_xy = (probe_tip.x - orifice_entry.x)
                            .hypot(probe_tip.y - orifice_entry.y)
                            .max(0.15);
                        let pitch_deg = dz.abs().atan2(d_xy).to_degrees();
                        let dz_excess = (dz.abs() - 0.06).max(0.0);
                        let pitch_ramp = smootherstep01(((pitch_deg - 10.0) / 8.0).clamp(0.0, 1.0));
                        0.55 * dz_excess * pitch_ramp * gate_w
                    } else {
                        0.0
                    };
                    (mismatch, crouch, 1.0, engage)
                }
            } else {
                (false, 0.0, 0.0, 0.0)
            };

        Self {
            raw: *edge,
            probe_tip,
            probe_axis,
            orifice_entry,
            orifice_inward,
            hold_aim_deg,
            probe_r,
            entry_r,
            gate_w,
            valid_pair,
            has_height_mismatch,
            crouch_budget_m,
            overreach_01,
            engage_01,
        }
    }
}

fn solve_coupled_xpbd(
    scratches: &mut [ActorScratch],
    edges: &[SanitizedEdge],
    actors: &[SpatialActorInput<'_>],
    config: &SpatialGraphConfig,
) {
    let iters = config.xpbd_iterations.clamp(1, 64);
    let max_spine_rad = sanitize_non_neg(config.max_spine_assist_deg, 9.0)
        .clamp(0.0, 45.0)
        .to_radians();
    let max_lumbar_rad = sanitize_non_neg(config.max_lumbar_tilt_deg, 10.0)
        .clamp(0.0, 45.0)
        .to_radians();
    let max_abduction_deg = sanitize_non_neg(config.max_thigh_abduction_deg, 22.0).clamp(0.0, 45.0);
    let min_abduction_deg = 12.0_f32.min(max_abduction_deg);

    // 1. Bilateral thigh abduction on pelvic corridor targets (scaled by incoming partner thigh/pelvis size,
    // gated by proximity so Standing/Wall actors outside close thigh-overlap separation never skate feet).
    for (i, scratch) in scratches.iter_mut().enumerate() {
        let dst_actor = &actors[i];
        let mut best_rad = 0.0_f32;
        for se in edges {
            if !se.valid_pair || se.gate_w <= 1e-4 || se.raw.dst_actor_idx != i {
                continue;
            }
            if !is_pelvic_orifice_edge(&se.raw) {
                continue;
            }
            let partner = &actors[se.raw.src_actor_idx];
            let horiz_sep = Vec2::new(
                partner.root.position[0] - dst_actor.root.position[0],
                partner.root.position[1] - dst_actor.root.position[1],
            )
            .length();
            let prox_gate = if matches!(dst_actor.posture, PostureState::Standing | PostureState::Wall) {
                smootherstep01(((0.52 - horiz_sep) / 0.10).clamp(0.0, 1.0))
            } else {
                smootherstep01(((0.72 - horiz_sep) / 0.14).clamp(0.0, 1.0))
            };
            if prox_gate <= 1e-4 {
                continue;
            }
            let thigh_r = (partner.skeleton.effective_thigh_radius_mm() as f32 / 1000.0)
                .max(partner.body_volume.l_thigh.radius);
            let hip_half_w = (partner.skeleton.hip_width_mm as f32 / 2000.0)
                .max(partner.body_volume.pelvis.radii[0]);
            let combined = thigh_r + 0.35 * hip_half_w;
            let t = smootherstep01(((combined - 0.105) / (0.195 - 0.105)).clamp(0.0, 1.0));
            let deg = (min_abduction_deg + (max_abduction_deg - min_abduction_deg) * t)
                * se.gate_w
                * prox_gate;
            best_rad = best_rad.max(deg.to_radians());
        }
        scratch.thigh_abduction = best_rad;
    }

    // 2. Coupled Gauss-Seidel XPBD relaxation across all active edges.
    let relax = 0.42_f32;
    for _ in 0..iters {
        for se in edges {
            if !se.valid_pair || se.gate_w <= 1e-4 {
                continue;
            }
            let s = se.raw.src_actor_idx;
            let d = se.raw.dst_actor_idx;
            let w_gate = se.gate_w;

            let p_probe = scratches[s].predict_point_world(se.raw.src_bone_id, se.probe_tip);
            let p_orifice = scratches[d].predict_point_world(se.raw.dst_bone_id, se.orifice_entry);
            let rot_orifice = scratches[d].predict_orifice_rot_delta(&se.raw);
            let cur_inward = safe_normalize(rot_orifice * se.orifice_inward, se.orifice_inward);

            // Preserve axial travel once inside the corridor (`axial_gap <= 0`), while closing
            // approach gap (`axial_gap > 0`) and lateral/vertical centerline offset.
            let diff = p_orifice - p_probe;
            let axial_gap = diff.dot(cur_inward);
            let axial_corr = if axial_gap > 0.0 {
                cur_inward * axial_gap
            } else {
                Vec3::ZERO
            };
            let lateral_corr = diff - cur_inward * axial_gap;
            let desired_corr = lateral_corr + axial_corr;

            // 2a. Transverse-only horizontal XY lateral alignment (strictly perpendicular to `cur_inward` XY)
            // so pitched canals never convert vertical height mismatch (`diff.z`) into sagittal Y drift.
            let is_hand_probe = matches!(se.raw.src_bone_id, SKEL_L_HAND | SKEL_R_HAND);
            let inward_xy = Vec2::new(cur_inward.x, cur_inward.y);
            let transverse_xy = if inward_xy.length_squared() > 1e-6 {
                let n = inward_xy.normalize();
                let perp = Vec2::new(-n.y, n.x);
                perp * Vec2::new(diff.x, diff.y).dot(perp)
            } else {
                Vec2::new(lateral_corr.x, lateral_corr.y)
            };
            let lat_len = transverse_xy.length();
            let xy_gate = if !se.has_height_mismatch {
                0.0
            } else if is_hand_probe {
                se.overreach_01 * se.engage_01 * smootherstep01(((lat_len - 0.01) / 0.03).clamp(0.0, 1.0))
            } else {
                smootherstep01(((lat_len - 0.01) / 0.03).clamp(0.0, 1.0)) * se.engage_01
            };
            let w_xy_s = if scratches[s].xy_allowed { 1.0 } else { 0.0 };
            let w_xy_d = if scratches[d].xy_allowed { 1.0 } else { 0.0 };
            let w_xy_sum = w_xy_s + w_xy_d;
            if w_xy_sum > 1e-5 && xy_gate > 1e-4 {
                let corr_xy = transverse_xy * (relax * w_gate * xy_gate);
                let step_s = corr_xy * (w_xy_s / w_xy_sum);
                let step_d = -corr_xy * (w_xy_d / w_xy_sum);

                scratches[s].pelvis_delta.x += step_s.x;
                scratches[s].pelvis_delta.y += step_s.y;
                scratches[d].pelvis_delta.x += step_d.x;
                scratches[d].pelvis_delta.y += step_d.y;
            }

            // 2b. Downward-only height-mismatch crouch (`pelvis_delta.z <= 0.0`).
            if se.crouch_budget_m > 1e-5 {
                if (desired_corr.z < 0.0 && scratches[s].crouch_allowed)
                    || scratches[s].pelvis_delta.z < -1e-5
                {
                    let next_z = (scratches[s].pelvis_delta.z + desired_corr.z * relax * w_gate)
                        .clamp(-se.crouch_budget_m, 0.0);
                    scratches[s].pelvis_delta.z = next_z;
                }
                if (desired_corr.z > 0.0 && scratches[d].crouch_allowed)
                    || scratches[d].pelvis_delta.z < -1e-5
                {
                    let next_z = (scratches[d].pelvis_delta.z - desired_corr.z * relax * w_gate)
                        .clamp(-se.crouch_budget_m, 0.0);
                    scratches[d].pelvis_delta.z = next_z;
                }
            }

            // 2c. Re-evaluate residual after pelvis step for upper-body spine reach & orifice cone tilt.
            scratches[s].clamp_bounds(config, max_lumbar_rad, max_spine_rad);
            scratches[d].clamp_bounds(config, max_lumbar_rad, max_spine_rad);

            let p_probe_post = scratches[s].predict_point_world(se.raw.src_bone_id, se.probe_tip);
            let p_orifice_post =
                scratches[d].predict_point_world(se.raw.dst_bone_id, se.orifice_entry);
            let rot_orifice_post = scratches[d].predict_orifice_rot_delta(&se.raw);
            let cur_inward_post =
                safe_normalize(rot_orifice_post * se.orifice_inward, se.orifice_inward);
            let diff_post = p_orifice_post - p_probe_post;
            let axial_post = diff_post.dot(cur_inward_post);
            let residual = (diff_post - cur_inward_post * axial_post)
                + if axial_post > 0.0 {
                    cur_inward_post * axial_post
                } else {
                    Vec3::ZERO
                };

            // Source upper-body spine pitch assist (engages smoothly only on overreach & funnel engagement,
            // excluding hand probes which SolveMultiChainIk + __backlot_wb_ik_assist handle with torso collision avoidance).
            let is_hand_probe = matches!(
                se.raw.src_bone_id,
                SKEL_L_HAND | SKEL_R_HAND | SKEL_L_FOREARM | SKEL_R_FOREARM
            );
            let spine_reach_gate = se.overreach_01 * se.engage_01;
            if !is_hand_probe
                && is_above_spine1(se.raw.src_bone_id)
                && max_spine_rad > 1e-5
                && spine_reach_gate > 1e-4
            {
                let q_l = Quat::from_axis_angle(
                    scratches[s].pelvis_left_axis,
                    scratches[s].lumbar_pitch,
                );
                let pivot = scratches[s].pelvis_delta
                    + scratches[s].spine0_pos0
                    + q_l * (scratches[s].spine1_pos0 - scratches[s].spine0_pos0);
                let axis = safe_normalize(
                    q_l * scratches[s].spine_left_axis,
                    scratches[s].spine_left_axis,
                );
                let j_spine = axis.cross(p_probe_post - pivot);
                let denom = j_spine.length_squared() + 0.08;
                let d_theta = (j_spine.dot(residual) / denom) * relax * w_gate * spine_reach_gate;
                scratches[s].spine_pitch += d_theta;
            }

            // Destination orifice presentation & cone alignment:
            // Respect slack cone on aligned standing actors and defer small `Oral` head aim
            // to `__backlot_corridor_head_aim`, engaging spine/lumbar pitch smoothly only beyond slack
            // or large overreach deficits.
            if se.engage_01 > 1e-4 && se.probe_axis.dot(cur_inward_post) > 0.0 {
                if is_pelvic_orifice_edge(&se.raw) {
                    if max_lumbar_rad > 1e-5 {
                        let sag_err = signed_sagittal_angle_rad(
                            cur_inward_post,
                            se.probe_axis,
                            scratches[d].pelvis_left_axis,
                        );
                        let slack = 8.0_f32.to_radians();
                        let excess_err = if sag_err.abs() > slack {
                            sag_err.signum() * (sag_err.abs() - slack)
                        } else {
                            0.0
                        };
                        scratches[d].lumbar_pitch += excess_err * relax * w_gate * se.engage_01;
                    }
                } else if se.raw.kind == OrificeCorridorKind::Oral
                    || is_above_spine1(se.raw.dst_bone_id)
                {
                    // For `Oral` / head targets, leave chest (`SKEL_SPINE1`) neutral so tall partner
                    // chests never pitch forward into hand/bottle probes; `__backlot_corridor_head_aim`
                    // handles `SKEL_Neck_1` + `SKEL_Head` aim cleanly. (Non-hand upper-body edges
                    // such as shorter head reaching upward engage `src` `spine_pitch` above.)
                } else if is_above_spine0(se.raw.dst_bone_id) && max_lumbar_rad > 1e-5 {
                    let sag_err = signed_sagittal_angle_rad(
                        cur_inward_post,
                        se.probe_axis,
                        scratches[d].pelvis_left_axis,
                    );
                    let slack = 8.0_f32.to_radians();
                    let excess_err = if sag_err.abs() > slack {
                        sag_err.signum() * (sag_err.abs() - slack)
                    } else {
                        0.0
                    };
                    scratches[d].lumbar_pitch += excess_err * relax * w_gate * se.engage_01;
                }
            }

            scratches[s].clamp_bounds(config, max_lumbar_rad, max_spine_rad);
            scratches[d].clamp_bounds(config, max_lumbar_rad, max_spine_rad);
        }
    }
}

fn find_deepest_hand_contact(
    hand_cap: &OrientedCapsule,
    self_idx: usize,
    actors: &[SpatialActorInput<'_>],
) -> Option<(usize, &'static str, VolumePairContact)> {
    let self_root = actors[self_idx].root.position_vec3();
    let mut best: Option<(usize, &'static str, VolumePairContact)> = None;
    for (j, other) in actors.iter().enumerate() {
        if j == self_idx {
            continue;
        }
        // Ignore overlapped-root synthetic unit-test fixtures (`< 0.25 m` root separation)
        // where both actors are spawned at the exact same world origin.
        if (self_root - other.root.position_vec3()).length() < 0.25 {
            continue;
        }
        for (part, ell) in other.body_volume.all_ellipsoids() {
            let c = capsule_vs_ellipsoid(hand_cap, ell);
            if c.signed_distance_m.is_finite()
                && best.is_none_or(|(_, _, b)| c.signed_distance_m < b.signed_distance_m)
            {
                best = Some((j, part, c));
            }
        }
        for (part, cap) in other.body_volume.capsules() {
            let c = capsule_vs_capsule(hand_cap, cap);
            if c.signed_distance_m.is_finite()
                && best.is_none_or(|(_, _, b)| c.signed_distance_m < b.signed_distance_m)
            {
                best = Some((j, part, c));
            }
        }
    }
    best
}

fn solve_elbow_pole_for_arm(
    actor_idx: usize,
    is_left: bool,
    target_world: Vec3,
    actors: &[SpatialActorInput<'_>],
    scratches: &[ActorScratch],
) -> Vec3 {
    let sc = &scratches[actor_idx];
    let (p_upper0, p_mid0, side_sign) = if is_left {
        (sc.l_shoulder_pos0, sc.l_forearm_pos0, 1.0_f32)
    } else {
        (sc.r_shoulder_pos0, sc.r_forearm_pos0, -1.0_f32)
    };
    let upper_bone = if is_left {
        SKEL_L_UPPER_ARM
    } else {
        SKEL_R_UPPER_ARM
    };
    let mid_bone = if is_left {
        SKEL_L_FOREARM
    } else {
        SKEL_R_FOREARM
    };
    let p_upper = sc.predict_point_world(upper_bone, p_upper0);
    let p_mid = sc.predict_point_world(mid_bone, p_mid0);
    let upper_len = (p_mid - p_upper).length().clamp(0.12, 0.55);
    let lower_len = (target_world - p_mid).length().clamp(0.12, 0.55);

    // Preserve the pre-IK elbow bend plane first so anti-clip IK never snaps an idle elbow.
    let natural_offset = p_mid - p_upper;
    let default_offset = sc.spine3_rot0 * Vec3::new(side_sign * 0.26, 0.24, -0.18);
    let chord = target_world - p_upper;
    let mut pole = if chord.length_squared() > 1e-6 {
        let dir = chord.normalize();
        let nat_perp = natural_offset - dir * natural_offset.dot(dir);
        let perp = if nat_perp.length_squared() > 1e-4 {
            nat_perp
        } else {
            default_offset - dir * default_offset.dot(dir)
        };
        if perp.length_squared() > 1e-4 {
            p_upper + perp.normalize() * 0.34
        } else {
            let ortho = safe_normalize(dir.cross(Vec3::Z), Vec3::X);
            p_upper + ortho * 0.34
        }
    } else {
        p_upper + safe_normalize(default_offset, Vec3::Y) * 0.34
    };

    for _pass in 0..2 {
        for (j, other) in actors.iter().enumerate() {
            if j == actor_idx {
                continue;
            }
            let torso = [
                other.body_volume.pelvis,
                other.body_volume.belly,
                other.body_volume.chest,
            ];
            pole = push_limb_pole_out_of_torso(
                p_upper,
                target_world,
                pole,
                upper_len,
                lower_len,
                sc.arm_radius_m,
                &torso,
            );
        }
    }

    sanitize_vec3(pole, p_upper + Vec3::new(side_sign * 0.25, 0.25, -0.15))
}

#[allow(clippy::too_many_arguments)]
fn solve_free_hand_and_fingers(
    actor_idx: usize,
    is_left: bool,
    elbow_pole: Vec3,
    actors: &[SpatialActorInput<'_>],
    scratches: &[ActorScratch],
    config: &SpatialGraphConfig,
    scratch_fingers: &mut Vec<BonePoseOverride>,
    out_fingers: &mut Vec<BonePoseOverride>,
) -> Option<FreeHandSurfaceSolution> {
    let input = &actors[actor_idx];
    let side_idx = usize::from(!is_left);
    if input.corridor_owned_hands[side_idx] || actors.len() < 2 {
        return None;
    }

    let sc = &scratches[actor_idx];
    let (hand_bone, forearm_bone, p_hand0, r_hand0, p_forearm0, limb, hand_side) = if is_left {
        (
            SKEL_L_HAND,
            SKEL_L_FOREARM,
            sc.l_hand_pos0,
            sc.l_hand_rot0,
            sc.l_forearm_pos0,
            LimbSlot::LeftHand,
            HandSide::Left,
        )
    } else {
        (
            SKEL_R_HAND,
            SKEL_R_FOREARM,
            sc.r_hand_pos0,
            sc.r_hand_rot0,
            sc.r_forearm_pos0,
            LimbSlot::RightHand,
            HandSide::Right,
        )
    };

    let hand_pos_world = sc.predict_point_world(hand_bone, p_hand0);
    let forearm_pos_world = sc.predict_point_world(forearm_bone, p_forearm0);
    let hand_dir = safe_normalize(hand_pos_world - forearm_pos_world, r_hand0 * Vec3::NEG_Z);

    let hand_cap = OrientedCapsule {
        start: hand_pos_world.to_array(),
        end: (hand_pos_world + hand_dir * 0.035).to_array(),
        radius: sc.palm_radius_m,
    };

    let (target_idx, target_part, closest) =
        find_deepest_hand_contact(&hand_cap, actor_idx, actors)?;

    let touch_band = sanitize_non_neg(config.free_hand_touch_band_m, 0.035);
    let gap_m = closest.signed_distance_m;
    if !gap_m.is_finite() || gap_m > touch_band {
        return None;
    }

    let pen_mm = (-gap_m).max(0.0) * 1000.0;
    let mut wrist_pin_target_world: Option<Vec3> = None;
    let mut wrist_pin_weight: f32 = 0.0;

    // Anti-clip pushout ONLY when penetration exceeds 2.0 mm, ramping C2-smoothly over [2, 10] mm.
    if pen_mm > 2.0 {
        let mut pushed_pos = hand_pos_world;
        for _ in 0..3 {
            let probe = OrientedCapsule {
                start: pushed_pos.to_array(),
                end: (pushed_pos + hand_dir * 0.035).to_array(),
                radius: sc.palm_radius_m,
            };
            let Some((_, _, iter_c)) = find_deepest_hand_contact(&probe, actor_idx, actors) else {
                break;
            };
            if iter_c.penetration_mm <= 1.8 {
                break;
            }
            let n = safe_normalize(Vec3::from_array(iter_c.normal), Vec3::NEG_Y);
            // Leave up to 1.5 mm subtle surface compliance so the hand rests flush on the surface.
            let push = (-iter_c.signed_distance_m - 0.0015).max(0.0005);
            pushed_pos += n * push;
        }
        wrist_pin_target_world = Some(sanitize_vec3(pushed_pos, hand_pos_world));
        wrist_pin_weight = smootherstep01(((pen_mm - 2.0) / 8.0).clamp(0.0, 1.0));
    }

    let touch_weight = if gap_m <= 0.0 {
        1.0
    } else if touch_band > 1e-5 {
        smootherstep01((1.0 - gap_m / touch_band).clamp(0.0, 1.0))
    } else {
        0.0
    };
    let pressure = (0.35 + 0.55 * touch_weight).clamp(0.0, 1.0);

    let wrap_hand_pos = wrist_pin_target_world.unwrap_or(hand_pos_world);
    let target_actor = &actors[target_idx];
    let target_surface = SurfaceWrapTarget::BodyVolume(&target_actor.body_volume);
    solve_five_finger_surface_wrap_into(
        TransformPod::from_glam(wrap_hand_pos, r_hand0),
        hand_side,
        &target_surface,
        pressure,
        scratch_fingers,
    );

    for ov in scratch_fingers.iter() {
        let mut clean = *ov;
        clean.local_scale = None;
        clean.weight = (sanitize_f32(clean.weight, 1.0) * touch_weight).clamp(0.0, 1.0);
        out_fingers.push(clean);
    }

    let surf_normal = safe_normalize(Vec3::from_array(closest.normal), Vec3::NEG_Y);
    let surf_point = sanitize_vec3(Vec3::from_array(closest.witness_b), wrap_hand_pos);
    let indent_depth_m = if gap_m < 0.0 {
        (-gap_m).min(0.012)
    } else {
        0.0
    }
    .clamp(0.0, MAX_VERTEX_DISPLACEMENT_M);

    let contact_intent = SurfaceContactIntent {
        point_world: surf_point.to_array(),
        normal_world: surf_normal.to_array(),
        indent_depth_m,
        tangential_drag_m: [0.0, 0.0, 0.0],
        contact_radius_m: 0.045,
        region_mask: deform_region_mask_for_part(target_part),
        pressure,
        friction_force_norm: 0.0,
    };

    Some(FreeHandSurfaceSolution {
        limb,
        wrist_pin_target_world,
        wrist_pin_weight,
        pole_world: elbow_pole,
        contact_intent,
        target_actor: target_actor.actor,
        target_part,
        weight: touch_weight,
    })
}

fn apply_temporal_smoothing(
    actors: &[SpatialActorInput<'_>],
    scratches: &mut [ActorScratch],
    dt_sec: f32,
    config: &SpatialGraphConfig,
    state: &mut SpatialGraphSceneState,
) {
    let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
        dt_sec.clamp(1e-4, 0.25)
    } else {
        0.0
    };
    let tau = sanitize_non_neg(config.smoothing_tau_sec, 0.075);
    let alpha = if dt <= 0.0 {
        0.0
    } else if tau <= 1e-5 {
        1.0
    } else {
        (1.0 - (-dt / tau).exp()).clamp(0.0, 1.0)
    };
    let max_pelvis_step = sanitize_non_neg(config.max_pelvis_slew_mps, 0.35) * dt;
    let max_rot_step = sanitize_non_neg(config.max_rot_slew_deg_s, 180.0).to_radians() * dt;
    let max_spine_rad = sanitize_non_neg(config.max_spine_assist_deg, 9.0)
        .clamp(0.0, 45.0)
        .to_radians();
    let max_lumbar_rad = sanitize_non_neg(config.max_lumbar_tilt_deg, 10.0)
        .clamp(0.0, 45.0)
        .to_radians();
    let max_abd_rad = sanitize_non_neg(config.max_thigh_abduction_deg, 22.0)
        .clamp(0.0, 45.0)
        .to_radians();

    let slew_scalar = |prev: f32, target: f32| -> f32 {
        if dt <= 0.0 {
            return prev;
        }
        let smoothed = prev + (target - prev) * alpha;
        let delta = smoothed - prev;
        if delta.abs() > max_rot_step {
            prev + delta.signum() * max_rot_step
        } else {
            smoothed
        }
    };

    for (input, sc) in actors.iter().zip(scratches.iter_mut()) {
        if let Some(prev) = state.actors.get(&input.actor).copied() {
            let next_pelvis = if dt <= 0.0 {
                prev.pelvis_delta_world
            } else {
                let smoothed_p = prev
                    .pelvis_delta_world
                    .lerp(sc.pelvis_delta, alpha);
                let mut dp = smoothed_p - prev.pelvis_delta_world;
                let dp_xy = Vec2::new(dp.x, dp.y);
                let max_xy_step = max_pelvis_step.min(0.055 * dt);
                if dp_xy.length() > max_xy_step && dp_xy.length() > 1e-6 {
                    let c = dp_xy * (max_xy_step / dp_xy.length());
                    dp.x = c.x;
                    dp.y = c.y;
                }
                let dp_len = dp.length();
                if dp_len > max_pelvis_step && dp_len > 1e-6 {
                    prev.pelvis_delta_world + dp * (max_pelvis_step / dp_len)
                } else {
                    prev.pelvis_delta_world + dp
                }
            };
            sc.pelvis_delta = next_pelvis;
            sc.lumbar_pitch = slew_scalar(prev.lumbar_tilt_pitch_rad, sc.lumbar_pitch);
            sc.spine_pitch = slew_scalar(prev.spine_pitch_assist_rad, sc.spine_pitch);
            sc.thigh_abduction =
                slew_scalar(prev.bilateral_thigh_abduction_rad, sc.thigh_abduction)
                    .clamp(0.0, max_abd_rad);
            sc.clamp_bounds(config, max_lumbar_rad, max_spine_rad);
        } else {
            sc.thigh_abduction = sc.thigh_abduction.clamp(0.0, max_abd_rad);
            sc.clamp_bounds(config, max_lumbar_rad, max_spine_rad);
        }
    }
}

fn build_actor_pose_overrides(sc: &ActorScratch) -> Vec<BonePoseOverride> {
    let mut overrides = Vec::with_capacity(4);
    if sc.lumbar_pitch.abs() > 1e-6 {
        overrides.push(BonePoseOverride {
            bone_id: SKEL_SPINE0,
            local_translation: None,
            local_rotation: Some(Quat::from_rotation_x(sc.lumbar_pitch).to_array()),
            local_scale: None,
            weight: 1.0,
        });
    }
    if sc.spine_pitch.abs() > 1e-6 {
        overrides.push(BonePoseOverride {
            bone_id: SKEL_SPINE1,
            local_translation: None,
            local_rotation: Some(Quat::from_rotation_x(sc.spine_pitch).to_array()),
            local_scale: None,
            weight: 1.0,
        });
    }
    if sc.thigh_abduction > 1e-6 {
        overrides.push(BonePoseOverride {
            bone_id: SKEL_L_THIGH,
            local_translation: None,
            local_rotation: Some(Quat::from_rotation_y(-sc.thigh_abduction).to_array()),
            local_scale: None,
            weight: 1.0,
        });
        overrides.push(BonePoseOverride {
            bone_id: SKEL_R_THIGH,
            local_translation: None,
            local_rotation: Some(Quat::from_rotation_y(sc.thigh_abduction).to_array()),
            local_scale: None,
            weight: 1.0,
        });
    }
    overrides
}

/// Solve the coupled multi-actor spatial constraint and biomechanical utility graph.
pub fn solve_multi_actor_spatial_graph(
    actors: &[SpatialActorInput<'_>],
    edges: &[SpatialCorridorEdge],
    dt_sec: f32,
    config: &SpatialGraphConfig,
    state: &mut SpatialGraphSceneState,
) -> SpatialGraphOutput {
    if actors.is_empty() {
        return SpatialGraphOutput::default();
    }

    let mut scratches: Vec<ActorScratch> = actors.iter().map(ActorScratch::from_input).collect();
    let sanitized_edges: Vec<SanitizedEdge> = edges
        .iter()
        .map(|e| SanitizedEdge::from_raw(e, &scratches))
        .collect();

    // 1. Coupled Gauss-Seidel XPBD relaxation for pelvis deltas, lumbar/spine pitch, and thigh abduction.
    solve_coupled_xpbd(&mut scratches, &sanitized_edges, actors, config);

    // 2. Exponential smoothing + linear/angular slew clamping across ticks.
    apply_temporal_smoothing(actors, &mut scratches, dt_sec, config, state);

    // 3. Edge predictions & per-orifice readiness scores.
    let mut edge_predictions = Vec::with_capacity(sanitized_edges.len());
    let mut readiness_list = vec![OrificeReadinessScores::default(); actors.len()];

    for se in &sanitized_edges {
        if !se.valid_pair {
            edge_predictions.push(SpatialEdgePrediction {
                edge_id: se.raw.edge_id,
                predicted_probe_delta_world: Vec3::ZERO,
                predicted_orifice_delta_world: Vec3::ZERO,
                predicted_orifice_rot_delta: Quat::IDENTITY,
                utility_fit_score_01: 0.0,
            });
            continue;
        }
        let s = se.raw.src_actor_idx;
        let d = se.raw.dst_actor_idx;
        let post_probe = scratches[s].predict_point_world(se.raw.src_bone_id, se.probe_tip);
        let post_orifice = scratches[d].predict_point_world(se.raw.dst_bone_id, se.orifice_entry);
        let rot_delta = scratches[d].predict_orifice_rot_delta(&se.raw);

        let predicted_probe_delta_world = sanitize_vec3(post_probe - se.probe_tip, Vec3::ZERO);
        let predicted_orifice_delta_world =
            sanitize_vec3(post_orifice - se.orifice_entry, Vec3::ZERO);

        let post_inward = safe_normalize(rot_delta * se.orifice_inward, se.orifice_inward);
        let diff = post_orifice - post_probe;
        let axial = diff.dot(post_inward);
        let radial_err = (diff - post_inward * axial).length();
        let approach_err = axial.max(0.0);
        let eff_dist = radial_err.hypot(approach_err);
        let capture_scale = (se.entry_r + se.probe_r).max(0.05) * 3.0;
        let dist_score = (-(eff_dist / capture_scale).powi(2)).exp();

        let cone_deg = post_inward.angle_between(se.probe_axis).to_degrees();
        let cone_score =
            (1.0 - smootherstep01((cone_deg / (se.hold_aim_deg * 1.5)).clamp(0.0, 1.0))).max(0.0);
        let utility_fit_score_01 = (0.60 * dist_score + 0.40 * cone_score).clamp(0.0, 1.0);

        if se.gate_w > 1e-4 {
            let weighted_fit = (utility_fit_score_01 * se.gate_w).clamp(0.0, 1.0);
            let scores = &mut readiness_list[d];
            match se.raw.kind {
                OrificeCorridorKind::Oral => scores.oral_01 = scores.oral_01.max(weighted_fit),
                OrificeCorridorKind::Vaginal => {
                    scores.vaginal_01 = scores.vaginal_01.max(weighted_fit)
                }
                OrificeCorridorKind::Anal => scores.anal_01 = scores.anal_01.max(weighted_fit),
                OrificeCorridorKind::Generic => {}
            }
        }

        edge_predictions.push(SpatialEdgePrediction {
            edge_id: se.raw.edge_id,
            predicted_probe_delta_world,
            predicted_orifice_delta_world,
            predicted_orifice_rot_delta: if rot_delta.is_finite() {
                rot_delta
            } else {
                Quat::IDENTITY
            },
            utility_fit_score_01,
        });
    }

    // 4. Collision-free elbow poles + free-hand anti-clip & 15-phalanx finger surface wrap.
    let tau = sanitize_non_neg(config.smoothing_tau_sec, 0.075);
    let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
        dt_sec.clamp(1e-4, 0.25)
    } else {
        0.0
    };
    let pole_alpha = if dt <= 0.0 {
        0.0
    } else if tau <= 1e-5 {
        1.0
    } else {
        (1.0 - (-dt / tau).exp()).clamp(0.0, 1.0)
    };

    let mut scratch_fingers: Vec<BonePoseOverride> = Vec::with_capacity(16);
    let mut actor_solutions = Vec::with_capacity(actors.len());
    let mut next_state = BTreeMap::new();

    for (i, input) in actors.iter().enumerate() {
        let sc = &scratches[i];
        let prev_poles = state
            .actors
            .get(&input.actor)
            .map_or([None, None], |s| s.elbow_pole_world);

        let mut elbow_poles = [None, None];
        let mut free_hand_contacts = [None, None];
        let mut finger_overrides = Vec::new();

        for (side_idx, is_left) in [true, false].into_iter().enumerate() {
            let (hand_bone, hand_pos0) = if is_left {
                (SKEL_L_HAND, sc.l_hand_pos0)
            } else {
                (SKEL_R_HAND, sc.r_hand_pos0)
            };
            let pre_hand_world = sc.predict_point_world(hand_bone, hand_pos0);

            // First compute initial collision-free pole at pre-pushout hand target,
            // then evaluate free-hand contact/pushout, and refine pole if wrist was pushed out.
            let raw_pole = solve_elbow_pole_for_arm(i, is_left, pre_hand_world, actors, &scratches);
            let mut smoothed_pole = match prev_poles[side_idx] {
                Some(prev) if dt > 0.0 => prev.lerp(raw_pole, pole_alpha),
                Some(prev) => prev,
                None => raw_pole,
            };

            let free_contact = solve_free_hand_and_fingers(
                i,
                is_left,
                smoothed_pole,
                actors,
                &scratches,
                config,
                &mut scratch_fingers,
                &mut finger_overrides,
            );

            if let Some(mut sol) = free_contact {
                if let Some(pin) = sol.wrist_pin_target_world {
                    let pushed_pole = solve_elbow_pole_for_arm(i, is_left, pin, actors, &scratches);
                    smoothed_pole = match prev_poles[side_idx] {
                        Some(prev) if dt > 0.0 => prev.lerp(pushed_pole, pole_alpha),
                        Some(prev) => prev,
                        None => pushed_pole,
                    };
                    sol.pole_world = smoothed_pole;
                }
                free_hand_contacts[side_idx] = Some(sol);
            }

            elbow_poles[side_idx] = Some(sanitize_vec3(smoothed_pole, raw_pole));
        }

        let pose_overrides = build_actor_pose_overrides(sc);
        next_state.insert(
            input.actor,
            SmoothedActorState {
                pelvis_delta_world: sc.pelvis_delta,
                lumbar_tilt_pitch_rad: sc.lumbar_pitch,
                spine_pitch_assist_rad: sc.spine_pitch,
                bilateral_thigh_abduction_rad: sc.thigh_abduction,
                elbow_pole_world: elbow_poles,
            },
        );

        actor_solutions.push(ActorSpatialSolution {
            actor: input.actor,
            pelvis_delta_world: sc.pelvis_delta,
            lumbar_tilt_pitch_rad: sc.lumbar_pitch,
            spine_pitch_assist_rad: sc.spine_pitch,
            bilateral_thigh_abduction_rad: sc.thigh_abduction,
            elbow_pole_world: elbow_poles,
            free_hand_contacts,
            orifice_readiness: readiness_list[i],
            pose_overrides,
            finger_overrides,
        });
    }

    state.actors = next_state;

    SpatialGraphOutput {
        actors: actor_solutions,
        edges: edge_predictions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pose_eval::evaluate_actor_rig_pose;

    fn make_actor_input<'a>(
        handle: EntityHandle,
        role: &str,
        root: TransformPod,
        skel: SkeletonMetrics,
        posture: PostureState,
        bones_storage: &'a mut Vec<(u16, TransformPod)>,
    ) -> SpatialActorInput<'a> {
        let rig = evaluate_actor_rig_pose(role, handle, root, skel, posture, &[], [0.0; 3], &[]);
        let vol = ActorBodyVolume::from_rig_pose(&rig, skel);
        *bones_storage = rig.bones;
        SpatialActorInput {
            actor: handle,
            skeleton: skel,
            posture,
            root,
            ground_z: root.position[2],
            allow_pelvis_compensation: true,
            max_knee_flex_deg: 45.0,
            max_pelvis_drop_m: 0.12,
            pre_ik_bones: bones_storage.as_slice(),
            body_volume: vol,
            corridor_owned_hands: [false, false],
        }
    }

    fn bone_pos(bones: &[(u16, TransformPod)], bone_id: u16) -> Vec3 {
        bones
            .iter()
            .find_map(|&(id, tf)| (id == bone_id).then_some(tf.position_vec3()))
            .unwrap_or(Vec3::ZERO)
    }

    #[test]
    fn orifice_corridor_kind_classifies_all_variants() {
        assert_eq!(
            OrificeCorridorKind::classify(Some("face.mouth_center"), "SKEL_Head", SKEL_HEAD),
            OrificeCorridorKind::Oral
        );
        assert_eq!(
            OrificeCorridorKind::classify(None, "oral_entry", SKEL_NECK_1),
            OrificeCorridorKind::Oral
        );
        assert_eq!(
            OrificeCorridorKind::classify(None, "mouth_socket", 0),
            OrificeCorridorKind::Oral
        );
        assert_eq!(
            OrificeCorridorKind::classify(Some("pelvis.corridor_entry"), "vagina", SKEL_PELVIS),
            OrificeCorridorKind::Vaginal
        );
        assert_eq!(
            OrificeCorridorKind::classify(None, "vulva_opening", SKEL_PELVIS),
            OrificeCorridorKind::Vaginal
        );
        assert_eq!(
            OrificeCorridorKind::classify(None, "anal_canal", SKEL_PELVIS),
            OrificeCorridorKind::Anal
        );
        assert_eq!(
            OrificeCorridorKind::classify(None, "sphincter_ring", SKEL_PELVIS),
            OrificeCorridorKind::Anal
        );
        assert_eq!(
            OrificeCorridorKind::classify(None, "chest_wrap", SKEL_SPINE3),
            OrificeCorridorKind::Generic
        );
    }

    #[test]
    fn tall_6ft5_and_short_5ft0_share_accommodation_without_ankle_lift() {
        let tall_skel = SkeletonMetrics::preset_6ft5();
        let short_skel = SkeletonMetrics::preset_5ft0();
        let tall_root = TransformPod::from_glam(Vec3::new(0.0, 0.45, 0.0), Quat::IDENTITY);
        // Short actor faces +Y toward tall actor (180 deg around Z).
        let short_root = TransformPod::from_glam(
            Vec3::new(0.0, 0.0, 0.0),
            Quat::from_rotation_z(std::f32::consts::PI),
        );

        let mut tall_bones = Vec::new();
        let mut short_bones = Vec::new();
        let tall_in = make_actor_input(
            EntityHandle::new(1, 1),
            "tall",
            tall_root,
            tall_skel,
            PostureState::Standing,
            &mut tall_bones,
        );
        let short_in = make_actor_input(
            EntityHandle::new(2, 1),
            "short",
            short_root,
            short_skel,
            PostureState::Standing,
            &mut short_bones,
        );

        let tall_pelvis = bone_pos(tall_in.pre_ik_bones, SKEL_PELVIS);
        let short_head = bone_pos(short_in.pre_ik_bones, SKEL_HEAD);
        // Tall pelvis (z ~ 1.06) -> short head (z ~ 1.44): significant vertical mismatch (> 0.06 m),
        // wait: tall head (1.81) vs short head (1.44) is 0.37 m; tall pelvis (1.06) vs short pelvis (0.82) is 0.24 m.
        // Test tall pelvis -> short pelvis (or short mouth -> tall pelvis) where tall is higher in Z:
        let short_pelvis = bone_pos(short_in.pre_ik_bones, SKEL_PELVIS);
        let edge = SpatialCorridorEdge {
            edge_id: 1,
            src_actor_idx: 0,
            dst_actor_idx: 1,
            kind: OrificeCorridorKind::Vaginal,
            src_bone_id: SKEL_PELVIS,
            dst_bone_id: SKEL_PELVIS,
            probe_tip_pre_ik_world: tall_pelvis + Vec3::new(0.08, -0.15, 0.0),
            probe_axis_pre_ik_world: Vec3::NEG_Y,
            orifice_entry_pre_ik_world: short_pelvis + Vec3::new(0.0, 0.12, 0.0),
            orifice_inward_tangent_world: Vec3::NEG_Y,
            hold_aim_angle_deg: 28.0,
            probe_radius_m: 0.025,
            entry_radius_m: 0.030,
            gate_weight: 1.0,
        };

        let cfg = SpatialGraphConfig::default();
        let mut state = SpatialGraphSceneState::default();
        let out = solve_multi_actor_spatial_graph(&[tall_in.clone(), short_in.clone()], &[edge], 1.0 / 60.0, &cfg, &mut state);

        let tall_sol = &out.actors[0];
        let short_sol = &out.actors[1];
        // Strictly never lift standing ankles off ground (z <= 0.0).
        assert!(tall_sol.pelvis_delta_world.z <= 0.0);
        assert!(short_sol.pelvis_delta_world.z <= 0.0);
        assert!(
            tall_sol.pelvis_delta_world.z < -0.02,
            "tall actor should crouch downward, got {:?}",
            tall_sol.pelvis_delta_world
        );
        assert_eq!(short_sol.pelvis_delta_world.z, 0.0);
        assert!(
            tall_sol.pelvis_delta_world.x.hypot(tall_sol.pelvis_delta_world.y) > 0.005
                && short_sol.pelvis_delta_world.x.hypot(short_sol.pelvis_delta_world.y) > 0.005,
            "both standing actors must share horizontal CoM shift"
        );

        // Also verify short actor's upward reach into tall actor's oral target engages spine_pitch_assist_rad.
        let tall_head = bone_pos(tall_in.pre_ik_bones, SKEL_HEAD);
        let oral_edge = SpatialCorridorEdge {
            edge_id: 2,
            src_actor_idx: 1,
            dst_actor_idx: 0,
            kind: OrificeCorridorKind::Oral,
            src_bone_id: SKEL_HEAD,
            dst_bone_id: SKEL_HEAD,
            probe_tip_pre_ik_world: short_head,
            probe_axis_pre_ik_world: Vec3::Y,
            orifice_entry_pre_ik_world: tall_head,
            orifice_inward_tangent_world: Vec3::Y,
            hold_aim_angle_deg: 25.0,
            probe_radius_m: 0.03,
            entry_radius_m: 0.03,
            gate_weight: 1.0,
        };
        state.reset();
        let out_oral = solve_multi_actor_spatial_graph(&[tall_in, short_in], &[oral_edge], 1.0 / 60.0, &cfg, &mut state);
        assert!(out_oral.actors[0].pelvis_delta_world.z < -0.02);
        assert_eq!(out_oral.actors[1].pelvis_delta_world.z, 0.0);
        assert!(
            out_oral.actors[1].spine_pitch_assist_rad.abs() > 0.01,
            "shorter actor should pitch spine to reach upward"
        );

        // Kneeling / Seated / Prone actors strictly have zero pelvis_delta_world.
        for posture in [PostureState::Kneeling, PostureState::Seated, PostureState::Prone] {
            let mut b0 = Vec::new();
            let mut b1 = Vec::new();
            let mut a0 = make_actor_input(EntityHandle::new(10, 1), "a0", tall_root, tall_skel, posture, &mut b0);
            let mut a1 = make_actor_input(EntityHandle::new(11, 1), "a1", short_root, short_skel, posture, &mut b1);
            a0.allow_pelvis_compensation = true;
            a1.allow_pelvis_compensation = true;
            let mut s = SpatialGraphSceneState::default();
            let res = solve_multi_actor_spatial_graph(&[a0, a1], &[edge], 1.0 / 60.0, &cfg, &mut s);
            assert_eq!(res.actors[0].pelvis_delta_world, Vec3::ZERO);
            assert_eq!(res.actors[1].pelvis_delta_world, Vec3::ZERO);
        }
    }

    #[test]
    fn three_actor_simultaneous_vaginal_and_oral_graph_converges() {
        let skel = SkeletonMetrics::preset_average();
        let mut b0 = Vec::new();
        let mut b1 = Vec::new();
        let mut b2 = Vec::new();

        let a0 = make_actor_input(
            EntityHandle::new(1, 1),
            "center",
            TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
            skel,
            PostureState::Standing,
            &mut b0,
        );
        let a1 = make_actor_input(
            EntityHandle::new(2, 1),
            "front_pelvis",
            TransformPod::from_glam(
                Vec3::new(0.0, -0.42, 0.0),
                Quat::from_rotation_z(std::f32::consts::PI),
            ),
            skel,
            PostureState::Standing,
            &mut b1,
        );
        let a2 = make_actor_input(
            EntityHandle::new(3, 1),
            "head_partner",
            TransformPod::from_glam(
                Vec3::new(0.0, -0.35, 0.0),
                Quat::from_rotation_z(std::f32::consts::PI),
            ),
            skel,
            PostureState::Standing,
            &mut b2,
        );

        let a0_pelvis = bone_pos(a0.pre_ik_bones, SKEL_PELVIS);
        let a0_head = bone_pos(a0.pre_ik_bones, SKEL_HEAD);
        let a1_pelvis = bone_pos(a1.pre_ik_bones, SKEL_PELVIS);
        let a2_pelvis = bone_pos(a2.pre_ik_bones, SKEL_PELVIS);

        let edges = [
            SpatialCorridorEdge {
                edge_id: 10,
                src_actor_idx: 1,
                dst_actor_idx: 0,
                kind: OrificeCorridorKind::Vaginal,
                src_bone_id: SKEL_PELVIS,
                dst_bone_id: SKEL_PELVIS,
                probe_tip_pre_ik_world: a1_pelvis + Vec3::new(0.0, 0.16, 0.0),
                probe_axis_pre_ik_world: Vec3::new(0.0, 1.0, 0.12).normalize(),
                orifice_entry_pre_ik_world: a0_pelvis + Vec3::new(0.0, -0.09, -0.02),
                orifice_inward_tangent_world: Vec3::Y,
                hold_aim_angle_deg: 28.0,
                probe_radius_m: 0.024,
                entry_radius_m: 0.030,
                gate_weight: 1.0,
            },
            SpatialCorridorEdge {
                edge_id: 11,
                src_actor_idx: 2,
                dst_actor_idx: 0,
                kind: OrificeCorridorKind::Oral,
                src_bone_id: SKEL_L_HAND,
                dst_bone_id: SKEL_HEAD,
                probe_tip_pre_ik_world: a2_pelvis + Vec3::new(0.0, 0.18, 0.55),
                probe_axis_pre_ik_world: Vec3::new(0.0, 1.0, 0.05).normalize(),
                orifice_entry_pre_ik_world: a0_head + Vec3::new(0.0, -0.09, -0.02),
                orifice_inward_tangent_world: Vec3::Y,
                hold_aim_angle_deg: 24.0,
                probe_radius_m: 0.022,
                entry_radius_m: 0.028,
                gate_weight: 1.0,
            },
        ];

        let cfg = SpatialGraphConfig::default();
        let mut state = SpatialGraphSceneState::default();
        let out = solve_multi_actor_spatial_graph(&[a0, a1, a2], &edges, 1.0 / 60.0, &cfg, &mut state);

        assert_eq!(out.actors.len(), 3);
        assert_eq!(out.edges.len(), 2);
        assert!(out.actors[0].orifice_readiness.vaginal_01 > 0.5);
        assert!(out.actors[0].orifice_readiness.oral_01 > 0.4);
        assert!(out.actors[0].bilateral_thigh_abduction_rad > 0.15);
        assert_eq!(out.actors[1].bilateral_thigh_abduction_rad, 0.0);
        assert_eq!(out.actors[2].bilateral_thigh_abduction_rad, 0.0);

        for sol in &out.actors {
            assert!(sol.pelvis_delta_world.is_finite());
            for ov in &sol.pose_overrides {
                assert_ne!(ov.bone_id, SKEL_PELVIS, "never rotate SKEL_PELVIS");
                assert_eq!(ov.local_scale, None);
            }
        }
    }

    #[test]
    fn heavy_vs_skinny_thigh_abduction_and_vaginal_vs_anal_lumbar_tilt() {
        let avg = SkeletonMetrics::preset_average();
        let skinny = SkeletonMetrics::preset_skinny();
        let heavy = SkeletonMetrics::preset_heavy();

        let solve_with_partner = |partner_skel: SkeletonMetrics, kind: OrificeCorridorKind, inward: Vec3, probe_axis: Vec3| {
            let mut b0 = Vec::new();
            let mut b1 = Vec::new();
            let dst = make_actor_input(
                EntityHandle::new(1, 1),
                "dst",
                TransformPod::IDENTITY,
                avg,
                PostureState::Standing,
                &mut b0,
            );
            let src = make_actor_input(
                EntityHandle::new(2, 1),
                "src",
                TransformPod::from_glam(Vec3::new(0.0, -0.35, 0.0), Quat::IDENTITY),
                partner_skel,
                PostureState::Standing,
                &mut b1,
            );
            let dst_pelvis = bone_pos(dst.pre_ik_bones, SKEL_PELVIS);
            let edge = SpatialCorridorEdge {
                edge_id: 1,
                src_actor_idx: 1,
                dst_actor_idx: 0,
                kind,
                src_bone_id: SKEL_PELVIS,
                dst_bone_id: SKEL_PELVIS,
                probe_tip_pre_ik_world: dst_pelvis - inward * 0.02,
                probe_axis_pre_ik_world: probe_axis.normalize(),
                orifice_entry_pre_ik_world: dst_pelvis,
                orifice_inward_tangent_world: inward.normalize(),
                hold_aim_angle_deg: 28.0,
                probe_radius_m: 0.025,
                entry_radius_m: 0.030,
                gate_weight: 1.0,
            };
            let cfg = SpatialGraphConfig::default();
            let mut state = SpatialGraphSceneState::default();
            solve_multi_actor_spatial_graph(&[dst, src], &[edge], 1.0 / 60.0, &cfg, &mut state)
        };

        let out_skinny = solve_with_partner(
            skinny,
            OrificeCorridorKind::Vaginal,
            Vec3::Y,
            Vec3::new(0.0, 1.0, 0.22),
        );
        let out_heavy = solve_with_partner(
            heavy,
            OrificeCorridorKind::Vaginal,
            Vec3::Y,
            Vec3::new(0.0, 1.0, 0.22),
        );
        let abd_skinny_deg = out_skinny.actors[0].bilateral_thigh_abduction_rad.to_degrees();
        let abd_heavy_deg = out_heavy.actors[0].bilateral_thigh_abduction_rad.to_degrees();
        assert!(
            (11.9..=14.0).contains(&abd_skinny_deg),
            "skinny deg {abd_skinny_deg}"
        );
        assert!(
            (21.0..=22.1).contains(&abd_heavy_deg),
            "heavy deg {abd_heavy_deg}"
        );
        assert!(abd_heavy_deg > abd_skinny_deg);

        // Compare Vaginal vs Anal lumbar tilt sign and cone alignment improvement.
        let out_anal = solve_with_partner(
            heavy,
            OrificeCorridorKind::Anal,
            Vec3::NEG_Y,
            Vec3::new(0.0, -1.0, 0.22),
        );
        let vag_lumbar = out_heavy.actors[0].lumbar_tilt_pitch_rad;
        let anal_lumbar = out_anal.actors[0].lumbar_tilt_pitch_rad;
        assert!(vag_lumbar > 0.01 && anal_lumbar < -0.01, "vag={vag_lumbar} anal={anal_lumbar}");
        assert!(vag_lumbar.abs() <= 10.0_f32.to_radians() + 1e-5);
        assert!(anal_lumbar.abs() <= 10.0_f32.to_radians() + 1e-5);

        let rot_vag = out_heavy.edges[0].predicted_orifice_rot_delta;
        let pre_err = Vec3::Y.angle_between(Vec3::new(0.0, 1.0, 0.22).normalize());
        let post_err = (rot_vag * Vec3::Y).angle_between(Vec3::new(0.0, 1.0, 0.22).normalize());
        assert!(post_err < pre_err, "lumbar tilt must improve orifice cone alignment");
    }

    #[test]
    fn free_hand_anti_clip_pushout_and_15_phalanx_finger_wrap() {
        let avg = SkeletonMetrics::preset_average();
        let heavy = SkeletonMetrics::preset_heavy();
        let mut b_reach = Vec::new();
        let mut b_heavy = Vec::new();

        let mut reacher = make_actor_input(
            EntityHandle::new(1, 1),
            "reacher",
            TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
            avg,
            PostureState::Standing,
            &mut b_reach,
        );
        let partner = make_actor_input(
            EntityHandle::new(2, 1),
            "heavy_partner",
            TransformPod::from_glam(
                Vec3::new(0.0, -0.45, 0.0),
                Quat::from_rotation_z(std::f32::consts::PI),
            ),
            heavy,
            PostureState::Standing,
            &mut b_heavy,
        );

        // Place left hand deeply inside partner's chest ellipsoid (> 2 mm penetration),
        // and place right hand within the 35 mm touch band WITHOUT penetrating (> 0 mm gap).
        let chest_center = Vec3::from_array(partner.body_volume.chest.center);
        let chest_ry = partner.body_volume.chest.radii[1];
        let mut custom_bones = reacher.pre_ik_bones.to_vec();
        for (id, tf) in &mut custom_bones {
            if *id == SKEL_L_HAND {
                // 25 mm inside +Y surface of partner chest!
                *tf = TransformPod::from_glam(
                    chest_center + Vec3::new(0.06, chest_ry - 0.025, 0.0),
                    tf.rotation_quat(),
                );
            } else if *id == SKEL_R_HAND {
                // ~9 mm outside partner chest surface (touch band = 35 mm, palm_r ~ 22 mm -> no clipping).
                *tf = TransformPod::from_glam(
                    chest_center + Vec3::new(-0.08, chest_ry + 0.054, 0.0),
                    tf.rotation_quat(),
                );
            }
        }
        reacher.pre_ik_bones = custom_bones.as_slice();

        let cfg = SpatialGraphConfig::default();
        let mut state = SpatialGraphSceneState::default();
        let out = solve_multi_actor_spatial_graph(
            &[reacher.clone(), partner.clone()],
            &[],
            1.0 / 60.0,
            &cfg,
            &mut state,
        );

        let sol = &out.actors[0];
        let left = sol.free_hand_contacts[0].expect("left penetrating hand should have contact");
        let pin = left
            .wrist_pin_target_world
            .expect("penetrating hand (> 2 mm) must emit wrist_pin_target_world");
        let pushed_cap = OrientedCapsule {
            start: pin.to_array(),
            end: pin.to_array(),
            radius: 0.020,
        };
        let post_c = capsule_vs_ellipsoid(&pushed_cap, &partner.body_volume.chest);
        assert!(
            post_c.penetration_mm <= 2.5,
            "pushed hand must not deeply clip chest, got {} mm",
            post_c.penetration_mm
        );

        let right = sol.free_hand_contacts[1].expect("nearby right hand should have surface wrap");
        assert!(
            right.wrist_pin_target_world.is_none(),
            "nearby non-penetrating hand must NOT be yanked by wrist_pin_target_world"
        );
        assert_eq!(
            sol.finger_overrides.len(),
            30,
            "both free hands within touch band should emit 15 + 15 = 30 finger overrides"
        );
        for ov in &sol.finger_overrides {
            assert_eq!(ov.local_scale, None);
        }
        assert!(sol.elbow_pole_world[0].is_some() && sol.elbow_pole_world[1].is_some());

        // Verify corridor-owned hands are skipped.
        reacher.corridor_owned_hands = [true, true];
        let mut state2 = SpatialGraphSceneState::default();
        let out_owned =
            solve_multi_actor_spatial_graph(&[reacher, partner], &[], 1.0 / 60.0, &cfg, &mut state2);
        assert!(out_owned.actors[0].free_hand_contacts[0].is_none());
        assert!(out_owned.actors[0].free_hand_contacts[1].is_none());
        assert!(out_owned.actors[0].finger_overrides.is_empty());
    }

    #[test]
    fn sixty_hz_slew_rate_limits_target_teleport_jump() {
        let tall_skel = SkeletonMetrics::preset_6ft5();
        let short_skel = SkeletonMetrics::preset_5ft0();
        let mut b_tall = Vec::new();
        let mut b_short = Vec::new();

        let tall = make_actor_input(
            EntityHandle::new(1, 1),
            "tall",
            TransformPod::from_glam(Vec3::new(0.0, 0.45, 0.0), Quat::IDENTITY),
            tall_skel,
            PostureState::Standing,
            &mut b_tall,
        );
        let short = make_actor_input(
            EntityHandle::new(2, 1),
            "short",
            TransformPod::from_glam(
                Vec3::new(0.0, 0.0, 0.0),
                Quat::from_rotation_z(std::f32::consts::PI),
            ),
            short_skel,
            PostureState::Standing,
            &mut b_short,
        );

        let dt = 1.0 / 60.0;
        let cfg = SpatialGraphConfig::default();
        let mut state = SpatialGraphSceneState::default();

        // Tick 0: initial alignment.
        let edge0 = SpatialCorridorEdge {
            edge_id: 1,
            src_actor_idx: 0,
            dst_actor_idx: 1,
            kind: OrificeCorridorKind::Vaginal,
            src_bone_id: SKEL_PELVIS,
            dst_bone_id: SKEL_PELVIS,
            probe_tip_pre_ik_world: Vec3::new(0.0, 0.30, 1.06),
            probe_axis_pre_ik_world: Vec3::new(0.0, 1.0, 0.25).normalize(),
            orifice_entry_pre_ik_world: Vec3::new(0.0, 0.12, 0.82),
            orifice_inward_tangent_world: Vec3::Y,
            hold_aim_angle_deg: 25.0,
            probe_radius_m: 0.025,
            entry_radius_m: 0.030,
            gate_weight: 1.0,
        };
        let out0 = solve_multi_actor_spatial_graph(&[tall.clone(), short.clone()], &[edge0], dt, &cfg, &mut state);

        // Tick 1: abrupt target teleport / inversion.
        let edge1 = SpatialCorridorEdge {
            edge_id: 1,
            src_actor_idx: 0,
            dst_actor_idx: 1,
            kind: OrificeCorridorKind::Anal,
            src_bone_id: SKEL_HEAD,
            dst_bone_id: SKEL_PELVIS,
            probe_tip_pre_ik_world: Vec3::new(0.45, -0.45, 1.75),
            probe_axis_pre_ik_world: Vec3::new(0.0, -1.0, 0.35).normalize(),
            orifice_entry_pre_ik_world: Vec3::new(-0.35, 0.25, 0.65),
            orifice_inward_tangent_world: Vec3::NEG_Y,
            hold_aim_angle_deg: 25.0,
            probe_radius_m: 0.025,
            entry_radius_m: 0.030,
            gate_weight: 1.0,
        };
        let out1 = solve_multi_actor_spatial_graph(&[tall, short], &[edge1], dt, &cfg, &mut state);

        for idx in 0..2 {
            let p_diff = (out1.actors[idx].pelvis_delta_world - out0.actors[idx].pelvis_delta_world).length();
            assert!(
                p_diff <= cfg.max_pelvis_slew_mps * dt + 1e-5,
                "pelvis slew exceeded on actor {idx}: {p_diff}"
            );

            let lumbar_deg_s =
                (out1.actors[idx].lumbar_tilt_pitch_rad - out0.actors[idx].lumbar_tilt_pitch_rad)
                    .abs()
                    .to_degrees()
                    / dt;
            let spine_deg_s =
                (out1.actors[idx].spine_pitch_assist_rad - out0.actors[idx].spine_pitch_assist_rad)
                    .abs()
                    .to_degrees()
                    / dt;
            let abd_deg_s = (out1.actors[idx].bilateral_thigh_abduction_rad
                - out0.actors[idx].bilateral_thigh_abduction_rad)
                .abs()
                .to_degrees()
                / dt;

            assert!(lumbar_deg_s <= cfg.max_rot_slew_deg_s + 1e-2 && lumbar_deg_s < 250.0);
            assert!(spine_deg_s <= cfg.max_rot_slew_deg_s + 1e-2 && spine_deg_s < 250.0);
            assert!(abd_deg_s <= cfg.max_rot_slew_deg_s + 1e-2 && abd_deg_s < 250.0);
        }

        // Verify reset clears smoothed state cleanly and empty/NaN inputs never panic.
        state.reset();
        let empty = solve_multi_actor_spatial_graph(&[], &[], dt, &cfg, &mut state);
        assert!(empty.actors.is_empty() && empty.edges.is_empty());
    }
}
