use glam::{Quat, Vec3};

use crate::types::{LimbSlot, SkeletonMetrics, TransformPod};

pub const SKEL_ROOT: u16 = 0;
pub const SKEL_PELVIS: u16 = 11816;
pub const SKEL_SPINE0: u16 = 23553;
pub const SKEL_SPINE1: u16 = 24816;
pub const SKEL_SPINE2: u16 = 24817;
pub const SKEL_SPINE3: u16 = 24818;
pub const SKEL_NECK_1: u16 = 39317;
pub const SKEL_HEAD: u16 = 31086;
pub const SKEL_L_CLAVICLE: u16 = 64729;
pub const SKEL_L_UPPER_ARM: u16 = 45509;
pub const SKEL_L_FOREARM: u16 = 61163;
pub const SKEL_L_HAND: u16 = 18905;
pub const SKEL_R_CLAVICLE: u16 = 10706;
pub const SKEL_R_UPPER_ARM: u16 = 40269;
pub const SKEL_R_FOREARM: u16 = 28252;
pub const SKEL_R_HAND: u16 = 57005;
pub const SKEL_L_THIGH: u16 = 58271;
pub const SKEL_L_CALF: u16 = 63931;
pub const SKEL_L_FOOT: u16 = 14201;
pub const SKEL_R_THIGH: u16 = 51826;
pub const SKEL_R_CALF: u16 = 36864;
pub const SKEL_R_FOOT: u16 = 52301;

/// Canonical `rage9_biped_v1` skeleton bone registry (`(name, bone_id)`).
pub const RAGE9_BIPED_V1_BONES: &[(&str, u16)] = &[
    ("SKEL_ROOT", SKEL_ROOT),
    ("SKEL_Pelvis", SKEL_PELVIS),
    ("SKEL_Spine0", SKEL_SPINE0),
    ("SKEL_Spine1", SKEL_SPINE1),
    ("SKEL_Spine2", SKEL_SPINE2),
    ("SKEL_Spine3", SKEL_SPINE3),
    ("SKEL_Neck_1", SKEL_NECK_1),
    ("SKEL_Head", SKEL_HEAD),
    ("SKEL_L_Clavicle", SKEL_L_CLAVICLE),
    ("SKEL_L_UpperArm", SKEL_L_UPPER_ARM),
    ("SKEL_L_Forearm", SKEL_L_FOREARM),
    ("SKEL_L_Hand", SKEL_L_HAND),
    ("SKEL_R_Clavicle", SKEL_R_CLAVICLE),
    ("SKEL_R_UpperArm", SKEL_R_UPPER_ARM),
    ("SKEL_R_Forearm", SKEL_R_FOREARM),
    ("SKEL_R_Hand", SKEL_R_HAND),
    ("SKEL_L_Thigh", SKEL_L_THIGH),
    ("SKEL_L_Calf", SKEL_L_CALF),
    ("SKEL_L_Foot", SKEL_L_FOOT),
    ("SKEL_R_Thigh", SKEL_R_THIGH),
    ("SKEL_R_Calf", SKEL_R_CALF),
    ("SKEL_R_Foot", SKEL_R_FOOT),
];

/// Look up a canonical `rage9_biped_v1` bone ID by its exact skeleton bone name.
pub fn bone_name_to_id(name: &str) -> Option<u16> {
    RAGE9_BIPED_V1_BONES
        .iter()
        .find_map(|&(bone_name, id)| (bone_name == name).then_some(id))
}

/// Look up a canonical `rage9_biped_v1` bone name by its `u16` bone ID.
pub fn bone_id_to_name(id: u16) -> Option<&'static str> {
    RAGE9_BIPED_V1_BONES
        .iter()
        .find_map(|&(bone_name, bone_id)| (bone_id == id).then_some(bone_name))
}

/// Resolve any skeleton bone name to a deterministic `u16` bone ID.
///
/// Returns the canonical `rage9_biped_v1` ID when matched; otherwise computes the
/// exact same folded 64-bit FNV-1a ID (skipping `0` and all 22 canonical IDs) as
/// `tools/blender/backlot_export.py::resolve_bclip_bone_id`.
pub fn resolve_bone_id(name: &str) -> u16 {
    if let Some(canonical) = bone_name_to_id(name) {
        return canonical;
    }
    let h = crate::types::hash_canonical_str(name);
    let mut cand = (((h >> 48) ^ (h >> 32) ^ (h >> 16) ^ h) & 0xFFFF) as u16;
    for _ in 0..=u16::MAX {
        if cand != 0 && !is_canonical_biped_bone(cand) {
            return cand;
        }
        cand = cand.wrapping_add(1);
    }
    cand
}

