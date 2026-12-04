use backlot_bridge::bones::{
    SKEL_HEAD, SKEL_L_CALF, SKEL_L_CLAVICLE, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND,
    SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_NECK_1, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_CLAVICLE,
    SKEL_R_FOOT, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0,
    SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3,
};
use backlot_bridge::{
    default_biped_bones, limb_chain_bone_ids, LimbSlot, SkeletonMetrics, TransformPod,
    BIPED_V1_PARENTS,
};
use glam::{Quat, Vec3};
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

/// $C^1$-smooth `tanh` soft-stretch distance mapping across `0.94..0.992 * (upper_len + lower_len)`
/// eliminating knee/elbow lock-out snap kinks while preserving exact reach continuity at `0.94 * L`.
pub fn soft_stretch_ik_reach(raw_dist: f32, upper_len: f32, lower_len: f32) -> (f32, bool) {
    let total_len = (upper_len + lower_len).max(1e-4);
    let soft_start = (total_len * 0.94).max(1e-4);
    let max_reach = (total_len * 0.992).max(soft_start + 1e-5);
    let soft_span = (max_reach - soft_start).max(1e-5);
    let diff_reach = (upper_len - lower_len).abs();
    let min_reach = diff_reach
        .max(0.02_f32.min(max_reach * 0.99))
        .min(max_reach);

    if raw_dist <= min_reach {
        (min_reach, false)
    } else if raw_dist <= soft_start {
        (raw_dist, false)
    } else {
        let u = ((raw_dist - soft_start) / soft_span).max(0.0);
        let damped = (soft_start + soft_span * u.tanh()).clamp(min_reach, max_reach);
        (damped, true)
    }
}

/// Analytic Law-of-Cosines Two-Bone IK solver with $C^1$ `tanh` soft-stretch clamping
/// across `0.94..0.992 * (L1 + L2)` to prevent knee/elbow hyperextension popping and
/// explicit pole-vector validation.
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

    let (clamped_dist, hyperextension_clamped) =
        soft_stretch_ik_reach(raw_dist, upper_len, lower_len);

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

fn adjust_signed_axis(val: f32, delta_m: f32) -> f32 {
    let orig_abs = val.abs();
    let min_mag = 0.005_f32.min(orig_abs);
    let new_mag = if delta_m < 0.0 {
        (orig_abs + delta_m).max(min_mag)
    } else {
        orig_abs + delta_m
    };
    val.signum() * new_mag
}

/// Compute region-aware surface clearance for a bone-local IK pin offset so hands/feet
/// land on the surface of skinny, muscular, or heavy meshes instead of clipping or floating.
pub fn compute_region_surface_clearance_m(
    target_skel: SkeletonMetrics,
    target_bone: Option<&str>,
    offset_local: Vec3,
) -> Vec3 {
    compute_region_surface_clearance_with_context_m(
        target_skel,
        target_bone,
        offset_local,
        None,
        None,
        None,
    )
}

/// Context-aware surface clearance in target canonical local frame (`-Y` forward, `+X` left, `+Z` up):
/// - Uses asymmetric `region_anterior_mm` for `-Y` offsets and `region_posterior_mm` for `+Y` offsets.
/// - Prevents zero-crossing sign flips on `Skinny` builds (clamping magnitude to `>= 0.005 m`).
/// - Uses `approach_dir_local` (target -> source in target-local frame) when `offset_local` is
///   near-zero so bone-center pins push outward toward the approaching limb (even on rear/side grabs).
/// - Incorporates `source_skel` arm/thigh radius delta for surface-to-surface contact.
pub fn compute_region_surface_clearance_with_context_m(
    target_skel: SkeletonMetrics,
    target_bone: Option<&str>,
    offset_local: Vec3,
    source_skel: Option<SkeletonMetrics>,
    source_limb: Option<LimbSlot>,
    approach_dir_local: Option<Vec3>,
) -> Vec3 {
    let safe_offset = if offset_local.is_finite() {
        offset_local
    } else {
        Vec3::ZERO
    };
    let baseline = SkeletonMetrics::preset_average();
    let src_radius_delta_m = match (source_skel, source_limb) {
        (Some(src), Some(LimbSlot::LeftHand | LimbSlot::RightHand)) => {
            ((src.effective_arm_radius_mm() as f32 - baseline.effective_arm_radius_mm() as f32)
                / 1000.0)
                .clamp(-0.04, 0.08)
        }
        (Some(src), Some(LimbSlot::LeftFoot | LimbSlot::RightFoot)) => {
            ((src.effective_thigh_radius_mm() as f32
                - baseline.effective_thigh_radius_mm() as f32)
                / 1000.0)
                .clamp(-0.04, 0.08)
        }
        (Some(src), None) => {
            ((src.limb_radius_mm as f32 - baseline.limb_radius_mm as f32) / 1000.0)
                .clamp(-0.04, 0.08)
        }
        (None, _) => 0.0,
    };

    let ant_delta_m = ((target_skel.region_anterior_mm(target_bone) as f32
        - baseline.region_anterior_mm(target_bone) as f32)
        / 1000.0
        + src_radius_delta_m)
        .clamp(-0.15, 0.30);
    let post_delta_m = ((target_skel.region_posterior_mm(target_bone) as f32
        - baseline.region_posterior_mm(target_bone) as f32)
        / 1000.0
        + src_radius_delta_m)
        .clamp(-0.15, 0.30);
    let half_width_delta_m = (((target_skel.region_width_mm(target_bone) as f32
        - baseline.region_width_mm(target_bone) as f32)
        * 0.5)
        / 1000.0
        + src_radius_delta_m)
        .clamp(-0.15, 0.30);

    let approach_xy = approach_dir_local
        .filter(|d| d.is_finite())
        .and_then(|d| {
            let horiz = Vec3::new(d.x, d.y, 0.0);
            (horiz.length_squared() > 1e-6).then(|| horiz.normalize())
        });

    let mut out = safe_offset;
    let bone_center_xy = safe_offset.x.abs() <= 1e-4 && safe_offset.y.abs() <= 1e-4;
    if bone_center_xy {
        let end_r_m = match source_limb {
            Some(LimbSlot::LeftHand | LimbSlot::RightHand) => 0.075 + src_radius_delta_m.max(0.0),
            Some(LimbSlot::LeftFoot | LimbSlot::RightFoot) => 0.045 + src_radius_delta_m.max(0.0),
            None => src_radius_delta_m.max(0.0),
        };
        if let Some(dir) = approach_xy {
            let surf_y = if dir.y > 0.0 {
                target_skel.region_posterior_mm(target_bone) as f32 / 1000.0
            } else {
                target_skel.region_anterior_mm(target_bone) as f32 / 1000.0
            };
            let surf_x = (target_skel.region_width_mm(target_bone) as f32 * 0.5) / 1000.0;
            if dir.y.abs() > 1e-4 {
                out.y = dir.y * (surf_y + end_r_m);
            }
            if dir.x.abs() > 1e-4 {
                out.x = dir.x * (surf_x + end_r_m);
            }
        } else if ant_delta_m > 0.0 {
            // Fallback when approach direction is unknown: bias outward along canonical forward (-Y).
            out.y -= ant_delta_m;
        }
    } else {
        if safe_offset.y.abs() > 1e-4 {
            let y_delta = if safe_offset.y < 0.0 {
                ant_delta_m
            } else {
                post_delta_m
            };
            out.y = adjust_signed_axis(safe_offset.y, y_delta);
        } else if let Some(dir) = approach_xy {
            let y_delta = if dir.y > 0.0 {
                post_delta_m
            } else {
                ant_delta_m
            };
            if y_delta > 0.0 {
                out.y += dir.y * y_delta;
            }
        }

        if safe_offset.x.abs() > 1e-4 {
            out.x = adjust_signed_axis(safe_offset.x, half_width_delta_m);
        } else if let Some(dir) = approach_xy {
            if half_width_delta_m > 0.0 {
                out.x += dir.x * half_width_delta_m;
            }
        }
    }

    out
}

/// Compute lateral pole-vector push-out (in source-actor canonical local space: `-Y` forward,
/// `Left = +X`, `Right = -X`) so wrapping forearms and shins bow outward around wider chests,
/// bellies, or hips instead of slicing through them.
pub fn compute_pole_pushout_offset_m(
    limb: LimbSlot,
    target_skel: SkeletonMetrics,
    target_bone: Option<&str>,
) -> Vec3 {
    compute_pole_pushout_offset_for_pair_m(
        limb,
        SkeletonMetrics::preset_average(),
        target_skel,
        target_bone,
    )
}

/// Pair-aware lateral pole-vector push-out incorporating target `region_width_mm`,
/// target `region_depth_mm`, and `source_skel` arm/thigh radius in canonical `-Y` forward space
/// (`LeftHand | LeftFoot => +X`, `RightHand | RightFoot => -X`).
pub fn compute_pole_pushout_offset_for_pair_m(
    limb: LimbSlot,
    source_skel: SkeletonMetrics,
    target_skel: SkeletonMetrics,
    target_bone: Option<&str>,
) -> Vec3 {
    let baseline = SkeletonMetrics::preset_average();
    let base_width = baseline.region_width_mm(target_bone) as f32;
    let target_width = target_skel.region_width_mm(target_bone) as f32;
    let base_depth = baseline.region_depth_mm(target_bone) as f32;
    let target_depth = target_skel.region_depth_mm(target_bone) as f32;

    let half_width_delta_m = ((target_width - base_width) * 0.5).max(0.0) / 1000.0;
    let half_depth_delta_m = ((target_depth - base_depth) * 0.5).max(0.0) / 1000.0;
    let (src_r, base_r) = match limb {
        LimbSlot::LeftHand | LimbSlot::RightHand => (
            source_skel.effective_arm_radius_mm() as f32,
            baseline.effective_arm_radius_mm() as f32,
        ),
        LimbSlot::LeftFoot | LimbSlot::RightFoot => (
            source_skel.effective_thigh_radius_mm() as f32,
            baseline.effective_thigh_radius_mm() as f32,
        ),
    };
    let src_limb_delta_m = (src_r - base_r).max(0.0) / 1000.0;

    let lateral_m =
        (half_width_delta_m + 0.5 * half_depth_delta_m + src_limb_delta_m).clamp(0.0, 0.28);
    let side = match limb {
        LimbSlot::LeftHand | LimbSlot::LeftFoot => 1.0,
        LimbSlot::RightHand | LimbSlot::RightFoot => -1.0,
    };
    Vec3::new(side * lateral_m, 0.0, 0.0)
}

/// Compute combined torso-depth separation delta (in meters) for two facing actors relative
/// to the average reference rig so chests/bellies meet cleanly without overlapping.
pub fn compute_pair_torso_separation_delta_m(
    actor_a: SkeletonMetrics,
    actor_b: SkeletonMetrics,
) -> f32 {
    let baseline = SkeletonMetrics::preset_average();
    let base_torso = baseline.chest_depth_mm.max(baseline.belly_depth_mm) as f32;
    let effective_depth = |s: SkeletonMetrics| -> f32 {
        let regional = s.chest_depth_mm.max(s.belly_depth_mm);
        if regional > 0 {
            regional as f32
        } else if s.torso_depth_mm > 0 {
            s.torso_depth_mm as f32
        } else {
            base_torso
        }
    };
    let delta_a = effective_depth(actor_a) - base_torso;
    let delta_b = effective_depth(actor_b) - base_torso;
    (((delta_a + delta_b) * 0.5) / 1000.0).clamp(-0.12, 0.30)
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
    #[serde(default)]
    pub torso_clearance_mm: f32,
    #[serde(default)]
    pub effective_separation_m: f32,
    pub hyperextension_clamped: bool,
    pub pole_flip_detected: bool,
    /// Simplified 2D (y_forward, z_up) joint coordinates in meters for SVG stick-figure export.
    pub actor_a_joints_2d: Vec<(String, [f32; 2])>,
    pub actor_b_joints_2d: Vec<(String, [f32; 2])>,
}

