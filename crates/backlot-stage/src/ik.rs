use backlot_bridge::{limb_chain_bone_ids, LimbSlot, SkeletonMetrics, TransformPod};
use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Result of an analytic Two-Bone IK solve with soft-stretch clamping and bone-local pole hints.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TwoBoneIkResult {
    pub mid_joint: [f32; 3],
    pub end_effector: [f32; 3],
    pub error_mm: f32,
    pub bend_angle_deg: f32,
    pub hyperextension_clamped: bool,
    pub pole_flip_detected: bool,
}

/// Analytic Law-of-Cosines Two-Bone IK solver with 0.995 soft-stretch clamping
/// to prevent knee/elbow hyperextension popping and explicit pole-vector validation.
pub fn solve_two_bone_ik(
    root: Vec3,
    target: Vec3,
    pole_hint: Vec3,
    upper_len: f32,
    lower_len: f32,
) -> TwoBoneIkResult {
    let safe_root = if root.is_finite() { root } else { Vec3::ZERO };
    if !upper_len.is_finite()
        || !lower_len.is_finite()
        || upper_len <= 1e-4
        || lower_len <= 1e-4
        || !root.is_finite()
        || !target.is_finite()
        || !(upper_len + lower_len).is_finite()
    {
        let diff_len = if root.is_finite() && target.is_finite() {
            let d = (target - root).length();
            if d.is_finite() {
                d * 1000.0
            } else {
                0.0
            }
        } else {
            0.0
        };
        return TwoBoneIkResult {
            mid_joint: safe_root.to_array(),
            end_effector: safe_root.to_array(),
            error_mm: if diff_len.is_finite() { diff_len } else { 0.0 },
            bend_angle_deg: 0.0,
            hyperextension_clamped: false,
            pole_flip_detected: false,
        };
    }

    let to_target = target - root;
    let raw_dist = to_target.length();
    if !to_target.is_finite() || !raw_dist.is_finite() {
        return TwoBoneIkResult {
            mid_joint: root.to_array(),
            end_effector: root.to_array(),
            error_mm: 0.0,
            bend_angle_deg: 0.0,
            hyperextension_clamped: false,
            pole_flip_detected: false,
        };
    }

    let max_reach = ((upper_len + lower_len) * 0.995).max(1e-4);
    let diff_reach = (upper_len - lower_len).abs();
    let min_reach = diff_reach
        .max(0.02_f32.min(max_reach * 0.99))
        .min(max_reach);

    let hyperextension_clamped = raw_dist > max_reach;
    let clamped_dist = raw_dist.clamp(min_reach, max_reach);

    let dir = if raw_dist > 1e-5 {
        to_target / raw_dist
    } else {
        Vec3::Y
    };

    // Derive an orthonormal bend plane from the bone-local pole hint.
    let to_pole = if pole_hint.is_finite() && (pole_hint - root).is_finite() {
        pole_hint - root
    } else {
        Vec3::ZERO
    };
    let proj = to_pole - dir * to_pole.dot(dir);
    let proj_len_sq = proj.length_squared();
    let (bend_axis, pole_flip_detected) = if proj_len_sq.is_finite() && proj_len_sq > 1e-6 {
        (proj / proj_len_sq.sqrt(), false)
    } else {
        // Fallback perpendicular axis if pole is collinear with limb axis.
        let fallback = if dir.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        (dir.cross(fallback).normalize(), true)
    };

    // Law of cosines for shoulder/hip angle (alpha) and elbow/knee interior angle (gamma).
    let denom_alpha = 2.0 * upper_len * clamped_dist;
    let cos_alpha_raw = (upper_len * upper_len + clamped_dist * clamped_dist - lower_len * lower_len)
        / denom_alpha;
    let cos_alpha = if cos_alpha_raw.is_finite() {
        cos_alpha_raw.clamp(-1.0, 1.0)
    } else {
        1.0
    };
    let sin_alpha = (1.0 - cos_alpha * cos_alpha).max(0.0).sqrt();

    let mid = root + dir * (upper_len * cos_alpha) + bend_axis * (upper_len * sin_alpha);
    let end = root + dir * clamped_dist;

    let denom_gamma = 2.0 * upper_len * lower_len;
    let cos_gamma_raw = (upper_len * upper_len + lower_len * lower_len - clamped_dist * clamped_dist)
        / denom_gamma;
    let cos_gamma = if cos_gamma_raw.is_finite() {
        cos_gamma_raw.clamp(-1.0, 1.0)
    } else {
        1.0
    };
    let bend_angle_deg = 180.0 - cos_gamma.acos().to_degrees();
    let err = (end - target).length() * 1000.0;
    let error_mm = if err.is_finite() { err } else { 0.0 };

    TwoBoneIkResult {
        mid_joint: mid.to_array(),
        end_effector: end.to_array(),
        error_mm,
        bend_angle_deg,
        hyperextension_clamped,
        pole_flip_detected,
    }
}