/// Return the canonical `(upper, mid, end)` bone IDs for a 3-bone IK limb chain.
pub const fn limb_chain_bone_ids(limb: LimbSlot) -> (u16, u16, u16) {
    match limb {
        LimbSlot::LeftHand => (SKEL_L_UPPER_ARM, SKEL_L_FOREARM, SKEL_L_HAND),
        LimbSlot::RightHand => (SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND),
        LimbSlot::LeftFoot => (SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_FOOT),
        LimbSlot::RightFoot => (SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_FOOT),
    }
}

/// Returns `true` if `bone_id` is one of the 22 canonical `rage9_biped_v1` skeleton bones.
pub const fn is_canonical_biped_bone(bone_id: u16) -> bool {
    matches!(
        bone_id,
        SKEL_ROOT
            | SKEL_PELVIS
            | SKEL_SPINE0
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
            | SKEL_L_THIGH
            | SKEL_L_CALF
            | SKEL_L_FOOT
            | SKEL_R_THIGH
            | SKEL_R_CALF
            | SKEL_R_FOOT
    )
}

/// Return the direct canonical child bone IDs in the `rage9_biped_v1` hierarchy.
pub const fn canonical_bone_children(bone_id: u16) -> &'static [u16] {
    match bone_id {
        SKEL_ROOT => &[SKEL_PELVIS],
        SKEL_PELVIS => &[SKEL_SPINE0, SKEL_L_THIGH, SKEL_R_THIGH],
        SKEL_SPINE0 => &[SKEL_SPINE1],
        SKEL_SPINE1 => &[SKEL_SPINE2],
        SKEL_SPINE2 => &[SKEL_SPINE3],
        SKEL_SPINE3 => &[SKEL_NECK_1, SKEL_L_CLAVICLE, SKEL_R_CLAVICLE],
        SKEL_NECK_1 => &[SKEL_HEAD],
        SKEL_L_CLAVICLE => &[SKEL_L_UPPER_ARM],
        SKEL_L_UPPER_ARM => &[SKEL_L_FOREARM],
        SKEL_L_FOREARM => &[SKEL_L_HAND],
        SKEL_R_CLAVICLE => &[SKEL_R_UPPER_ARM],
        SKEL_R_UPPER_ARM => &[SKEL_R_FOREARM],
        SKEL_R_FOREARM => &[SKEL_R_HAND],
        SKEL_L_THIGH => &[SKEL_L_CALF],
        SKEL_L_CALF => &[SKEL_L_FOOT],
        SKEL_R_THIGH => &[SKEL_R_CALF],
        SKEL_R_CALF => &[SKEL_R_FOOT],
        _ => &[],
    }
}

/// Canonical `rage9_biped_v1` parent topology `(bone_id, parent_id)` in topological
/// parent-before-child order so Forward Kinematics can execute in a single linear pass.
pub const BIPED_V1_PARENTS: [(u16, Option<u16>); 22] = [
    (SKEL_ROOT, None),
    (SKEL_PELVIS, Some(SKEL_ROOT)),
    (SKEL_SPINE0, Some(SKEL_PELVIS)),
    (SKEL_SPINE1, Some(SKEL_SPINE0)),
    (SKEL_SPINE2, Some(SKEL_SPINE1)),
    (SKEL_SPINE3, Some(SKEL_SPINE2)),
    (SKEL_NECK_1, Some(SKEL_SPINE3)),
    (SKEL_HEAD, Some(SKEL_NECK_1)),
    (SKEL_L_CLAVICLE, Some(SKEL_SPINE3)),
    (SKEL_L_UPPER_ARM, Some(SKEL_L_CLAVICLE)),
    (SKEL_L_FOREARM, Some(SKEL_L_UPPER_ARM)),
    (SKEL_L_HAND, Some(SKEL_L_FOREARM)),
    (SKEL_R_CLAVICLE, Some(SKEL_SPINE3)),
    (SKEL_R_UPPER_ARM, Some(SKEL_R_CLAVICLE)),
    (SKEL_R_FOREARM, Some(SKEL_R_UPPER_ARM)),
    (SKEL_R_HAND, Some(SKEL_R_FOREARM)),
    (SKEL_L_THIGH, Some(SKEL_PELVIS)),
    (SKEL_L_CALF, Some(SKEL_L_THIGH)),
    (SKEL_L_FOOT, Some(SKEL_L_CALF)),
    (SKEL_R_THIGH, Some(SKEL_PELVIS)),
    (SKEL_R_CALF, Some(SKEL_R_THIGH)),
    (SKEL_R_FOOT, Some(SKEL_R_CALF)),
];