/// Runs the deterministic 6-step height-delta alignment pipeline for a pair of actors
/// standing `separation_m` apart on a ground plane at `ground_z` (e.g., 6'5" reaching 5'0" shoulder).
///
/// Sagittal 2D probe coordinate frame:
/// - `Actor A` stands at `y = 0` facing `+Y` toward Actor B (i.e. rotated 180 deg around Z relative
///   to canonical `-Y` forward, so Actor A's forward is `+Y`, back is `-Y`, right is `+X`, left is `-X`).
/// - `Actor B` stands at `y = effective_sep_m` facing `-Y` toward Actor A (canonical `-Y` forward).
/// - `cached_offset_m` is specified in Actor B's canonical local frame (`-Y` toward Actor A) and
///   adjusted for surface clearance using `compute_region_surface_clearance_with_context_m`.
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
    let torso_clearance_m = compute_pair_torso_separation_delta_m(actor_a, actor_b);
    let effective_sep_m = (separation_m + torso_clearance_m).max(0.18);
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

    // Standing pelvis height uses 0.975 * (upper_leg + lower_leg) so feet rest naturally at heel height
    // with slight anatomical knee compliance inside the C1 tanh soft-stretch envelope.
    let standing_pelvis_z = a_pelvis_z.min(ground_z + heel_m + (upper_leg + lower_leg) * 0.975);
    let standing_drop = (a_pelvis_z - standing_pelvis_z).max(0.0);

    let b_upper_leg = (actor_b.upper_leg_mm as f32 / 1000.0).max(0.05);
    let b_lower_leg = (actor_b.lower_leg_mm as f32 / 1000.0).max(0.05);
    let b_heel_m = actor_b.heel_offset_mm as f32 / 1000.0;
    let b_standing_pelvis_z =
        b_pelvis_z.min(ground_z + b_heel_m + (b_upper_leg + b_lower_leg) * 0.975);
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
    // `cached_offset_m` is in Actor B's canonical `-Y` forward frame; Actor A approaches from `-Y`.
    let arm_len = (actor_a.arm_span_mm as f32 / 1000.0) * 0.42;
    let upper_arm = arm_len * 0.52;
    let lower_arm = arm_len * 0.48;
    let shoulder_pos = Vec3::new(0.0, 0.0, adjusted_shoulder_z);
    let cleared_offset = compute_region_surface_clearance_with_context_m(
        actor_b,
        Some("SKEL_Spine3"),
        Vec3::from_array(cached_offset_m),
        Some(actor_a),
        Some(LimbSlot::RightHand),
        Some(Vec3::new(0.0, -1.0, 0.0)),
    );
    let partner_target = Vec3::new(
        cleared_offset.x,
        effective_sep_m + cleared_offset.y,
        b_adjusted_shoulder_z + cleared_offset.z,
    );
    // Actor A's local frame is rotated 180 deg around Z relative to canonical `-Y` forward,
    // so Actor A's canonical `pole_push_local` (negative X for RightHand) rotates to `+X`,
    // and canonical behind (`+Y`) rotates to `-Y`.
    let pole_push_local = compute_pole_pushout_offset_for_pair_m(
        LimbSlot::RightHand,
        actor_a,
        actor_b,
        Some("SKEL_Spine3"),
    );
    let elbow_pole = Vec3::new(-pole_push_local.x, -0.15, adjusted_shoulder_z - 0.35);
    let arm_ik = solve_two_bone_ik(shoulder_pos, partner_target, elbow_pole, upper_arm, lower_arm);

    // Solve Actor B's standing leg and relaxed arm facing Actor A (-Y) so both rigs have full 7-joint chains.
    let b_hip_pos = Vec3::new(0.0, effective_sep_m, b_standing_pelvis_z);
    let b_foot_target = Vec3::new(0.0, effective_sep_m, ground_z + b_heel_m);
    let b_knee_pole = Vec3::new(
        0.0,
        effective_sep_m - 0.4,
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
    let b_shoulder_pos = Vec3::new(0.0, effective_sep_m, b_adjusted_shoulder_z);
    let b_hand_target = Vec3::new(
        0.0,
        effective_sep_m - b_arm_len * 0.24,
        b_adjusted_shoulder_z - b_arm_len * 0.82,
    );
    let b_elbow_pole = Vec3::new(0.0, effective_sep_m + 0.15, b_adjusted_shoulder_z - 0.35);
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
        torso_clearance_mm: torso_clearance_m * 1000.0,
        effective_separation_m: effective_sep_m,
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
            ("pelvis".into(), [effective_sep_m, b_standing_pelvis_z]),
            ("shoulder".into(), [effective_sep_m, b_adjusted_shoulder_z]),
            ("head".into(), [effective_sep_m, b_adjusted_shoulder_z + 0.24]),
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
    solve_bone_space_ik_with_pole(input, None, actor_bones)
}

/// Solve Two-Bone IK in true 3D bone space with an optional explicit world-space pole hint
/// (`pole_world_override`), falling back to `pole_hint_bone` or canonical `SkeletonMetrics` poles.
pub fn solve_bone_space_ik_with_pole(
    input: &BoneSpaceIkInput,
    pole_world_override: Option<Vec3>,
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
        let pole_world = pole_world_override
            .filter(|p| p.is_finite())
            .unwrap_or_else(|| {
                input
                    .pole_hint_bone
                    .and_then(find_bone)
                    .map_or(mid_pos, |tf| tf.position_vec3())
            });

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
                // Canonical `-Y` forward: behind is `+Y`.
                Vec3::new(0.0, 0.15, sh_z - 0.35),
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
                // Canonical `-Y` forward: knee bends forward along `-Y`.
                Vec3::new(0.0, -0.40, pel_z * 0.5),
                (input.skeleton.upper_leg_mm as f32 / 1000.0).max(0.10),
                (input.skeleton.lower_leg_mm as f32 / 1000.0).max(0.10),
            )
        }
    };

    let root_world = root_pos + root_rot * root_local;
    let pole_world = pole_world_override
        .filter(|p| p.is_finite())
        .unwrap_or(root_pos + root_rot * pole_local);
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

// ============================================================================
// Phase 2, Wave 2A: Anatomical Swing-Twist Joint Limits & Multi-Chain IK
// ============================================================================

/// Anatomical swing-twist cone and axial twist limits for a skeletal joint in local space.
///
/// Supports asymmetric pitch (`[min_pitch_deg, max_pitch_deg]`) and yaw
/// (`[min_yaw_deg, max_yaw_deg]`) bounds so anatomical hinge joints (knees, elbows, hips)
/// prevent hyperextension while preserving full flexion range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointSwingTwistLimit {
    pub twist_axis: Vec3,
    pub min_pitch_deg: f32,
    pub max_pitch_deg: f32,
    pub min_yaw_deg: f32,
    pub max_yaw_deg: f32,
    pub min_twist_deg: f32,
    pub max_twist_deg: f32,
}

impl JointSwingTwistLimit {
    /// Construct a symmetric swing cone `[-max_pitch_deg, +max_pitch_deg]` ×
    /// `[-max_yaw_deg, +max_yaw_deg]` with signed axial twist limits.
    pub const fn symmetric(
        twist_axis: Vec3,
        max_pitch_deg: f32,
        max_yaw_deg: f32,
        min_twist_deg: f32,
        max_twist_deg: f32,
    ) -> Self {
        Self {
            twist_axis,
            min_pitch_deg: -max_pitch_deg,
            max_pitch_deg,
            min_yaw_deg: -max_yaw_deg,
            max_yaw_deg,
            min_twist_deg,
            max_twist_deg,
        }
    }

    /// Construct an asymmetric swing cone `[min_pitch_deg, max_pitch_deg]` ×
    /// `[min_yaw_deg, max_yaw_deg]` with signed axial twist limits.
    pub const fn asymmetric(
        twist_axis: Vec3,
        min_pitch_deg: f32,
        max_pitch_deg: f32,
        min_yaw_deg: f32,
        max_yaw_deg: f32,
        min_twist_deg: f32,
        max_twist_deg: f32,
    ) -> Self {
        Self {
            twist_axis,
            min_pitch_deg,
            max_pitch_deg,
            min_yaw_deg,
            max_yaw_deg,
            min_twist_deg,
            max_twist_deg,
        }
    }
}

/// Decompose a local quaternion `q` into `(swing, twist)` around `twist_axis` such that
/// `q ≈ swing * twist`.
///
/// Handles zero-norm, non-finite, or degenerate `twist_axis` inputs cleanly by returning
/// `(q_safe, Quat::IDENTITY)`.
pub fn decompose_swing_twist(q: Quat, twist_axis: Vec3) -> (Quat, Quat) {
    if !q.is_finite() || q.length_squared() <= 1e-8 {
        return (Quat::IDENTITY, Quat::IDENTITY);
    }
    let mut qn = q.normalize();
    if qn.w < 0.0 {
        qn = -qn;
    }
    if !twist_axis.is_finite() || twist_axis.length_squared() <= 1e-8 {
        return (qn, Quat::IDENTITY);
    }

    let axis = twist_axis.normalize();
    let v = Vec3::new(qn.x, qn.y, qn.z);
    let proj = axis * v.dot(axis);
    let twist_raw = Quat::from_xyzw(proj.x, proj.y, proj.z, qn.w);
    if !twist_raw.is_finite() || twist_raw.length_squared() <= 1e-8 {
        return (qn, Quat::IDENTITY);
    }

    let twist = twist_raw.normalize();
    let swing_raw = qn * twist.conjugate();
    let swing = if swing_raw.is_finite() && swing_raw.length_squared() > 1e-8 {
        swing_raw.normalize()
    } else {
        Quat::IDENTITY
    };
    (swing, twist)
}

