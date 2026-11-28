use std::collections::BTreeMap;

use backlot_bridge::{InternedId, SkeletonHash, SkeletonMetrics};
use glam::Vec3;
use serde::{Deserialize, Serialize};

/// N-actor proportion-pair cache key (handles 1-actor, 2-actor, and N-actor scenes cleanly).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProportionPairKey {
    pub anim_hash: InternedId,
    pub role_slot_hash: InternedId,
    pub actor_skeleton: SkeletonHash,
    pub target_skeleton_or_anchor: u64,
}

/// Caches calibrated/user-tweaked IK target offset deltas per proportion pair.
#[derive(Debug, Default)]
pub struct ProportionCache {
    offsets: BTreeMap<ProportionPairKey, [f32; 3]>,
}

impl ProportionCache {
    pub fn insert(&mut self, key: ProportionPairKey, offset_m: [f32; 3]) {
        self.offsets.insert(key, offset_m);
    }

    pub fn get(&self, key: &ProportionPairKey) -> [f32; 3] {
        self.offsets.get(key).copied().unwrap_or([0.0, 0.0, 0.0])
    }

    pub fn len(&self) -> usize {
        self.offsets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }
}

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
    if !upper_len.is_finite()
        || !lower_len.is_finite()
        || upper_len <= 1e-4
        || lower_len <= 1e-4
        || !root.is_finite()
        || !target.is_finite()
    {
        return TwoBoneIkResult {
            mid_joint: root.to_array(),
            end_effector: root.to_array(),
            error_mm: if root.is_finite() && target.is_finite() {
                (target - root).length() * 1000.0
            } else {
                0.0
            },
            bend_angle_deg: 0.0,
            hyperextension_clamped: false,
            pole_flip_detected: false,
        };
    }

    let to_target = target - root;
    let raw_dist = to_target.length();
    let max_reach = ((upper_len + lower_len) * 0.995).max(1e-4);
    let min_reach = (upper_len - lower_len)
        .abs()
        .min(max_reach * 0.99)
        .max(0.02_f32.min(max_reach * 0.99));

    let hyperextension_clamped = raw_dist > max_reach;
    let clamped_dist = raw_dist.clamp(min_reach, max_reach);

    let dir = if raw_dist > 1e-5 {
        to_target / raw_dist
    } else {
        Vec3::Y
    };

    // Derive an orthonormal bend plane from the bone-local pole hint.
    let to_pole = if pole_hint.is_finite() {
        pole_hint - root
    } else {
        Vec3::ZERO
    };
    let proj = to_pole - dir * to_pole.dot(dir);
    let (bend_axis, pole_flip_detected) = if proj.length_squared() > 1e-6 {
        (proj.normalize(), false)
    } else {
        // Fallback perpendicular axis if pole is collinear with limb axis.
        let fallback = if dir.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        (dir.cross(fallback).normalize(), true)
    };

    // Law of cosines for shoulder/hip angle (alpha) and elbow/knee interior angle (gamma).
    let cos_alpha = ((upper_len * upper_len + clamped_dist * clamped_dist - lower_len * lower_len)
        / (2.0 * upper_len * clamped_dist))
        .clamp(-1.0, 1.0);
    let sin_alpha = (1.0 - cos_alpha * cos_alpha).max(0.0).sqrt();

    let mid = root + dir * (upper_len * cos_alpha) + bend_axis * (upper_len * sin_alpha);
    let end = root + dir * clamped_dist;

    let cos_gamma = ((upper_len * upper_len + lower_len * lower_len - clamped_dist * clamped_dist)
        / (2.0 * upper_len * lower_len))
        .clamp(-1.0, 1.0);
    let bend_angle_deg = 180.0 - cos_gamma.acos().to_degrees();
    let error_mm = (end - target).length() * 1000.0;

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
    let a_pelvis_z = ground_z + (actor_a.pelvis_height_mm + actor_a.heel_offset_mm) as f32 / 1000.0;
    let a_shoulder_z = ground_z + (actor_a.shoulder_height_mm + actor_a.heel_offset_mm) as f32 / 1000.0;
    let b_pelvis_z = ground_z + (actor_b.pelvis_height_mm + actor_b.heel_offset_mm) as f32 / 1000.0;
    let b_shoulder_z = ground_z + (actor_b.shoulder_height_mm + actor_b.heel_offset_mm) as f32 / 1000.0;

    let upper_leg = actor_a.upper_leg_mm as f32 / 1000.0;
    let lower_leg = actor_a.lower_leg_mm as f32 / 1000.0;
    let heel_m = actor_a.heel_offset_mm as f32 / 1000.0;

    // Standing pelvis height uses 0.99 * (upper_leg + lower_leg) so feet rest at heel height, never floating.
    let standing_pelvis_z = a_pelvis_z.min(ground_z + heel_m + (upper_leg + lower_leg) * 0.99);

    // Step 1-2: Compute feasible pelvis drop clamped by max_knee_flex_deg relative to actual standing hip height.
    let height_delta = (a_shoulder_z - b_shoulder_z).max(0.0);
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
    let adjusted_shoulder_z = a_shoulder_z - pelvis_drop_m;

    // Step 3: Solve lower-body foot IK to ground plane (respecting heel_offset_mm).
    let hip_pos = Vec3::new(0.0, 0.0, adjusted_pelvis_z);
    let foot_target = Vec3::new(0.0, 0.0, ground_z + heel_m);
    let knee_pole = Vec3::new(0.0, 0.4, adjusted_pelvis_z * 0.5);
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
        b_shoulder_z + cached_offset_m[2],
    );
    // Anatomically behind & below the shoulder so forward/upward reaches (like uppercuts) never go collinear.
    let elbow_pole = Vec3::new(0.0, -0.15, adjusted_shoulder_z - 0.35);
    let arm_ik = solve_two_bone_ik(shoulder_pos, partner_target, elbow_pole, upper_arm, lower_arm);

    AlignmentProbeReport {
        actor_a_height_mm: actor_a.shoulder_height_mm + 260,
        actor_b_height_mm: actor_b.shoulder_height_mm + 260,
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
            ("foot".into(), [separation_m, ground_z]),
            ("pelvis".into(), [separation_m, b_pelvis_z]),
            ("shoulder".into(), [separation_m, b_shoulder_z]),
            ("head".into(), [separation_m, b_shoulder_z + 0.24]),
        ],
    }
}