/// Return the canonical parent bone ID for a `rage9_biped_v1` bone, or `None` for
/// `SKEL_ROOT` and unknown bone IDs.
pub const fn bone_parent_id(bone_id: u16) -> Option<u16> {
    match bone_id {
        SKEL_PELVIS => Some(SKEL_ROOT),
        SKEL_SPINE0 => Some(SKEL_PELVIS),
        SKEL_SPINE1 => Some(SKEL_SPINE0),
        SKEL_SPINE2 => Some(SKEL_SPINE1),
        SKEL_SPINE3 => Some(SKEL_SPINE2),
        SKEL_NECK_1 => Some(SKEL_SPINE3),
        SKEL_HEAD => Some(SKEL_NECK_1),
        SKEL_L_CLAVICLE => Some(SKEL_SPINE3),
        SKEL_L_UPPER_ARM => Some(SKEL_L_CLAVICLE),
        SKEL_L_FOREARM => Some(SKEL_L_UPPER_ARM),
        SKEL_L_HAND => Some(SKEL_L_FOREARM),
        SKEL_R_CLAVICLE => Some(SKEL_SPINE3),
        SKEL_R_UPPER_ARM => Some(SKEL_R_CLAVICLE),
        SKEL_R_FOREARM => Some(SKEL_R_UPPER_ARM),
        SKEL_R_HAND => Some(SKEL_R_FOREARM),
        SKEL_L_THIGH => Some(SKEL_PELVIS),
        SKEL_L_CALF => Some(SKEL_L_THIGH),
        SKEL_L_FOOT => Some(SKEL_L_CALF),
        SKEL_R_THIGH => Some(SKEL_PELVIS),
        SKEL_R_CALF => Some(SKEL_R_THIGH),
        SKEL_R_FOOT => Some(SKEL_R_CALF),
        _ => None,
    }
}

fn biped_v1_index(bone_id: u16) -> Option<usize> {
    BIPED_V1_PARENTS.iter().position(|&(id, _)| id == bone_id)
}

fn default_biped_rest_positions(skel: SkeletonMetrics) -> [(u16, Vec3); 22] {
    let pelvis_z = skel.pelvis_height_mm as f32 / 1000.0;
    let shoulder_z = skel.shoulder_height_mm as f32 / 1000.0;
    let spine_span = (shoulder_z - pelvis_z).max(0.15);

    let arm_span = skel.arm_span_mm as f32 / 1000.0;
    let shoulder_x = (arm_span * 0.11).max(0.12);
    let clavicle_x = shoulder_x * 0.36;
    let upper_arm = (arm_span * 0.185).max(0.18);
    let forearm = (arm_span * 0.175).max(0.17);

    let upper_leg = (skel.upper_leg_mm as f32 / 1000.0).max(0.20);
    let lower_leg = (skel.lower_leg_mm as f32 / 1000.0).max(0.20);
    let heel_z = skel.heel_offset_mm as f32 / 1000.0;

    let hip_x = (shoulder_x * 0.48).max(0.08);
    let thigh_z = (pelvis_z - 0.02).max(heel_z + lower_leg + upper_leg * 0.5);
    let knee_z = (heel_z + lower_leg).min(thigh_z - 0.05);

    [
        (SKEL_ROOT, Vec3::ZERO),
        (SKEL_PELVIS, Vec3::new(0.0, 0.0, pelvis_z)),
        (SKEL_SPINE0, Vec3::new(0.0, 0.0, pelvis_z + spine_span * 0.20)),
        (SKEL_SPINE1, Vec3::new(0.0, 0.0, pelvis_z + spine_span * 0.45)),
        (SKEL_SPINE2, Vec3::new(0.0, 0.0, pelvis_z + spine_span * 0.70)),
        (SKEL_SPINE3, Vec3::new(0.0, 0.0, shoulder_z)),
        (SKEL_NECK_1, Vec3::new(0.0, 0.0, shoulder_z + 0.08)),
        (SKEL_HEAD, Vec3::new(0.0, 0.0, shoulder_z + 0.19)),
        (SKEL_L_CLAVICLE, Vec3::new(clavicle_x, 0.0, shoulder_z - 0.01)),
        (SKEL_L_UPPER_ARM, Vec3::new(shoulder_x, 0.0, shoulder_z)),
        (SKEL_L_FOREARM, Vec3::new(shoulder_x + 0.03, 0.02, shoulder_z - upper_arm)),
        (SKEL_L_HAND, Vec3::new(shoulder_x + 0.05, -0.05, shoulder_z - upper_arm - forearm)),
        (SKEL_R_CLAVICLE, Vec3::new(-clavicle_x, 0.0, shoulder_z - 0.01)),
        (SKEL_R_UPPER_ARM, Vec3::new(-shoulder_x, 0.0, shoulder_z)),
        (SKEL_R_FOREARM, Vec3::new(-shoulder_x - 0.03, 0.02, shoulder_z - upper_arm)),
        (SKEL_R_HAND, Vec3::new(-shoulder_x - 0.05, -0.05, shoulder_z - upper_arm - forearm)),
        (SKEL_L_THIGH, Vec3::new(hip_x, 0.0, thigh_z)),
        (SKEL_L_CALF, Vec3::new(hip_x, -0.02, knee_z)),
        (SKEL_L_FOOT, Vec3::new(hip_x, -0.01, heel_z)),
        (SKEL_R_THIGH, Vec3::new(-hip_x, 0.0, thigh_z)),
        (SKEL_R_CALF, Vec3::new(-hip_x, -0.02, knee_z)),
        (SKEL_R_FOOT, Vec3::new(-hip_x, -0.01, heel_z)),
    ]
}