/// Clamp a local joint rotation `q` to an elliptical swing cone `(max_pitch_deg, max_yaw_deg)`
/// and signed axial twist range `[min_twist_deg, max_twist_deg]`.
pub fn clamp_local_rotation_swing_twist(q: Quat, limit: &JointSwingTwistLimit) -> Quat {
    if !q.is_finite() || q.length_squared() <= 1e-8 {
        return Quat::IDENTITY;
    }
    if !limit.twist_axis.is_finite() || limit.twist_axis.length_squared() <= 1e-8 {
        return q.normalize();
    }

    let axis = limit.twist_axis.normalize();
    let (swing, twist) = decompose_swing_twist(q, axis);

    // 1. Clamp signed twist angle around `axis`.
    let t = if twist.w < 0.0 { -twist } else { twist };
    let sin_half = Vec3::new(t.x, t.y, t.z).dot(axis);
    let twist_rad = 2.0 * sin_half.atan2(t.w);
    let min_rad = if limit.min_twist_deg.is_finite() {
        limit.min_twist_deg.to_radians()
    } else {
        -std::f32::consts::PI
    };
    let max_rad = if limit.max_twist_deg.is_finite() {
        limit.max_twist_deg.to_radians()
    } else {
        std::f32::consts::PI
    };
    let (lo, hi) = if min_rad <= max_rad {
        (min_rad, max_rad)
    } else {
        (max_rad, min_rad)
    };
    let clamped_twist = Quat::from_axis_angle(axis, twist_rad.clamp(lo, hi));

    // 2. Clamp swing onto asymmetric elliptical cone
    //    `[min_pitch_deg, max_pitch_deg]` × `[min_yaw_deg, max_yaw_deg]` perpendicular to `axis`.
    let s = if swing.w < 0.0 { -swing } else { swing };
    let s_vec = Vec3::new(s.x, s.y, s.z);
    let s_perp = s_vec - axis * s_vec.dot(axis);
    let s_len = s_perp.length();

    let raw_min_p = if limit.min_pitch_deg.is_finite() {
        limit.min_pitch_deg.to_radians()
    } else {
        -std::f32::consts::PI
    };
    let raw_max_p = if limit.max_pitch_deg.is_finite() {
        limit.max_pitch_deg.to_radians()
    } else {
        std::f32::consts::PI
    };
    let (min_p, max_p) = if raw_min_p <= raw_max_p {
        (raw_min_p, raw_max_p)
    } else {
        (raw_max_p, raw_min_p)
    };

    let raw_min_y = if limit.min_yaw_deg.is_finite() {
        limit.min_yaw_deg.to_radians()
    } else {
        -std::f32::consts::PI
    };
    let raw_max_y = if limit.max_yaw_deg.is_finite() {
        limit.max_yaw_deg.to_radians()
    } else {
        std::f32::consts::PI
    };
    let (min_y, max_y) = if raw_min_y <= raw_max_y {
        (raw_min_y, raw_max_y)
    } else {
        (raw_max_y, raw_min_y)
    };

    let ref_vec = if axis.x.abs() < 0.9 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let pitch_axis = (ref_vec - axis * ref_vec.dot(axis)).normalize();
    let yaw_axis = axis.cross(pitch_axis).normalize();

    let (theta_pitch, theta_yaw) = if s_len <= 1e-7 {
        (0.0_f32, 0.0_f32)
    } else {
        let theta = 2.0 * s_len.atan2(s.w);
        let u = s_perp / s_len;
        (theta * u.dot(pitch_axis), theta * u.dot(yaw_axis))
    };

    let origin_inside = min_p <= 0.0 && max_p >= 0.0 && min_y <= 0.0 && max_y >= 0.0;
    let (cp, cy, was_clamped) = if origin_inside {
        let lim_p = if theta_pitch >= 0.0 { max_p } else { -min_p };
        let lim_y = if theta_yaw >= 0.0 { max_y } else { -min_y };
        if lim_p <= 1e-6 && lim_y <= 1e-6 {
            (0.0, 0.0, s_len > 1e-7)
        } else if lim_p <= 1e-6 {
            let cy = theta_yaw.clamp(min_y, max_y);
            (0.0, cy, theta_pitch.abs() > 1e-7 || (cy - theta_yaw).abs() > 1e-7)
        } else if lim_y <= 1e-6 {
            let cp = theta_pitch.clamp(min_p, max_p);
            (cp, 0.0, theta_yaw.abs() > 1e-7 || (cp - theta_pitch).abs() > 1e-7)
        } else {
            let norm_sq = (theta_pitch / lim_p).powi(2) + (theta_yaw / lim_y).powi(2);
            if norm_sq > 1.0 {
                let scale = 1.0 / norm_sq.sqrt();
                (theta_pitch * scale, theta_yaw * scale, true)
            } else {
                (theta_pitch, theta_yaw, false)
            }
        }
    } else {
        // Shifted elliptical cone where origin lies outside `[min_p, max_p] × [min_y, max_y]`.
        let center_p = 0.5 * (min_p + max_p);
        let center_y = 0.5 * (min_y + max_y);
        let rx = 0.5 * (max_p - min_p);
        let ry = 0.5 * (max_y - min_y);
        let dp = theta_pitch - center_p;
        let dy = theta_yaw - center_y;
        if rx <= 1e-6 && ry <= 1e-6 {
            (center_p, center_y, true)
        } else if rx <= 1e-6 {
            (center_p, theta_yaw.clamp(min_y, max_y), true)
        } else if ry <= 1e-6 {
            (theta_pitch.clamp(min_p, max_p), center_y, true)
        } else {
            let norm_sq = (dp / rx).powi(2) + (dy / ry).powi(2);
            if norm_sq > 1.0 {
                let scale = 1.0 / norm_sq.sqrt();
                (center_p + dp * scale, center_y + dy * scale, true)
            } else {
                (theta_pitch, theta_yaw, false)
            }
        }
    };

    let clamped_swing = if !was_clamped {
        if s_len <= 1e-7 { Quat::IDENTITY } else { s }
    } else {
        let new_theta = (cp * cp + cy * cy).sqrt();
        if new_theta <= 1e-7 {
            Quat::IDENTITY
        } else {
            let new_axis = (pitch_axis * cp + yaw_axis * cy).normalize();
            Quat::from_axis_angle(new_axis, new_theta)
        }
    };

    let out = clamped_swing * clamped_twist;
    if out.is_finite() && out.length_squared() > 1e-8 {
        out.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Anatomically calibrated default swing-twist limits for canonical `rage9_biped_v1` joints.
///
/// Sign convention in `z_up_rh` (`-Y` forward, `+X` left, `+Z` up) for limbs with
/// `twist_axis = Vec3::NEG_Z` (`pitch_axis = Vec3::X`):
/// - Positive pitch (`+theta`) rotates downward `-Z` toward backward `+Y` (knee flexion,
///   hip extension, elbow hyperextension).
/// - Negative pitch (`-theta`) rotates downward `-Z` toward forward `-Y` (elbow flexion,
///   hip flexion, knee hyperextension).
pub fn default_joint_limit_for_bone(bone_id: u16) -> Option<JointSwingTwistLimit> {
    match bone_id {
        SKEL_SPINE0 => Some(JointSwingTwistLimit::symmetric(Vec3::Z, 20.0, 15.0, -18.0, 18.0)),
        SKEL_SPINE1 => Some(JointSwingTwistLimit::symmetric(Vec3::Z, 22.0, 15.0, -20.0, 20.0)),
        SKEL_SPINE2 => Some(JointSwingTwistLimit::symmetric(Vec3::Z, 22.0, 15.0, -22.0, 22.0)),
        SKEL_SPINE3 => Some(JointSwingTwistLimit::symmetric(Vec3::Z, 20.0, 15.0, -20.0, 20.0)),
        SKEL_NECK_1 => Some(JointSwingTwistLimit::symmetric(Vec3::Z, 35.0, 30.0, -45.0, 45.0)),
        SKEL_HEAD => Some(JointSwingTwistLimit::symmetric(Vec3::Z, 40.0, 30.0, -55.0, 55.0)),
        SKEL_L_CLAVICLE => {
            Some(JointSwingTwistLimit::symmetric(Vec3::X, 25.0, 25.0, -15.0, 15.0))
        }
        SKEL_R_CLAVICLE => {
            Some(JointSwingTwistLimit::symmetric(Vec3::NEG_X, 25.0, 25.0, -15.0, 15.0))
        }
        SKEL_L_UPPER_ARM | SKEL_R_UPPER_ARM => Some(JointSwingTwistLimit::symmetric(
            Vec3::NEG_Z,
            110.0,
            95.0,
            -75.0,
            85.0,
        )),
        // Elbow: bends forward (-145 deg flexion), max +5 deg backward hyperextension.
        SKEL_L_FOREARM | SKEL_R_FOREARM => Some(JointSwingTwistLimit::asymmetric(
            Vec3::NEG_Z,
            -145.0,
            5.0,
            -10.0,
            10.0,
            -15.0,
            80.0,
        )),
        // Hip: flexes forward up to -115 deg, extends backward up to +30 deg.
        SKEL_L_THIGH | SKEL_R_THIGH => Some(JointSwingTwistLimit::asymmetric(
            Vec3::NEG_Z,
            -115.0,
            30.0,
            -55.0,
            55.0,
            -40.0,
            45.0,
        )),
        // Knee: flexes backward up to +140 deg, max -5 deg forward hyperextension.
        SKEL_L_CALF | SKEL_R_CALF => Some(JointSwingTwistLimit::asymmetric(
            Vec3::NEG_Z,
            -5.0,
            140.0,
            -8.0,
            8.0,
            -10.0,
            10.0,
        )),
        _ => None,
    }
}

/// Orientation alignment mode for a 6-DoF socket or bone effector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectorAlignMode {
    #[default]
    PositionOnly,
    AlignNormal,
    Full6DoF,
}

impl EffectorAlignMode {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "position_only" | "positiononly" | "pos" | "position" => Some(Self::PositionOnly),
            "align_normal" | "alignnormal" | "normal" => Some(Self::AlignNormal),
            "full_6_dof" | "full_6dof" | "full6dof" | "6dof" => Some(Self::Full6DoF),
            _ => None,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::PositionOnly),
            1 => Some(Self::AlignNormal),
            2 => Some(Self::Full6DoF),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        match self {
            Self::PositionOnly => 0,
            Self::AlignNormal => 1,
            Self::Full6DoF => 2,
        }
    }
}

/// 6-DoF effector target attached to a source bone (with optional local socket offset & rotation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectorTarget {
    pub source_bone_id: u16,
    pub source_offset_local: Vec3,
    pub source_rot_local: Quat,
    pub target_world: Vec3,
    pub target_rot: Option<Quat>,
    pub position_weight: f32,
    pub orientation_weight: f32,
    pub align_mode: EffectorAlignMode,
}

/// Configuration for `solve_multi_chain_ik`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MultiChainIkConfig {
    pub iterations: u32,
    pub spine_reach_share: f32,
    pub damping_rad: f32,
    pub enforce_joint_limits: bool,
}

impl Default for MultiChainIkConfig {
    fn default() -> Self {
        Self {
            iterations: 4,
            spine_reach_share: 0.28,
            damping_rad: 0.35,
            enforce_joint_limits: true,
        }
    }
}

/// Result of `solve_multi_chain_ik`, including solved 22-bone world transforms and diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiChainIkResult {
    pub bones: Vec<(u16, TransformPod)>,
    pub max_effector_error_mm: f32,
    pub effector_errors_mm: Vec<(u16, f32)>,
    pub joint_limit_clamps: u32,
}