/// Numeric + 2D sagittal diagnostics produced by the 6-step height-delta alignment pipeline
/// (used by `backlot-cli ik-probe` for both AI invariant checks and standalone SVG/HTML inspection).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlignmentProbeReport {
    pub actor_a_height_mm: u16,
    pub actor_b_height_mm: u16,
    pub pelvis_drop_mm: f32,
    pub knee_flex_deg: f32,
    pub foot_penetration_mm: f32,
    pub hand_error_mm: f32,
    pub hyperextension_clamped: bool,
    pub pole_flip_detected: bool,
    /// Simplified 2D (y_forward, z_up) joint coordinates in meters for SVG stick-figure export.
    pub actor_a_joints_2d: Vec<(String, [f32; 2])>,
    pub actor_b_joints_2d: Vec<(String, [f32; 2])>,
}

/// Runs the deterministic 6-step height-delta alignment pipeline for a pair of actors
/// standing `separation_m` apart on a ground plane at `ground_z` (e.g., 6'5" reaching 5'0" shoulder).
pub fn solve_pair_alignment_probe(
    actor_a: SkeletonMetrics,
    actor_b: SkeletonMetrics,
    separation_m: f32,
    ground_z: f32,
    allow_pelvis_compensation: bool,
    max_knee_flex_deg: f32,
    cached_offset_m: [f32; 3],
) -> AlignmentProbeReport {
    let separation_m = if separation_m.is_finite() {
        separation_m
    } else {
        0.0
    };
    let ground_z = if ground_z.is_finite() { ground_z } else { 0.0 };
    let max_knee_flex_deg = if max_knee_flex_deg.is_finite() {
        max_knee_flex_deg
    } else {
        0.0
    };
    let cached_offset_m = [
        if cached_offset_m[0].is_finite() {
            cached_offset_m[0]
        } else {
            0.0
        },
        if cached_offset_m[1].is_finite() {
            cached_offset_m[1]
        } else {
            0.0
        },
        if cached_offset_m[2].is_finite() {
            cached_offset_m[2]
        } else {
            0.0
        },
    ];

    let a_pelvis_z =
        ground_z + (actor_a.pelvis_height_mm as u32 + actor_a.heel_offset_mm as u32) as f32 / 1000.0;
    let a_shoulder_z = ground_z
        + (actor_a.shoulder_height_mm as u32 + actor_a.heel_offset_mm as u32) as f32 / 1000.0;
    let b_pelvis_z =
        ground_z + (actor_b.pelvis_height_mm as u32 + actor_b.heel_offset_mm as u32) as f32 / 1000.0;
    let b_shoulder_z = ground_z
        + (actor_b.shoulder_height_mm as u32 + actor_b.heel_offset_mm as u32) as f32 / 1000.0;

    let upper_leg = actor_a.upper_leg_mm as f32 / 1000.0;
    let lower_leg = actor_a.lower_leg_mm as f32 / 1000.0;
    let heel_m = actor_a.heel_offset_mm as f32 / 1000.0;

    // Standing pelvis height uses 0.99 * (upper_leg + lower_leg) so feet rest at heel height, never floating.
    let standing_pelvis_z = a_pelvis_z.min(ground_z + heel_m + (upper_leg + lower_leg) * 0.99);
    let standing_drop = (a_pelvis_z - standing_pelvis_z).max(0.0);

    let b_upper_leg = (actor_b.upper_leg_mm as f32 / 1000.0).max(0.05);
    let b_lower_leg = (actor_b.lower_leg_mm as f32 / 1000.0).max(0.05);
    let b_heel_m = actor_b.heel_offset_mm as f32 / 1000.0;
    let b_standing_pelvis_z =
        b_pelvis_z.min(ground_z + b_heel_m + (b_upper_leg + b_lower_leg) * 0.99);
    let b_standing_drop = (b_pelvis_z - b_standing_pelvis_z).max(0.0);
    let b_adjusted_shoulder_z = b_shoulder_z - b_standing_drop;

    // Step 1-2: Compute feasible pelvis drop clamped by max_knee_flex_deg relative to actual standing hip height.
    let height_delta = (a_shoulder_z - standing_drop - b_adjusted_shoulder_z).max(0.0);
    let max_rad = max_knee_flex_deg.clamp(0.0, 85.0).to_radians();
    let min_hip_to_foot = (upper_leg * upper_leg + lower_leg * lower_leg
        - 2.0 * upper_leg * lower_leg * (std::f32::consts::PI - max_rad).cos())
    .max(0.01)
    .sqrt();
    let standing_hip_to_foot = (standing_pelvis_z - (ground_z + heel_m)).max(0.0);
    let max_drop_from_knee = (standing_hip_to_foot - min_hip_to_foot).max(0.0);

    let pelvis_drop_m = if allow_pelvis_compensation {
        (height_delta * 0.55).min(max_drop_from_knee).max(0.0)
    } else {
        0.0
    };

    let adjusted_pelvis_z = standing_pelvis_z - pelvis_drop_m;
    let adjusted_shoulder_z = a_shoulder_z - standing_drop - pelvis_drop_m;

    // Step 3: Solve lower-body foot IK to ground plane (respecting heel_offset_mm).
    let hip_pos = Vec3::new(0.0, 0.0, adjusted_pelvis_z);
    let foot_target = Vec3::new(0.0, 0.0, ground_z + heel_m);
    let knee_pole = Vec3::new(0.0, 0.4, ground_z + (adjusted_pelvis_z - ground_z) * 0.5);
    let leg_ik = solve_two_bone_ik(hip_pos, foot_target, knee_pole, upper_leg, lower_leg);
    let foot_penetration_mm = ((ground_z + heel_m) - leg_ik.end_effector[2]).max(0.0) * 1000.0;

    // Step 4-5: Solve upper-body arm Two-Bone IK toward partner B's Spine3/shoulder target.
    let arm_len = (actor_a.arm_span_mm as f32 / 1000.0) * 0.42;
    let upper_arm = arm_len * 0.52;
    let lower_arm = arm_len * 0.48;
    let shoulder_pos = Vec3::new(0.0, 0.0, adjusted_shoulder_z);
    let partner_target = Vec3::new(
        cached_offset_m[0],
        separation_m + cached_offset_m[1],
        b_adjusted_shoulder_z + cached_offset_m[2],
    );
    // Anatomically behind & below the shoulder so forward/upward reaches (like uppercuts) never go collinear.
    let elbow_pole = Vec3::new(0.0, -0.15, adjusted_shoulder_z - 0.35);
    let arm_ik = solve_two_bone_ik(shoulder_pos, partner_target, elbow_pole, upper_arm, lower_arm);

    // Solve Actor B's standing leg and relaxed arm facing Actor A (-Y) so both rigs have full 7-joint chains.
    let b_hip_pos = Vec3::new(0.0, separation_m, b_standing_pelvis_z);
    let b_foot_target = Vec3::new(0.0, separation_m, ground_z + b_heel_m);
    let b_knee_pole = Vec3::new(
        0.0,
        separation_m - 0.4,
        ground_z + (b_standing_pelvis_z - ground_z) * 0.5,
    );
    let b_leg_ik = solve_two_bone_ik(
        b_hip_pos,
        b_foot_target,
        b_knee_pole,
        b_upper_leg,
        b_lower_leg,
    );

    let b_arm_len = ((actor_b.arm_span_mm as f32 / 1000.0) * 0.42).max(0.10);
    let b_upper_arm = b_arm_len * 0.52;
    let b_lower_arm = b_arm_len * 0.48;
    let b_shoulder_pos = Vec3::new(0.0, separation_m, b_adjusted_shoulder_z);
    let b_hand_target = Vec3::new(
        0.0,
        separation_m - b_arm_len * 0.24,
        b_adjusted_shoulder_z - b_arm_len * 0.82,
    );
    let b_elbow_pole = Vec3::new(0.0, separation_m + 0.15, b_adjusted_shoulder_z - 0.35);
    let b_arm_ik = solve_two_bone_ik(
        b_shoulder_pos,
        b_hand_target,
        b_elbow_pole,
        b_upper_arm,
        b_lower_arm,
    );

    AlignmentProbeReport {
        actor_a_height_mm: actor_a.shoulder_height_mm.saturating_add(260),
        actor_b_height_mm: actor_b.shoulder_height_mm.saturating_add(260),
        pelvis_drop_mm: pelvis_drop_m * 1000.0,
        knee_flex_deg: leg_ik.bend_angle_deg,
        foot_penetration_mm,
        hand_error_mm: arm_ik.error_mm,
        hyperextension_clamped: arm_ik.hyperextension_clamped || leg_ik.hyperextension_clamped,
        pole_flip_detected: arm_ik.pole_flip_detected || leg_ik.pole_flip_detected,
        actor_a_joints_2d: vec![
            ("foot".into(), [leg_ik.end_effector[1], leg_ik.end_effector[2]]),
            ("knee".into(), [leg_ik.mid_joint[1], leg_ik.mid_joint[2]]),
            ("pelvis".into(), [0.0, adjusted_pelvis_z]),
            ("shoulder".into(), [0.0, adjusted_shoulder_z]),
            ("head".into(), [0.0, adjusted_shoulder_z + 0.24]),
            ("elbow".into(), [arm_ik.mid_joint[1], arm_ik.mid_joint[2]]),
            ("hand".into(), [arm_ik.end_effector[1], arm_ik.end_effector[2]]),
        ],
        actor_b_joints_2d: vec![
            ("foot".into(), [b_leg_ik.end_effector[1], b_leg_ik.end_effector[2]]),
            ("knee".into(), [b_leg_ik.mid_joint[1], b_leg_ik.mid_joint[2]]),
            ("pelvis".into(), [separation_m, b_standing_pelvis_z]),
            ("shoulder".into(), [separation_m, b_adjusted_shoulder_z]),
            ("head".into(), [separation_m, b_adjusted_shoulder_z + 0.24]),
            ("elbow".into(), [b_arm_ik.mid_joint[1], b_arm_ik.mid_joint[2]]),
            ("hand".into(), [b_arm_ik.end_effector[1], b_arm_ik.end_effector[2]]),
        ],
    }
}