/// Compute parent-relative local rest `TransformPod`s for all 22 canonical bones matching
/// [`default_biped_bones`] in canonical `z_up_rh` (`-Y` forward, `Left = +X`, `Right = -X`).
pub fn default_biped_local_bones(skel: SkeletonMetrics) -> Vec<(u16, TransformPod)> {
    let rest_world = default_biped_rest_positions(skel);
    let mut out = Vec::with_capacity(22);
    for (idx, &(bone_id, world_pos)) in rest_world.iter().enumerate() {
        let local_pos = match BIPED_V1_PARENTS[idx].1.and_then(biped_v1_index) {
            Some(parent_idx) => world_pos - rest_world[parent_idx].1,
            None => world_pos,
        };
        out.push((bone_id, TransformPod::from_glam(local_pos, Quat::IDENTITY)));
    }
    out
}

/// Compute 22-bone world-space `TransformPod`s via Forward Kinematics over `BIPED_V1_PARENTS`.
///
/// When `override.local_translation` is `None`, the bone's skeleton-scaled rest length is
/// preserved so height retargeting never squashes or stretches limbs.
pub fn solve_fk_world_bones(
    root: TransformPod,
    skel: SkeletonMetrics,
    overrides: &[crate::types::BonePoseOverride],
) -> Vec<(u16, TransformPod)> {
    solve_fk_world_bones_with_mode(root, skel, overrides, false, 1.0)
}

/// Compute 22-bone world-space `TransformPod`s via Forward Kinematics, supporting both
/// override (`additive = false`) and additive (`additive = true`) modes scaled by `blend_weight`.
pub fn solve_fk_world_bones_with_mode(
    root: TransformPod,
    skel: SkeletonMetrics,
    overrides: &[crate::types::BonePoseOverride],
    additive: bool,
    blend_weight: f32,
) -> Vec<(u16, TransformPod)> {
    solve_fk_world_bones_layered(root, skel, &[(overrides, additive, blend_weight)])
}

/// Returns `true` for leaf canonical bones or custom/deform non-canonical bones where
/// `local_scale` can be applied directly without introducing child-bone shear.
pub const fn is_scale_safe_leaf_bone(bone_id: u16) -> bool {
    match bone_id {
        SKEL_HEAD | SKEL_L_HAND | SKEL_R_HAND | SKEL_L_FOOT | SKEL_R_FOOT => true,
        SKEL_ROOT | SKEL_PELVIS | SKEL_SPINE0 | SKEL_SPINE1 | SKEL_SPINE2 | SKEL_SPINE3
        | SKEL_NECK_1 | SKEL_L_CLAVICLE | SKEL_L_UPPER_ARM | SKEL_L_FOREARM
        | SKEL_R_CLAVICLE | SKEL_R_UPPER_ARM | SKEL_R_FOREARM | SKEL_L_THIGH | SKEL_L_CALF
        | SKEL_R_THIGH | SKEL_R_CALF => false,
        _ => true,
    }
}

/// Compute 22-bone world-space `TransformPod`s via Forward Kinematics across an ordered slice
/// of `(overrides, additive, blend_weight)` layers in a single parent-to-child FK pass.
pub fn solve_fk_world_bones_layered(
    root: TransformPod,
    skel: SkeletonMetrics,
    layers: &[(&[crate::types::BonePoseOverride], bool, f32)],
) -> Vec<(u16, TransformPod)> {
    solve_fk_world_bones_with_scales(root, skel, layers)
        .into_iter()
        .map(|(id, tf, _)| (id, tf))
        .collect()
}