/// Split a spatial correction `delta` proportionally to `(yield_a, yield_b)`.
///
/// Negative or non-finite yields are clamped to `0.0`; if both are `0.0`, splits equally.
pub fn split_delta_by_yield(delta: Vec3, yield_a: f32, yield_b: f32) -> (Vec3, Vec3) {
    if !delta.is_finite() {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    let ya = if yield_a.is_finite() {
        yield_a.max(0.0)
    } else {
        0.0
    };
    let yb = if yield_b.is_finite() {
        yield_b.max(0.0)
    } else {
        0.0
    };
    let sum = ya + yb;
    if !sum.is_finite() || sum <= 1e-8 {
        let half = delta * 0.5;
        return (half, half);
    }
    let wa = ya / sum;
    let wb = yb / sum;
    (delta * wa, delta * wb)
}

fn biped_index(bone_id: u16) -> Option<usize> {
    BIPED_V1_PARENTS.iter().position(|&(id, _)| id == bone_id)
}

struct ExtraBoneAttachment {
    bone_id: u16,
    parent_idx: usize,
    rel_pos: Vec3,
    rel_rot: Quat,
}

struct BipedFkState {
    root_pos: Vec3,
    root_rot: Quat,
    local_pos: [Vec3; 22],
    local_rot: [Quat; 22],
    world_pos: [Vec3; 22],
    world_rot: [Quat; 22],
    extra_bones: Vec<ExtraBoneAttachment>,
    enforce_limits: bool,
    limit_clamps: u32,
}

impl BipedFkState {
    fn from_initial(
        root: TransformPod,
        skel: SkeletonMetrics,
        initial_bones: &[(u16, TransformPod)],
        enforce_limits: bool,
    ) -> Self {
        let rp = root.position_vec3();
        let root_pos = if rp.is_finite() { rp } else { Vec3::ZERO };
        let root_rot = root.rotation_quat();

        let defaults = default_biped_bones(root, skel);
        let mut world_pos = [Vec3::ZERO; 22];
        let mut world_rot = [Quat::IDENTITY; 22];
        for (i, &(_, tf)) in defaults.iter().enumerate() {
            world_pos[i] = tf.position_vec3();
            world_rot[i] = tf.rotation_quat();
        }
        for &(bone_id, tf) in initial_bones {
            if let Some(idx) = biped_index(bone_id) {
                let p = tf.position_vec3();
                if p.is_finite() {
                    world_pos[idx] = p;
                }
                world_rot[idx] = tf.rotation_quat();
            }
        }

        let mut local_pos = [Vec3::ZERO; 22];
        let mut local_rot = [Quat::IDENTITY; 22];
        for i in 0..22 {
            let (p_pos, p_rot) = match BIPED_V1_PARENTS[i].1.and_then(biped_index) {
                Some(pi) => (world_pos[pi], world_rot[pi]),
                None => (root_pos, root_rot),
            };
            let inv_p = p_rot.conjugate();
            local_pos[i] = inv_p * (world_pos[i] - p_pos);
            local_rot[i] = (inv_p * world_rot[i]).normalize();
        }

        // Preserve all non-22 bones (`FACIAL_*`, fingers, aux bones) by anchoring each to its
        // nearest canonical biped bone in the initial pose so they propagate rigidly with IK.
        let mut extra_bones = Vec::new();
        for &(bone_id, tf) in initial_bones {
            if biped_index(bone_id).is_some()
                || extra_bones
                    .iter()
                    .any(|e: &ExtraBoneAttachment| e.bone_id == bone_id)
            {
                continue;
            }
            let raw_p = tf.position_vec3();
            let bone_rot = tf.rotation_quat();
            let parent_idx = if raw_p.is_finite() {
                let mut best_idx = 0usize;
                let mut best_d2 = f32::INFINITY;
                for (i, &wp) in world_pos.iter().enumerate() {
                    let d2 = (raw_p - wp).length_squared();
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_idx = i;
                    }
                }
                best_idx
            } else {
                0
            };
            let inv_p = world_rot[parent_idx].conjugate();
            let rel_pos = if raw_p.is_finite() {
                inv_p * (raw_p - world_pos[parent_idx])
            } else {
                Vec3::ZERO
            };
            let rel_rot = (inv_p * bone_rot).normalize();
            extra_bones.push(ExtraBoneAttachment {
                bone_id,
                parent_idx,
                rel_pos,
                rel_rot,
            });
        }

        let mut state = Self {
            root_pos,
            root_rot,
            local_pos,
            local_rot,
            world_pos,
            world_rot,
            extra_bones,
            enforce_limits,
            limit_clamps: 0,
        };
        state.propagate();
        state
    }

    fn propagate(&mut self) {
        for i in 0..22 {
            let (p_pos, p_rot) = match BIPED_V1_PARENTS[i].1.and_then(biped_index) {
                Some(pi) => (self.world_pos[pi], self.world_rot[pi]),
                None => (self.root_pos, self.root_rot),
            };
            self.world_pos[i] = p_pos + p_rot * self.local_pos[i];
            self.world_rot[i] = (p_rot * self.local_rot[i]).normalize();
        }
    }

    fn parent_world_rot(&self, idx: usize) -> Quat {
        match BIPED_V1_PARENTS[idx].1.and_then(biped_index) {
            Some(pi) => self.world_rot[pi],
            None => self.root_rot,
        }
    }

    fn set_joint_world_rot(&mut self, idx: usize, new_world_rot: Quat) {
        self.set_joint_world_rot_weighted(idx, new_world_rot, 1.0);
    }

    fn set_joint_world_rot_weighted(&mut self, idx: usize, new_world_rot: Quat, limit_weight: f32) {
        if !new_world_rot.is_finite() || new_world_rot.length_squared() <= 1e-8 {
            return;
        }
        let lw = if limit_weight.is_finite() {
            limit_weight.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let p_rot = self.parent_world_rot(idx);
        let mut local_q = (p_rot.conjugate() * new_world_rot.normalize()).normalize();
        if self.enforce_limits && lw > 1e-4 {
            if let Some(limit) = default_joint_limit_for_bone(BIPED_V1_PARENTS[idx].0) {
                let mut clamped = clamp_local_rotation_swing_twist(local_q, &limit);
                if clamped.dot(local_q) < 0.0 {
                    clamped = -clamped;
                }
                if clamped.dot(local_q).abs() < 0.99999 {
                    self.limit_clamps = self.limit_clamps.saturating_add(1);
                }
                local_q = if lw < 0.999 {
                    local_q.slerp(clamped, lw).normalize()
                } else {
                    clamped
                };
            }
        }
        self.local_rot[idx] = local_q;
        self.propagate();
    }

    fn apply_damped_world_delta(
        &mut self,
        idx: usize,
        delta_world: Quat,
        weight: f32,
        damping_rad: f32,
    ) {
        if !delta_world.is_finite() || delta_world.length_squared() <= 1e-8 {
            return;
        }
        let mut q = delta_world.normalize();
        if q.w < 0.0 {
            q = -q;
        }
        let (axis, angle) = q.to_axis_angle();
        if !axis.is_finite() || !angle.is_finite() || angle.abs() <= 1e-6 {
            return;
        }
        let step = (angle * weight.clamp(0.0, 1.0)).clamp(-damping_rad, damping_rad);
        if step.abs() <= 1e-6 {
            return;
        }
        let damped = Quat::from_axis_angle(axis, step);
        self.set_joint_world_rot(idx, (damped * self.world_rot[idx]).normalize());
    }

    /// Resolve an effector onto a canonical biped bone or onto the real nearest canonical parent
    /// of a non-22 bone present in `initial_bones`. Returns `None` for unknown `source_bone_id`
    /// so unrecognized effectors are skipped rather than dragging `SKEL_HEAD`.
    fn resolve_effector_anchor(&self, eff: &EffectorTarget) -> Option<EffectorAnchor> {
        let off = if eff.source_offset_local.is_finite() {
            eff.source_offset_local
        } else {
            Vec3::ZERO
        };
        let rot = if eff.source_rot_local.is_finite() && eff.source_rot_local.length_squared() > 1e-8
        {
            eff.source_rot_local.normalize()
        } else {
            Quat::IDENTITY
        };
        if let Some(idx) = biped_index(eff.source_bone_id) {
            return Some(EffectorAnchor {
                bone_idx: idx,
                offset_local: off,
                rot_local: rot,
            });
        }
        if let Some(extra) = self
            .extra_bones
            .iter()
            .find(|e| e.bone_id == eff.source_bone_id)
        {
            return Some(EffectorAnchor {
                bone_idx: extra.parent_idx,
                offset_local: extra.rel_pos + extra.rel_rot * off,
                rot_local: (extra.rel_rot * rot).normalize(),
            });
        }
        None
    }

    fn effector_world_pose(&self, anchor: EffectorAnchor) -> (Vec3, Quat) {
        let pos = self.world_pos[anchor.bone_idx] + self.world_rot[anchor.bone_idx] * anchor.offset_local;
        let rot = (self.world_rot[anchor.bone_idx] * anchor.rot_local).normalize();
        (pos, rot)
    }

    fn to_canonical_world_vec(&self) -> Vec<(u16, TransformPod)> {
        (0..22)
            .map(|i| {
                (
                    BIPED_V1_PARENTS[i].0,
                    TransformPod::from_glam(self.world_pos[i], self.world_rot[i]),
                )
            })
            .collect()
    }

    fn to_world_vec(&self) -> Vec<(u16, TransformPod)> {
        let mut out = Vec::with_capacity(22 + self.extra_bones.len());
        for i in 0..22 {
            out.push((
                BIPED_V1_PARENTS[i].0,
                TransformPod::from_glam(self.world_pos[i], self.world_rot[i]),
            ));
        }
        for extra in &self.extra_bones {
            let p_pos = self.world_pos[extra.parent_idx];
            let p_rot = self.world_rot[extra.parent_idx];
            let w_pos = p_pos + p_rot * extra.rel_pos;
            let w_rot = (p_rot * extra.rel_rot).normalize();
            out.push((extra.bone_id, TransformPod::from_glam(w_pos, w_rot)));
        }
        out
    }
}

#[derive(Debug, Clone, Copy)]
struct EffectorAnchor {
    bone_idx: usize,
    offset_local: Vec3,
    rot_local: Quat,
}

fn safe_rotation_arc(from: Vec3, to: Vec3, fallback_axis: Vec3) -> Quat {
    if !from.is_finite()
        || !to.is_finite()
        || from.length_squared() <= 1e-10
        || to.length_squared() <= 1e-10
    {
        return Quat::IDENTITY;
    }
    let a = from.normalize();
    let b = to.normalize();
    let dot = a.dot(b).clamp(-1.0, 1.0);
    if dot > 0.999999 {
        return Quat::IDENTITY;
    }
    if dot < -0.9999 {
        let mut axis = fallback_axis - a * fallback_axis.dot(a);
        if !axis.is_finite() || axis.length_squared() <= 1e-8 {
            let ortho = if a.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
            axis = a.cross(ortho);
        }
        return Quat::from_axis_angle(axis.normalize_or(Vec3::X), std::f32::consts::PI);
    }
    let q = Quat::from_rotation_arc(a, b);
    if q.is_finite() && q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn ccd_position_step(
    state: &mut BipedFkState,
    joint_idx: usize,
    anchor: EffectorAnchor,
    target_world: Vec3,
    weight: f32,
    damping_rad: f32,
) {
    let (eff_pos, _) = state.effector_world_pose(anchor);
    let joint_pos = state.world_pos[joint_idx];
    let to_eff = eff_pos - joint_pos;
    let to_tgt = target_world - joint_pos;
    if to_eff.length_squared() <= 1e-8 || to_tgt.length_squared() <= 1e-8 {
        return;
    }
    let delta = safe_rotation_arc(to_eff, to_tgt, state.world_rot[joint_idx] * Vec3::X);
    state.apply_damped_world_delta(joint_idx, delta, weight, damping_rad);
}

fn ccd_orientation_step(
    state: &mut BipedFkState,
    joint_idx: usize,
    anchor: EffectorAnchor,
    target_rot: Quat,
    align_mode: EffectorAlignMode,
    weight: f32,
    damping_rad: f32,
) {
    if align_mode == EffectorAlignMode::PositionOnly
        || !target_rot.is_finite()
        || target_rot.length_squared() <= 1e-8
    {
        return;
    }
    let t_rot = target_rot.normalize();
    let (_, eff_rot) = state.effector_world_pose(anchor);
    let delta = match align_mode {
        EffectorAlignMode::PositionOnly => return,
        EffectorAlignMode::AlignNormal => {
            let cur_fwd = eff_rot * Vec3::NEG_Y;
            let tgt_fwd = t_rot * Vec3::NEG_Y;
            safe_rotation_arc(cur_fwd, tgt_fwd, eff_rot * Vec3::X)
        }
        EffectorAlignMode::Full6DoF => (t_rot * eff_rot.conjugate()).normalize(),
    };
    state.apply_damped_world_delta(joint_idx, delta, weight, damping_rad);
}

struct ResolvedEffector {
    anchor: EffectorAnchor,
    anchor_bone_id: u16,
    align_mode: EffectorAlignMode,
    pos_weight: f32,
    weighted_target_pos: Option<Vec3>,
    weighted_target_rot: Option<Quat>,
}

/// Multi-chain full-body IK solver supporting 6-DoF socket effectors and anatomical swing-twist
/// joint limits in `BIPED_V1_PARENTS` topological order.
///
/// Executes 4 coordinated passes per iteration:
/// 1. Upper Reach Spine + Clavicle CCD Pass (for hand/arm targets beyond `0.90 * arm_reach`).
/// 2. Head / Oral / Gaze Chain CCD Pass (`Spine1..Head` position + `AlignNormal`/`Full6DoF`).
/// 3. Pelvis / Arbitrary Bone Chain Pass (bounded pelvis/spine translation & orientation).
/// 4. Limb Two-Bone IK Refinement (`solve_bone_space_ik_with_pole` for hands and feet).
pub fn solve_multi_chain_ik(
    root: TransformPod,
    skel: SkeletonMetrics,
    initial_bones: &[(u16, TransformPod)],
    effectors: &[EffectorTarget],
    config: &MultiChainIkConfig,
) -> MultiChainIkResult {
    let mut state = BipedFkState::from_initial(
        root,
        skel,
        initial_bones,
        config.enforce_joint_limits,
    );

    if effectors.is_empty() {
        return MultiChainIkResult {
            bones: state.to_world_vec(),
            max_effector_error_mm: 0.0,
            effector_errors_mm: Vec::new(),
            joint_limit_clamps: 0,
        };
    }

    let iterations = config.iterations.clamp(1, 32);
    let spine_share = if config.spine_reach_share.is_finite() {
        config.spine_reach_share.clamp(0.0, 0.50)
    } else {
        0.28
    };
    let damping_rad = if config.damping_rad.is_finite() {
        config.damping_rad.clamp(0.02, std::f32::consts::PI)
    } else {
        0.35
    };

    // Precompute initial-pose weighted targets ONCE before iterating so partial weights
    // (`0 < w < 1`) converge to the exact weighted target instead of compounding as `1-(1-w)^N`.
    let mut resolved_effectors: Vec<Option<ResolvedEffector>> = Vec::with_capacity(effectors.len());
    for eff in effectors {
        let Some(anchor) = state.resolve_effector_anchor(eff) else {
            resolved_effectors.push(None);
            continue;
        };
        let anchor_bone_id = BIPED_V1_PARENTS[anchor.bone_idx].0;
        let (init_pos, init_rot) = state.effector_world_pose(anchor);
        let pos_w = if eff.position_weight.is_finite() {
            eff.position_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ori_w = if eff.orientation_weight.is_finite() {
            eff.orientation_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let weighted_target_pos = if eff.target_world.is_finite() && pos_w > 0.0 {
            Some(init_pos.lerp(eff.target_world, pos_w))
        } else {
            None
        };
        let weighted_target_rot = if eff.align_mode != EffectorAlignMode::PositionOnly
            && ori_w > 0.0
        {
            eff.target_rot
                .filter(|q| q.is_finite() && q.length_squared() > 1e-8)
                .map(|q| {
                    let t_rot = q.normalize();
                    match eff.align_mode {
                        EffectorAlignMode::PositionOnly => init_rot,
                        EffectorAlignMode::AlignNormal => {
                            let arc = safe_rotation_arc(
                                init_rot * Vec3::NEG_Y,
                                t_rot * Vec3::NEG_Y,
                                init_rot * Vec3::X,
                            );
                            let arc_pos = if arc.w < 0.0 { -arc } else { arc };
                            (Quat::IDENTITY.slerp(arc_pos, ori_w) * init_rot).normalize()
                        }
                        EffectorAlignMode::Full6DoF => {
                            let mut aligned = t_rot;
                            if init_rot.dot(aligned) < 0.0 {
                                aligned = -aligned;
                            }
                            init_rot.slerp(aligned, ori_w).normalize()
                        }
                    }
                })
        } else {
            None
        };
        resolved_effectors.push(Some(ResolvedEffector {
            anchor,
            anchor_bone_id,
            align_mode: eff.align_mode,
            pos_weight: pos_w,
            weighted_target_pos,
            weighted_target_rot,
        }));
    }

    let pelvis_idx = biped_index(SKEL_PELVIS).unwrap_or(1);
    let initial_pelvis_local_pos = state.local_pos[pelvis_idx];
    let has_pelvis_pin = resolved_effectors.iter().flatten().any(|re| {
        re.anchor_bone_id == SKEL_PELVIS && re.weighted_target_pos.is_some()
    });
    let has_foot_pin = resolved_effectors.iter().flatten().any(|re| {
        matches!(re.anchor_bone_id, SKEL_L_FOOT | SKEL_R_FOOT) && re.weighted_target_pos.is_some()
    });
    const MAX_EXPLICIT_PELVIS_SHIFT_M: f32 = 0.85;

    for _iter in 0..iterations {
        // ----------------------------------------------------------------
        // Pass 1: Upper Reach Spine + Clavicle CCD Pass
        // ----------------------------------------------------------------
        for re in resolved_effectors.iter().flatten() {
            let Some(target_pos) = re.weighted_target_pos else {
                continue;
            };
            let (is_left, is_arm) = match re.anchor_bone_id {
                SKEL_L_HAND | SKEL_L_FOREARM | SKEL_L_UPPER_ARM => (true, true),
                SKEL_R_HAND | SKEL_R_FOREARM | SKEL_R_UPPER_ARM => (false, true),
                _ => (false, false),
            };
            if !is_arm {
                continue;
            }

            let (upper_id, mid_id, end_id, clav_id) = if is_left {
                (SKEL_L_UPPER_ARM, SKEL_L_FOREARM, SKEL_L_HAND, SKEL_L_CLAVICLE)
            } else {
                (SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_CLAVICLE)
            };
            let upper_idx = biped_index(upper_id).unwrap_or(9);
            let mid_idx = biped_index(mid_id).unwrap_or(10);
            let end_idx = biped_index(end_id).unwrap_or(11);
            let arm_reach = ((state.world_pos[mid_idx] - state.world_pos[upper_idx]).length()
                + (state.world_pos[end_idx] - state.world_pos[mid_idx]).length())
            .max(0.10);
            let dist = (target_pos - state.world_pos[upper_idx]).length();

            let reach_ratio = dist / arm_reach;
            if reach_ratio > 0.82 && spine_share > 0.0 {
                // Smooth C1 ramp over [0.82, 0.98] of arm reach so clavicle/spine follow-through
                // engages organically without a single-frame step discontinuity at 90% extension.
                let t = ((reach_ratio - 0.82) / 0.16).clamp(0.0, 1.0);
                let reach_blend = t * t * (3.0 - 2.0 * t);
                let (cur_pos, _) = state.effector_world_pose(re.anchor);
                let blend_target = cur_pos.lerp(target_pos, spine_share * reach_blend);
                let chain = [clav_id, SKEL_SPINE3, SKEL_SPINE2, SKEL_SPINE1, SKEL_SPINE0];
                for &bone_id in &chain {
                    if let Some(j_idx) = biped_index(bone_id) {
                        ccd_position_step(
                            &mut state,
                            j_idx,
                            re.anchor,
                            blend_target,
                            0.55 * reach_blend,
                            damping_rad,
                        );
                    }
                }
            }
        }

        // ----------------------------------------------------------------
        // Pass 2: Head / Oral / Gaze Chain CCD Pass
        // ----------------------------------------------------------------
        for re in resolved_effectors.iter().flatten() {
            if !matches!(re.anchor_bone_id, SKEL_HEAD | SKEL_NECK_1) {
                continue;
            }

            if let Some(target_pos) = re.weighted_target_pos {
                let pos_chain = [SKEL_HEAD, SKEL_NECK_1, SKEL_SPINE3, SKEL_SPINE2, SKEL_SPINE1];
                for &bone_id in &pos_chain {
                    if bone_id == SKEL_HEAD && re.anchor.offset_local.length_squared() <= 1e-6 {
                        continue;
                    }
                    if let Some(j_idx) = biped_index(bone_id) {
                        ccd_position_step(
                            &mut state,
                            j_idx,
                            re.anchor,
                            target_pos,
                            0.75,
                            damping_rad,
                        );
                    }
                }
            }

            if let Some(t_rot) = re.weighted_target_rot {
                let ori_chain = [SKEL_HEAD, SKEL_NECK_1, SKEL_SPINE3];
                for &bone_id in &ori_chain {
                    if let Some(j_idx) = biped_index(bone_id) {
                        ccd_orientation_step(
                            &mut state,
                            j_idx,
                            re.anchor,
                            t_rot,
                            re.align_mode,
                            0.75,
                            damping_rad,
                        );
                    }
                }
            }
        }

        // ----------------------------------------------------------------
        // Pass 3: Pelvis / Arbitrary Bone Chain Pass
        // ----------------------------------------------------------------
        for re in resolved_effectors.iter().flatten() {
            if !matches!(
                re.anchor_bone_id,
                SKEL_PELVIS | SKEL_SPINE0 | SKEL_SPINE1 | SKEL_SPINE2 | SKEL_SPINE3
            ) {
                continue;
            }
            if re.anchor_bone_id == SKEL_PELVIS {
                if let Some(target_pos) = re.weighted_target_pos {
                    let (cur_pos, _) = state.effector_world_pose(re.anchor);
                    let delta_w = target_pos - cur_pos;
                    let p_rot = state.parent_world_rot(pelvis_idx);
                    let mut candidate =
                        state.local_pos[pelvis_idx] + p_rot.conjugate() * (delta_w * 0.85);
                    let shift = candidate - initial_pelvis_local_pos;
                    if shift.length_squared()
                        > MAX_EXPLICIT_PELVIS_SHIFT_M * MAX_EXPLICIT_PELVIS_SHIFT_M
                    {
                        candidate = initial_pelvis_local_pos
                            + shift.normalize() * MAX_EXPLICIT_PELVIS_SHIFT_M;
                    }
                    state.local_pos[pelvis_idx] = candidate;
                    state.propagate();
                }
                if let Some(t_rot) = re.weighted_target_rot {
                    ccd_orientation_step(
                        &mut state,
                        pelvis_idx,
                        re.anchor,
                        t_rot,
                        re.align_mode,
                        1.0,
                        damping_rad,
                    );
                }
            } else {
                // Spine0..3 effector
                if let Some(target_pos) = re.weighted_target_pos {
                    let spine_ids = [SKEL_SPINE3, SKEL_SPINE2, SKEL_SPINE1, SKEL_SPINE0, SKEL_PELVIS];
                    for &bone_id in &spine_ids {
                        if let Some(j_idx) = biped_index(bone_id) {
                            if j_idx <= re.anchor.bone_idx {
                                ccd_position_step(
                                    &mut state,
                                    j_idx,
                                    re.anchor,
                                    target_pos,
                                    0.65,
                                    damping_rad,
                                );
                            }
                        }
                    }
                }
                if let Some(t_rot) = re.weighted_target_rot {
                    ccd_orientation_step(
                        &mut state,
                        re.anchor.bone_idx,
                        re.anchor,
                        t_rot,
                        re.align_mode,
                        1.0,
                        damping_rad,
                    );
                }
            }
        }

        // Bounded pelvis residual compensation for unreachable head/chest height deltas
        // (e.g. 6'5" head reaching 5'0" pelvis without violating spine/neck joint limits).
        if !has_pelvis_pin {
            let mut sum_res = Vec3::ZERO;
            let mut count = 0.0_f32;
            for re in resolved_effectors.iter().flatten() {
                if !matches!(re.anchor_bone_id, SKEL_HEAD | SKEL_NECK_1) {
                    continue;
                }
                let Some(target_pos) = re.weighted_target_pos else {
                    continue;
                };
                let (cur_pos, _) = state.effector_world_pose(re.anchor);
                let res = target_pos - cur_pos;
                if res.length() > 0.002 {
                    sum_res += res;
                    count += 1.0;
                }
            }
            if count > 0.0 {
                let avg_res = sum_res / count;
                let p_rot = state.parent_world_rot(pelvis_idx);
                let step_local = p_rot.conjugate() * (avg_res * 0.80);
                let mut candidate = state.local_pos[pelvis_idx] + step_local;
                // Clamp pelvis excursion to physically plausible crouch/lean bounds without
                // yanking prone/kneeling actors upward when initial pelvis z < upright_min_z.
                let upright_min_z: f32 = if has_foot_pin { 0.45 } else { 0.30 };
                let min_z = upright_min_z.min((initial_pelvis_local_pos.z - 0.10).max(0.05));
                let max_z = (initial_pelvis_local_pos.z + 0.25).max(min_z);
                candidate.z = candidate.z.clamp(min_z, max_z);
                candidate.x = candidate
                    .x
                    .clamp(initial_pelvis_local_pos.x - 0.65, initial_pelvis_local_pos.x + 0.65);
                candidate.y = candidate
                    .y
                    .clamp(initial_pelvis_local_pos.y - 0.65, initial_pelvis_local_pos.y + 0.65);
                state.local_pos[pelvis_idx] = candidate;
                state.propagate();
            }
        }

        // ----------------------------------------------------------------
        // Pass 4: Limb Two-Bone IK Refinement
        // ----------------------------------------------------------------
        for re in resolved_effectors.iter().flatten() {
            let limb = match re.anchor_bone_id {
                SKEL_L_HAND => LimbSlot::LeftHand,
                SKEL_R_HAND => LimbSlot::RightHand,
                SKEL_L_FOOT => LimbSlot::LeftFoot,
                SKEL_R_FOOT => LimbSlot::RightFoot,
                _ => continue,
            };
            let (upper_id, mid_id, end_id) = limb_chain_bone_ids(limb);
            let Some(upper_idx) = biped_index(upper_id) else {
                continue;
            };
            let Some(mid_idx) = biped_index(mid_id) else {
                continue;
            };
            let Some(end_idx) = biped_index(end_id) else {
                continue;
            };

            if let Some(target_pos) = re.weighted_target_pos {
                let end_rot_for_offset = re
                    .weighted_target_rot
                    .map(|q| (q * re.anchor.rot_local.conjugate()).normalize())
                    .unwrap_or(state.world_rot[end_idx]);
                let end_target_world = target_pos - end_rot_for_offset * re.anchor.offset_local;

                let (ref_rot, local_pole) = match limb {
                    LimbSlot::LeftHand => (
                        state.world_rot[biped_index(SKEL_SPINE3).unwrap_or(5)],
                        Vec3::new(0.15, 0.25, -0.25),
                    ),
                    LimbSlot::RightHand => (
                        state.world_rot[biped_index(SKEL_SPINE3).unwrap_or(5)],
                        Vec3::new(-0.15, 0.25, -0.25),
                    ),
                    LimbSlot::LeftFoot => (
                        state.world_rot[pelvis_idx],
                        Vec3::new(0.05, -0.40, -0.25),
                    ),
                    LimbSlot::RightFoot => (
                        state.world_rot[pelvis_idx],
                        Vec3::new(-0.05, -0.40, -0.25),
                    ),
                };
                let default_pole_world = state.world_pos[upper_idx] + ref_rot * local_pole;
                // Preserve the animation's own natural limb bend plane during partial-weight
                // effector ramp-in so enabling a 6-DoF corridor never snaps an elbow/knee pole.
                let cur_chord = state.world_pos[end_idx] - state.world_pos[upper_idx];
                let cur_to_mid = state.world_pos[mid_idx] - state.world_pos[upper_idx];
                let cur_perp = if cur_chord.length_squared() > 1e-6 {
                    let u = cur_chord.normalize();
                    cur_to_mid - u * cur_to_mid.dot(u)
                } else {
                    Vec3::ZERO
                };
                let pole_world = if cur_perp.length_squared() > 1e-4 && re.pos_weight < 0.999 {
                    let natural_pole = state.world_pos[upper_idx] + cur_perp.normalize() * 0.35;
                    natural_pole.lerp(default_pole_world, re.pos_weight)
                } else {
                    default_pole_world
                };

                let current_bones = state.to_canonical_world_vec();
                let ik_input = BoneSpaceIkInput {
                    root_transform: root,
                    skeleton: skel,
                    limb,
                    target_world: end_target_world,
                    pole_hint_bone: None,
                };
                let sol = solve_bone_space_ik_with_pole(&ik_input, Some(pole_world), &current_bones);

                let mid_target = Vec3::from_array(sol.result.mid_joint);
                let end_solved = Vec3::from_array(sol.result.end_effector);

                let cur_u = state.world_pos[mid_idx] - state.world_pos[upper_idx];
                let tgt_u = mid_target - state.world_pos[upper_idx];
                if cur_u.length_squared() > 1e-8 && tgt_u.length_squared() > 1e-8 {
                    let delta_u = safe_rotation_arc(cur_u, tgt_u, state.world_rot[upper_idx] * Vec3::X);
                    state.set_joint_world_rot_weighted(
                        upper_idx,
                        (delta_u * state.world_rot[upper_idx]).normalize(),
                        re.pos_weight,
                    );
                }

                // Align the upper limb's anatomical hinge axis (`+X`) with the IK bend-plane
                // normal via humeral/femoral axial twist so the elbow/knee bends purely along
                // its anatomical pitch hinge without hitting lateral yaw limits.
                let tgt_m_pre = end_solved - state.world_pos[mid_idx];
                let u_seg = state.world_pos[mid_idx] - state.world_pos[upper_idx];
                if u_seg.length_squared() > 1e-8 && tgt_m_pre.length_squared() > 1e-8 {
                    let u_dir = u_seg.normalize();
                    let is_arm_limb = matches!(limb, LimbSlot::LeftHand | LimbSlot::RightHand);
                    let bend_normal = if is_arm_limb {
                        tgt_m_pre.cross(u_dir)
                    } else {
                        u_dir.cross(tgt_m_pre)
                    };
                    if bend_normal.length_squared() > 1e-6 {
                        let desired_x = (bend_normal - u_dir * bend_normal.dot(u_dir))
                            .try_normalize();
                        let cur_x_raw = state.world_rot[upper_idx] * Vec3::X;
                        let cur_x = (cur_x_raw - u_dir * cur_x_raw.dot(u_dir)).try_normalize();
                        if let (Some(cx), Some(dx)) = (cur_x, desired_x) {
                            let twist_q = safe_rotation_arc(cx, dx, u_dir);
                            let twist_pos = if twist_q.w < 0.0 { -twist_q } else { twist_q };
                            let scaled_twist = if re.pos_weight < 0.999 {
                                Quat::IDENTITY.slerp(twist_pos, re.pos_weight).normalize()
                            } else {
                                twist_pos
                            };
                            state.set_joint_world_rot_weighted(
                                upper_idx,
                                (scaled_twist * state.world_rot[upper_idx]).normalize(),
                                re.pos_weight,
                            );
                        }
                    }
                }

                let cur_m = state.world_pos[end_idx] - state.world_pos[mid_idx];
                let tgt_m = end_solved - state.world_pos[mid_idx];
                if cur_m.length_squared() > 1e-8 && tgt_m.length_squared() > 1e-8 {
                    let delta_m = safe_rotation_arc(cur_m, tgt_m, state.world_rot[mid_idx] * Vec3::X);
                    state.set_joint_world_rot_weighted(
                        mid_idx,
                        (delta_m * state.world_rot[mid_idx]).normalize(),
                        re.pos_weight,
                    );
                }
            }

            if let Some(t_rot) = re.weighted_target_rot {
                ccd_orientation_step(
                    &mut state,
                    end_idx,
                    re.anchor,
                    t_rot,
                    re.align_mode,
                    1.0,
                    std::f32::consts::PI,
                );
            }
        }
    }

    let mut effector_errors_mm = Vec::with_capacity(effectors.len());
    let mut max_effector_error_mm = 0.0_f32;
    for (eff, resolved) in effectors.iter().zip(resolved_effectors.iter()) {
        let err_mm = if let Some(re) = resolved {
            if let Some(target_pos) = re.weighted_target_pos {
                let (pos, _) = state.effector_world_pose(re.anchor);
                let d = (pos - target_pos).length() * 1000.0;
                if d.is_finite() { d } else { 0.0 }
            } else {
                0.0
            }
        } else {
            0.0
        };
        if err_mm > max_effector_error_mm {
            max_effector_error_mm = err_mm;
        }
        effector_errors_mm.push((eff.source_bone_id, err_mm));
    }

    MultiChainIkResult {
        bones: state.to_world_vec(),
        max_effector_error_mm,
        effector_errors_mm,
        joint_limit_clamps: state.limit_clamps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rotation_angle_deg(a: Quat, b: Quat) -> f32 {
        let d = a.normalize().dot(b.normalize()).abs().clamp(0.0, 1.0);
        (2.0 * d.acos()).to_degrees()
    }

    #[test]
    fn swing_twist_roundtrip_and_degenerate_guards() {
        let swing = Quat::from_axis_angle(Vec3::X, 0.35_f32);
        let twist = Quat::from_axis_angle(Vec3::Z, -0.60_f32);
        let combined = (swing * twist).normalize();

        let (s_out, t_out) = decompose_swing_twist(combined, Vec3::Z);
        let recomposed = (s_out * t_out).normalize();
        assert!(
            rotation_angle_deg(combined, recomposed) < 1e-3,
            "swing * twist should roundtrip exactly"
        );
        assert!(rotation_angle_deg(s_out, swing) < 1e-3);
        assert!(rotation_angle_deg(t_out, twist) < 1e-3);

        // Degenerate zero-norm twist axis and NaN quaternion guards
        let (ds, dt) = decompose_swing_twist(combined, Vec3::ZERO);
        assert!(rotation_angle_deg(ds, combined) < 1e-3);
        assert_eq!(dt, Quat::IDENTITY);

        let (ns, nt) = decompose_swing_twist(Quat::from_xyzw(f32::NAN, 0.0, 0.0, 1.0), Vec3::Z);
        assert_eq!(ns, Quat::IDENTITY);
        assert_eq!(nt, Quat::IDENTITY);
    }

    #[test]
    fn extreme_clamping_prevents_excessive_neck_twist_and_backward_elbow() {
        // Neck twist > 75 deg must be clamped to <= 75 deg (default is +-45 deg)
        let neck_limit = default_joint_limit_for_bone(SKEL_NECK_1).expect("neck limit");
        let extreme_neck = Quat::from_axis_angle(Vec3::Z, 130.0_f32.to_radians());
        let clamped_neck = clamp_local_rotation_swing_twist(extreme_neck, &neck_limit);
        let (_, neck_twist) = decompose_swing_twist(clamped_neck, neck_limit.twist_axis);
        let twist_deg = 2.0 * neck_twist.w.clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            twist_deg <= 75.0 + 1e-3,
            "neck twist {twist_deg} deg exceeded 75 deg"
        );
        assert!(
            (twist_deg - 45.0).abs() < 0.5,
            "expected clamp to 45 deg, got {twist_deg}"
        );

        // Head twist > 75 deg must be clamped to <= 55 deg
        let head_limit = default_joint_limit_for_bone(SKEL_HEAD).expect("head limit");
        let extreme_head = Quat::from_axis_angle(Vec3::Z, -140.0_f32.to_radians());
        let clamped_head = clamp_local_rotation_swing_twist(extreme_head, &head_limit);
        let (_, head_twist) = decompose_swing_twist(clamped_head, head_limit.twist_axis);
        let head_twist_deg = 2.0 * head_twist.w.clamp(-1.0, 1.0).acos().to_degrees();
        assert!(head_twist_deg <= 75.0 + 1e-3);

        // Hand target behind/below shoulder should bend elbow forward (-Y), never backward (+Y)
        let skel = SkeletonMetrics::preset_average();
        let root = TransformPod::IDENTITY;
        let initial = default_biped_bones(root, skel);
        let target = Vec3::new(-0.22, -0.30, 1.28);
        let eff = EffectorTarget {
            source_bone_id: SKEL_R_HAND,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: target,
            target_rot: None,
            position_weight: 1.0,
            orientation_weight: 0.0,
            align_mode: EffectorAlignMode::PositionOnly,
        };
        let res = solve_multi_chain_ik(root, skel, &initial, &[eff], &MultiChainIkConfig::default());
        let shoulder = res
            .bones
            .iter()
            .find(|&&(id, _)| id == SKEL_R_UPPER_ARM)
            .unwrap()
            .1
            .position_vec3();
        let elbow = res
            .bones
            .iter()
            .find(|&&(id, _)| id == SKEL_R_FOREARM)
            .unwrap()
            .1
            .position_vec3();
        let hand = res
            .bones
            .iter()
            .find(|&&(id, _)| id == SKEL_R_HAND)
            .unwrap()
            .1
            .position_vec3();
        // Midpoint of shoulder-hand vs elbow: elbow should be behind (+Y) or outward (-X),
        // i.e., arm bends forward toward -Y target rather than hyperextending backward.
        let mid_line = (shoulder + hand) * 0.5;
        assert!(
            elbow.y >= mid_line.y - 0.05,
            "elbow ({:?}) bent backward relative to shoulder-hand midpoint ({:?})",
            elbow,
            mid_line
        );
    }

    #[test]
    fn height_delta_6ft5_to_5ft0_head_to_chest_and_pelvis_under_5mm_with_zero_violations() {
        let tall = SkeletonMetrics::preset_6ft5();
        let short = SkeletonMetrics::preset_5ft0();
        let tall_root = TransformPod::IDENTITY;
        let short_root = TransformPod::from_glam(Vec3::new(0.0, -0.45, 0.0), Quat::IDENTITY);

        let tall_init = default_biped_bones(tall_root, tall);
        let short_bones = default_biped_bones(short_root, short);

        let short_chest = short_bones
            .iter()
            .find(|&&(id, _)| id == SKEL_SPINE3)
            .unwrap()
            .1
            .position_vec3();
        let short_pelvis = short_bones
            .iter()
            .find(|&&(id, _)| id == SKEL_PELVIS)
            .unwrap()
            .1
            .position_vec3();

        for (label, target) in [("chest", short_chest), ("pelvis", short_pelvis)] {
            let eff = EffectorTarget {
                source_bone_id: SKEL_HEAD,
                source_offset_local: Vec3::ZERO,
                source_rot_local: Quat::IDENTITY,
                target_world: target,
                target_rot: None,
                position_weight: 1.0,
                orientation_weight: 0.0,
                align_mode: EffectorAlignMode::PositionOnly,
            };
            let res = solve_multi_chain_ik(
                tall_root,
                tall,
                &tall_init,
                &[eff],
                &MultiChainIkConfig::default(),
            );
            assert!(
                res.max_effector_error_mm < 5.0,
                "6'5\" head -> 5'0\" {label} error was {} mm (expected < 5 mm)",
                res.max_effector_error_mm
            );

            // Verify zero limit violations on all solved canonical joints.
            for i in 0..22 {
                let (bone_id, parent_id) = BIPED_V1_PARENTS[i];
                let Some(limit) = default_joint_limit_for_bone(bone_id) else {
                    continue;
                };
                let p_rot = parent_id
                    .and_then(biped_index)
                    .map_or(tall_root.rotation_quat(), |pi| res.bones[pi].1.rotation_quat());
                let local_q = (p_rot.conjugate() * res.bones[i].1.rotation_quat()).normalize();
                let clamped = clamp_local_rotation_swing_twist(local_q, &limit);
                assert!(
                    rotation_angle_deg(local_q, clamped) < 0.1,
                    "joint {bone_id} violated swing-twist limit for {label}"
                );
            }
        }
    }

    #[test]
    fn align_normal_and_full_6dof_orientation_convergence() {
        let skel = SkeletonMetrics::preset_average();
        let root = TransformPod::IDENTITY;
        let initial = default_biped_bones(root, skel);
        let head_pos = initial
            .iter()
            .find(|&&(id, _)| id == SKEL_HEAD)
            .unwrap()
            .1
            .position_vec3();

        // AlignNormal: pitch head forward/down by 25 deg around +X
        let target_rot_normal = Quat::from_axis_angle(Vec3::X, -25.0_f32.to_radians());
        let eff_normal = EffectorTarget {
            source_bone_id: SKEL_HEAD,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: head_pos + Vec3::new(0.0, -0.05, -0.02),
            target_rot: Some(target_rot_normal),
            position_weight: 1.0,
            orientation_weight: 1.0,
            align_mode: EffectorAlignMode::AlignNormal,
        };
        let res_normal = solve_multi_chain_ik(
            root,
            skel,
            &initial,
            &[eff_normal],
            &MultiChainIkConfig::default(),
        );
        let solved_head_rot = res_normal
            .bones
            .iter()
            .find(|&&(id, _)| id == SKEL_HEAD)
            .unwrap()
            .1
            .rotation_quat();
        let solved_fwd = (solved_head_rot * Vec3::NEG_Y).normalize();
        let target_fwd = (target_rot_normal * Vec3::NEG_Y).normalize();
        let fwd_err_deg = solved_fwd.dot(target_fwd).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            fwd_err_deg < 3.0,
            "AlignNormal forward error {fwd_err_deg} deg exceeded 3 deg"
        );

        // Full6DoF: pitch + yaw + roll within anatomical limits
        let target_rot_6dof = (Quat::from_axis_angle(Vec3::Z, 20.0_f32.to_radians())
            * Quat::from_axis_angle(Vec3::X, -15.0_f32.to_radians())
            * Quat::from_axis_angle(Vec3::Y, 10.0_f32.to_radians()))
        .normalize();
        let eff_6dof = EffectorTarget {
            source_bone_id: SKEL_HEAD,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: head_pos,
            target_rot: Some(target_rot_6dof),
            position_weight: 1.0,
            orientation_weight: 1.0,
            align_mode: EffectorAlignMode::Full6DoF,
        };
        let res_6dof = solve_multi_chain_ik(
            root,
            skel,
            &initial,
            &[eff_6dof],
            &MultiChainIkConfig::default(),
        );
        let solved_6dof_rot = res_6dof
            .bones
            .iter()
            .find(|&&(id, _)| id == SKEL_HEAD)
            .unwrap()
            .1
            .rotation_quat();
        let full_err_deg = rotation_angle_deg(solved_6dof_rot, target_rot_6dof);
        assert!(
            full_err_deg < 3.0,
            "Full6DoF orientation error {full_err_deg} deg exceeded 3 deg"
        );
    }

    #[test]
    fn split_delta_by_yield_invariants_and_align_mode_roundtrip() {
        let delta = Vec3::new(0.4, -0.8, 0.2);

        let (a, b) = split_delta_by_yield(delta, 1.0, 3.0);
        assert!((a - delta * 0.25).length() < 1e-6);
        assert!((b - delta * 0.75).length() < 1e-6);
        assert!(((a + b) - delta).length() < 1e-6);

        // Both zero -> equal split
        let (ea, eb) = split_delta_by_yield(delta, 0.0, 0.0);
        assert!((ea - delta * 0.5).length() < 1e-6);
        assert!((eb - delta * 0.5).length() < 1e-6);

        // Negative / NaN yields clamped to 0.0
        let (na, nb) = split_delta_by_yield(delta, -5.0, 2.0);
        assert_eq!(na, Vec3::ZERO);
        assert!((nb - delta).length() < 1e-6);

        let (fa, fb) = split_delta_by_yield(Vec3::NAN, 1.0, 1.0);
        assert_eq!(fa, Vec3::ZERO);
        assert_eq!(fb, Vec3::ZERO);

        // EffectorAlignMode helpers
        for mode in [
            EffectorAlignMode::PositionOnly,
            EffectorAlignMode::AlignNormal,
            EffectorAlignMode::Full6DoF,
        ] {
            assert_eq!(EffectorAlignMode::from_u8(mode.as_u8()), Some(mode));
        }
        assert_eq!(EffectorAlignMode::from_u8(99), None);
        assert_eq!(
            EffectorAlignMode::from_name("align_normal"),
            Some(EffectorAlignMode::AlignNormal)
        );
        assert_eq!(
            EffectorAlignMode::from_name("full_6_dof"),
            Some(EffectorAlignMode::Full6DoF)
        );
    }

    #[test]
    fn asymmetric_hinge_limits_prevent_knee_elbow_hyperextension_and_hip_overextension() {
        // Knee (SKEL_L_CALF): backward flexion (+110 deg around +X) is allowed,
        // forward hyperextension (-60 deg around +X) is clamped strictly to <= 5 deg.
        let knee = default_joint_limit_for_bone(SKEL_L_CALF).expect("knee limit");
        let knee_flex = Quat::from_axis_angle(Vec3::X, 110.0_f32.to_radians());
        assert!(
            rotation_angle_deg(clamp_local_rotation_swing_twist(knee_flex, &knee), knee_flex) < 0.1,
            "normal +110 deg knee flexion must not be clamped"
        );
        let knee_hyper = Quat::from_axis_angle(Vec3::X, -60.0_f32.to_radians());
        let knee_clamped = clamp_local_rotation_swing_twist(knee_hyper, &knee);
        let knee_hyper_deg = rotation_angle_deg(knee_clamped, Quat::IDENTITY);
        assert!(
            knee_hyper_deg <= 5.0 + 1e-2,
            "knee hyperextension must be clamped to <= 5 deg, got {knee_hyper_deg:.2} deg"
        );

        // Elbow (SKEL_R_FOREARM): forward flexion (-115 deg around +X) is allowed,
        // backward hyperextension (+60 deg around +X) is clamped strictly to <= 5 deg.
        let elbow = default_joint_limit_for_bone(SKEL_R_FOREARM).expect("elbow limit");
        let elbow_flex = Quat::from_axis_angle(Vec3::X, -115.0_f32.to_radians());
        assert!(
            rotation_angle_deg(clamp_local_rotation_swing_twist(elbow_flex, &elbow), elbow_flex) < 0.1,
            "normal -115 deg elbow flexion must not be clamped"
        );
        let elbow_hyper = Quat::from_axis_angle(Vec3::X, 60.0_f32.to_radians());
        let elbow_clamped = clamp_local_rotation_swing_twist(elbow_hyper, &elbow);
        let elbow_hyper_deg = rotation_angle_deg(elbow_clamped, Quat::IDENTITY);
        assert!(
            elbow_hyper_deg <= 5.0 + 1e-2,
            "elbow hyperextension must be clamped to <= 5 deg, got {elbow_hyper_deg:.2} deg"
        );

        // Hip (SKEL_L_THIGH): forward flexion (-95 deg) allowed, backward extension (+90 deg) clamped to <= 30 deg.
        let hip = default_joint_limit_for_bone(SKEL_L_THIGH).expect("hip limit");
        let hip_flex = Quat::from_axis_angle(Vec3::X, -95.0_f32.to_radians());
        assert!(
            rotation_angle_deg(clamp_local_rotation_swing_twist(hip_flex, &hip), hip_flex) < 0.1
        );
        let hip_ext = Quat::from_axis_angle(Vec3::X, 90.0_f32.to_radians());
        let hip_ext_clamped = clamp_local_rotation_swing_twist(hip_ext, &hip);
        let hip_ext_deg = rotation_angle_deg(hip_ext_clamped, Quat::IDENTITY);
        assert!(
            hip_ext_deg <= 30.0 + 1e-2,
            "hip extension must be clamped to <= 30 deg, got {hip_ext_deg:.2} deg"
        );
    }

    #[test]
    fn multi_chain_ik_preserves_extra_bones_skips_unknown_effectors_and_avoids_weight_inflation() {
        let skel = SkeletonMetrics::preset_average();
        let root = TransformPod::IDENTITY;
        let mut initial = default_biped_bones(root, skel);
        let head_pos = initial
            .iter()
            .find(|&&(id, _)| id == SKEL_HEAD)
            .unwrap()
            .1
            .position_vec3();
        let l_hand_pos = initial
            .iter()
            .find(|&&(id, _)| id == SKEL_L_HAND)
            .unwrap()
            .1
            .position_vec3();

        // Add non-22 bones: FACIAL_jaw (near head) and a finger bone (near left hand).
        let jaw_id = backlot_bridge::resolve_bone_id("FACIAL_jaw");
        let finger_id = backlot_bridge::resolve_bone_id("SKEL_L_Finger11");
        initial.push((
            jaw_id,
            TransformPod::from_glam(head_pos + Vec3::new(0.0, -0.06, -0.05), Quat::IDENTITY),
        ));
        initial.push((
            finger_id,
            TransformPod::from_glam(l_hand_pos + Vec3::new(0.0, -0.04, -0.02), Quat::IDENTITY),
        ));

        // 1. Unknown source_bone_id not in initial_bones must NOT drag SKEL_HEAD.
        let unknown_eff = EffectorTarget {
            source_bone_id: 42424,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: Vec3::new(2.0, -2.0, 0.2),
            target_rot: None,
            position_weight: 1.0,
            orientation_weight: 0.0,
            align_mode: EffectorAlignMode::PositionOnly,
        };
        let res_unknown = solve_multi_chain_ik(
            root,
            skel,
            &initial,
            &[unknown_eff],
            &MultiChainIkConfig::default(),
        );
        let solved_head = res_unknown
            .bones
            .iter()
            .find(|&&(id, _)| id == SKEL_HEAD)
            .unwrap()
            .1
            .position_vec3();
        assert!(
            (solved_head - head_pos).length() < 1e-4,
            "unknown effector bone must be skipped, not drag SKEL_HEAD"
        );
        assert!(res_unknown.bones.iter().any(|&(id, _)| id == jaw_id));
        assert!(res_unknown.bones.iter().any(|&(id, _)| id == finger_id));

        // 2. Partial weight (w = 0.5) must NOT inflate across iterations (iter=1 vs iter=8 match).
        let r_hand_init = initial
            .iter()
            .find(|&&(id, _)| id == SKEL_R_HAND)
            .unwrap()
            .1
            .position_vec3();
        let r_hand_target = r_hand_init + Vec3::new(0.0, -0.24, 0.20);
        let half_eff = EffectorTarget {
            source_bone_id: SKEL_R_HAND,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: r_hand_target,
            target_rot: None,
            position_weight: 0.5,
            orientation_weight: 0.0,
            align_mode: EffectorAlignMode::PositionOnly,
        };
        let res_1 = solve_multi_chain_ik(
            root,
            skel,
            &initial,
            &[half_eff],
            &MultiChainIkConfig {
                iterations: 1,
                ..Default::default()
            },
        );
        let res_8 = solve_multi_chain_ik(
            root,
            skel,
            &initial,
            &[half_eff],
            &MultiChainIkConfig {
                iterations: 8,
                ..Default::default()
            },
        );
        let pos_1 = res_1.bones.iter().find(|&&(id, _)| id == SKEL_R_HAND).unwrap().1.position_vec3();
        let pos_8 = res_8.bones.iter().find(|&&(id, _)| id == SKEL_R_HAND).unwrap().1.position_vec3();
        let expected_mid = r_hand_init.lerp(r_hand_target, 0.5);
        assert!(
            (pos_8 - expected_mid).length() < 0.015,
            "w=0.5 over 8 iters inflated away from midpoint: got {pos_8:?}, expected {expected_mid:?}"
        );
        assert!(
            (pos_8 - pos_1).length() < 0.015,
            "w=0.5 should be iteration-invariant: iter1={pos_1:?}, iter8={pos_8:?}"
        );

        // 3. Explicit pelvis effector must clamp to <= 0.85m shift; prone initial pelvis (<0.45m)
        // must never panic or be forced upward to 0.45m.
        let extreme_pelvis = EffectorTarget {
            source_bone_id: SKEL_PELVIS,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: Vec3::new(10.0, 0.0, 1.0),
            target_rot: None,
            position_weight: 1.0,
            orientation_weight: 0.0,
            align_mode: EffectorAlignMode::PositionOnly,
        };
        let res_pelvis = solve_multi_chain_ik(
            root,
            skel,
            &initial,
            &[extreme_pelvis],
            &MultiChainIkConfig::default(),
        );
        let init_pelvis = initial.iter().find(|&&(id, _)| id == SKEL_PELVIS).unwrap().1.position_vec3();
        let solved_pelvis = res_pelvis.bones.iter().find(|&&(id, _)| id == SKEL_PELVIS).unwrap().1.position_vec3();
        assert!(
            (solved_pelvis - init_pelvis).length() <= 0.85 + 1e-3,
            "explicit pelvis effector must clamp to 0.85m, moved {:.3}m",
            (solved_pelvis - init_pelvis).length()
        );

        // Prone pose with pelvis at z = 0.16m + foot pin + head target must not panic or yank pelvis to 0.45m.
        let mut prone_bones = initial.clone();
        for (_, tf) in &mut prone_bones {
            tf.position[2] = (tf.position[2] * 0.18).max(0.05);
        }
        let prone_pelvis_z = prone_bones
            .iter()
            .find(|&&(id, _)| id == SKEL_PELVIS)
            .unwrap()
            .1
            .position[2];
        assert!(prone_pelvis_z < 0.30);
        let prone_effs = [
            EffectorTarget {
                source_bone_id: SKEL_HEAD,
                source_offset_local: Vec3::ZERO,
                source_rot_local: Quat::IDENTITY,
                target_world: Vec3::new(0.0, -0.5, 0.12),
                target_rot: None,
                position_weight: 1.0,
                orientation_weight: 0.0,
                align_mode: EffectorAlignMode::PositionOnly,
            },
            EffectorTarget {
                source_bone_id: SKEL_L_FOOT,
                source_offset_local: Vec3::ZERO,
                source_rot_local: Quat::IDENTITY,
                target_world: Vec3::new(0.1, 0.4, 0.05),
                target_rot: None,
                position_weight: 1.0,
                orientation_weight: 0.0,
                align_mode: EffectorAlignMode::PositionOnly,
            },
        ];
        let res_prone = solve_multi_chain_ik(
            root,
            skel,
            &prone_bones,
            &prone_effs,
            &MultiChainIkConfig::default(),
        );
        let solved_prone_pelvis_z = res_prone
            .bones
            .iter()
            .find(|&&(id, _)| id == SKEL_PELVIS)
            .unwrap()
            .1
            .position[2];
        assert!(
            solved_prone_pelvis_z < 0.45,
            "prone pelvis must not be yanked up to upright min_z=0.45m, got {solved_prone_pelvis_z}"
        );

        // 4. Antiparallel safe_rotation_arc produces a valid finite 180-deg unit quaternion.
        let q180 = safe_rotation_arc(Vec3::NEG_Z, Vec3::Z, Vec3::X);
        assert!(q180.is_finite());
        assert!((q180.length() - 1.0).abs() < 1e-5);
        assert!(((q180 * Vec3::NEG_Z) - Vec3::Z).length() < 1e-4);
    }

    #[test]
    fn c1_tanh_soft_stretch_damper_continuity_and_bounds() {
        let l1 = 0.45f32;
        let l2 = 0.45f32;
        let total = l1 + l2;
        let soft_start = 0.94 * total;
        let max_reach = 0.992 * total;

        // Exact C0 and C1 continuity across soft_start = 0.94 * (L1 + L2).
        let eps = 1e-4;
        let (d_minus, c_minus) = soft_stretch_ik_reach(soft_start - eps, l1, l2);
        let (d_zero, _) = soft_stretch_ik_reach(soft_start, l1, l2);
        let (d_plus, c_plus) = soft_stretch_ik_reach(soft_start + eps, l1, l2);
        assert!(!c_minus);
        assert!(c_plus);
        assert!((d_zero - soft_start).abs() < 1e-6);
        let deriv_left = (d_zero - d_minus) / eps;
        let deriv_right = (d_plus - d_zero) / eps;
        assert!(
            (deriv_left - 1.0).abs() < 1e-3 && (deriv_right - 1.0).abs() < 1e-3,
            "expected C1 derivative = 1.0 at soft_start, got left={deriv_left}, right={deriv_right}"
        );

        // Strictly monotonically increasing and strictly bounded by 0.992 * (L1 + L2) with smooth bend angle.
        let mut prev_d = 0.0f32;
        let mut prev_bend: Option<f32> = None;
        for step in 80..=140 {
            let frac = step as f32 * 0.01;
            let raw = total * frac;
            let res = solve_two_bone_ik(Vec3::ZERO, Vec3::new(0.0, 0.0, -raw), Vec3::NEG_Y, l1, l2);
            let actual_d = Vec3::from_array(res.end_effector).length();
            assert!(actual_d >= prev_d - 1e-6, "reach must be monotonic");
            assert!(
                actual_d <= max_reach + 1e-5,
                "reach {actual_d} must stay <= 0.992*(L1+L2)={max_reach}"
            );
            // Smooth bend angle: no sudden knee snap kink across 0.94..1.05.
            if let Some(pb) = prev_bend {
                assert!(
                    (res.bend_angle_deg - pb).abs() < 5.0,
                    "knee bend discontinuity at frac={frac}: prev={pb}, now={}",
                    res.bend_angle_deg
                );
            }
            assert!(res.bend_angle_deg > 5.0, "knee must never snap fully locked at 0 deg");
            prev_d = actual_d;
            prev_bend = Some(res.bend_angle_deg);
        }
    }
}