/// Input parameters for a true 3D bone-space Two-Bone IK solve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoneSpaceIkInput {
    pub root_transform: TransformPod,
    pub skeleton: SkeletonMetrics,
    pub limb: LimbSlot,
    pub target_world: Vec3,
    pub pole_hint_bone: Option<u16>,
}

/// Output of `solve_bone_space_ik`, recording whether live bone transforms were used
/// or the solver fell back to `SkeletonMetrics` estimates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoneSpaceIkSolution {
    pub used_live_bones: bool,
    pub upper_bone_id: u16,
    pub mid_bone_id: u16,
    pub end_bone_id: u16,
    pub root_world: [f32; 3],
    pub pole_world: [f32; 3],
    pub result: TwoBoneIkResult,
}

/// Solve Two-Bone IK in true 3D bone space using `actor_bones` (`WorldSnapshot::bones_for`),
/// falling back cleanly to `SkeletonMetrics` estimates when live bone transforms are absent.
pub fn solve_bone_space_ik(
    input: &BoneSpaceIkInput,
    actor_bones: &[(u16, TransformPod)],
) -> BoneSpaceIkSolution {
    let (upper_id, mid_id, end_id) = limb_chain_bone_ids(input.limb);
    let find_bone = |id: u16| -> Option<TransformPod> {
        actor_bones
            .iter()
            .find_map(|&(bone_id, tf)| (bone_id == id).then_some(tf))
    };

    if let (Some(upper_tf), Some(mid_tf), Some(end_tf)) =
        (find_bone(upper_id), find_bone(mid_id), find_bone(end_id))
    {
        let root_world = upper_tf.position_vec3();
        let mid_pos = mid_tf.position_vec3();
        let end_pos = end_tf.position_vec3();
        let upper_len = (mid_pos - root_world).length().max(0.05);
        let lower_len = (end_pos - mid_pos).length().max(0.05);
        let pole_world = input
            .pole_hint_bone
            .and_then(find_bone)
            .map_or(mid_pos, |tf| tf.position_vec3());

        let result = solve_two_bone_ik(
            root_world,
            input.target_world,
            pole_world,
            upper_len,
            lower_len,
        );
        return BoneSpaceIkSolution {
            used_live_bones: true,
            upper_bone_id: upper_id,
            mid_bone_id: mid_id,
            end_bone_id: end_id,
            root_world: root_world.to_array(),
            pole_world: pole_world.to_array(),
            result,
        };
    }

    let root_pos = input.root_transform.position_vec3();
    let root_rot = input.root_transform.rotation_quat();
    let (root_local, pole_local, upper_len, lower_len) = match input.limb {
        LimbSlot::LeftHand | LimbSlot::RightHand => {
            let sh_z = (input.skeleton.shoulder_height_mm as u32
                + input.skeleton.heel_offset_mm as u32) as f32
                / 1000.0;
            let arm_len = (input.skeleton.arm_span_mm as f32 / 1000.0) * 0.42;
            (
                Vec3::new(0.0, 0.0, sh_z),
                Vec3::new(0.0, -0.15, sh_z - 0.35),
                (arm_len * 0.52).max(0.10),
                (arm_len * 0.48).max(0.10),
            )
        }
        LimbSlot::LeftFoot | LimbSlot::RightFoot => {
            let pel_z = (input.skeleton.pelvis_height_mm as u32
                + input.skeleton.heel_offset_mm as u32) as f32
                / 1000.0;
            (
                Vec3::new(0.0, 0.0, pel_z),
                Vec3::new(0.0, 0.40, pel_z * 0.5),
                (input.skeleton.upper_leg_mm as f32 / 1000.0).max(0.10),
                (input.skeleton.lower_leg_mm as f32 / 1000.0).max(0.10),
            )
        }
    };

    let root_world = root_pos + root_rot * root_local;
    let pole_world = root_pos + root_rot * pole_local;
    let result = solve_two_bone_ik(
        root_world,
        input.target_world,
        pole_world,
        upper_len,
        lower_len,
    );

    BoneSpaceIkSolution {
        used_live_bones: false,
        upper_bone_id: upper_id,
        mid_bone_id: mid_id,
        end_bone_id: end_id,
        root_world: root_world.to_array(),
        pole_world: pole_world.to_array(),
        result,
    }
}