/// Compute 22-bone world-space `TransformPod`s AND clamped per-bone `local_scale` vectors
/// using scale-stripped child propagation (parent scale never shears child world transforms).
pub fn solve_fk_world_bones_with_scales(
    root: TransformPod,
    skel: SkeletonMetrics,
    layers: &[(&[crate::types::BonePoseOverride], bool, f32)],
) -> Vec<(u16, TransformPod, [f32; 3])> {
    let local_rest = default_biped_local_bones(skel);
    let mut local_pos = [Vec3::ZERO; 22];
    let mut local_rot = [Quat::IDENTITY; 22];
    let mut local_scale = [Vec3::ONE; 22];
    for (i, (_, tf)) in local_rest.iter().enumerate() {
        local_pos[i] = tf.position_vec3();
        local_rot[i] = tf.rotation_quat();
    }

    for &(overrides, additive, blend_weight) in layers {
        let global_w = if blend_weight.is_finite() {
            blend_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if global_w <= 0.0 || overrides.is_empty() {
            continue;
        }
        for ov in overrides {
            let Some(idx) = biped_v1_index(ov.bone_id) else {
                continue;
            };
            let w = if ov.weight.is_finite() {
                (ov.weight * global_w).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if w <= 0.0 {
                continue;
            }
            if let Some(t) = ov.local_translation {
                let tv = Vec3::from_array(t);
                if tv.is_finite() {
                    if additive {
                        local_pos[idx] += tv * w;
                    } else {
                        local_pos[idx] = local_pos[idx].lerp(tv, w);
                    }
                }
            }
            if let Some(q) = ov.local_rotation {
                let qv = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
                if qv.is_finite() && qv.length_squared() > 1e-8 {
                    let mut qn = qv.normalize();
                    if additive {
                        if qn.w < 0.0 {
                            qn = -qn;
                        }
                        let delta = Quat::IDENTITY.slerp(qn, w).normalize();
                        local_rot[idx] = (local_rot[idx] * delta).normalize();
                    } else {
                        if local_rot[idx].dot(qn) < 0.0 {
                            qn = -qn;
                        }
                        local_rot[idx] = local_rot[idx].slerp(qn, w).normalize();
                    }
                }
            }
            if let Some(s) = ov.local_scale {
                let sv = Vec3::from_array(crate::types::BonePoseOverride::sanitize_scale(s));
                if additive {
                    let delta = Vec3::ONE.lerp(sv, w);
                    local_scale[idx] = (local_scale[idx] * delta).clamp(Vec3::splat(0.25), Vec3::splat(4.0));
                } else {
                    local_scale[idx] = local_scale[idx].lerp(sv, w).clamp(Vec3::splat(0.25), Vec3::splat(4.0));
                }
            }
        }
    }

    let root_p = root.position_vec3();
    let root_pos = if root_p.is_finite() { root_p } else { Vec3::ZERO };
    let root_rot = root.rotation_quat();

    let mut world_pos = [Vec3::ZERO; 22];
    let mut world_rot = [Quat::IDENTITY; 22];
    let mut out = Vec::with_capacity(22);

    for i in 0..22 {
        let (bone_id, parent_id) = BIPED_V1_PARENTS[i];
        let (p_pos, p_rot) = match parent_id.and_then(biped_v1_index) {
            Some(pi) => (world_pos[pi], world_rot[pi]),
            None => (root_pos, root_rot),
        };
        // Scale-stripped child propagation: parent `local_scale` never shears child transforms.
        world_pos[i] = p_pos + p_rot * local_pos[i];
        world_rot[i] = (p_rot * local_rot[i]).normalize();
        out.push((
            bone_id,
            TransformPod::from_glam(world_pos[i], world_rot[i]),
            local_scale[i].to_array(),
        ));
    }

    out
}

/// Compute realistic 3D world-space `TransformPod`s for all 22 canonical bones
/// from the actor's root transform and quantized `SkeletonMetrics` in `z_up_rh`
/// (`-Y` forward, `+X` left, `-X` right, `+Z` up).
pub fn default_biped_bones(root: TransformPod, skel: SkeletonMetrics) -> Vec<(u16, TransformPod)> {
    let rp = root.position_vec3();
    let root_pos = if rp.is_finite() { rp } else { Vec3::ZERO };
    let root_rot = root.rotation_quat();

    default_biped_rest_positions(skel)
        .into_iter()
        .map(|(id, local_pos)| {
            let world_pos = root_pos + root_rot * local_pos;
            (id, TransformPod::from_glam(world_pos, root_rot))
        })
        .collect()
}
