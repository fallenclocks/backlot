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

/// Return the canonical `(upper, mid, end)` bone IDs for a 3-bone IK limb chain.
pub const fn limb_chain_bone_ids(limb: LimbSlot) -> (u16, u16, u16) {
    match limb {
        LimbSlot::LeftHand => (SKEL_L_UPPER_ARM, SKEL_L_FOREARM, SKEL_L_HAND),
        LimbSlot::RightHand => (SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND),
        LimbSlot::LeftFoot => (SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_FOOT),
        LimbSlot::RightFoot => (SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_FOOT),
    }
}

/// Compute realistic 3D world-space `TransformPod`s for all 22 canonical bones
/// from the actor's root transform and quantized `SkeletonMetrics`.
pub fn default_biped_bones(root: TransformPod, skel: SkeletonMetrics) -> Vec<(u16, TransformPod)> {
    let root_pos = root.position_vec3();
    let root_rot = root.rotation_quat();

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

    let local_bones: [(u16, Vec3, Quat); 22] = [
        (SKEL_ROOT, Vec3::ZERO, Quat::IDENTITY),
        (SKEL_PELVIS, Vec3::new(0.0, 0.0, pelvis_z), Quat::IDENTITY),
        (
            SKEL_SPINE0,
            Vec3::new(0.0, 0.0, pelvis_z + spine_span * 0.20),
            Quat::IDENTITY,
        ),
        (
            SKEL_SPINE1,
            Vec3::new(0.0, 0.0, pelvis_z + spine_span * 0.45),
            Quat::IDENTITY,
        ),
        (
            SKEL_SPINE2,
            Vec3::new(0.0, 0.0, pelvis_z + spine_span * 0.70),
            Quat::IDENTITY,
        ),
        (SKEL_SPINE3, Vec3::new(0.0, 0.0, shoulder_z), Quat::IDENTITY),
        (
            SKEL_NECK_1,
            Vec3::new(0.0, 0.0, shoulder_z + 0.08),
            Quat::IDENTITY,
        ),
        (
            SKEL_HEAD,
            Vec3::new(0.0, 0.0, shoulder_z + 0.19),
            Quat::IDENTITY,
        ),
        (
            SKEL_L_CLAVICLE,
            Vec3::new(-clavicle_x, 0.0, shoulder_z - 0.01),
            Quat::IDENTITY,
        ),
        (
            SKEL_L_UPPER_ARM,
            Vec3::new(-shoulder_x, 0.0, shoulder_z),
            Quat::IDENTITY,
        ),
        (
            SKEL_L_FOREARM,
            Vec3::new(-shoulder_x - 0.03, 0.02, shoulder_z - upper_arm),
            Quat::IDENTITY,
        ),
        (
            SKEL_L_HAND,
            Vec3::new(-shoulder_x - 0.05, 0.05, shoulder_z - upper_arm - forearm),
            Quat::IDENTITY,
        ),
        (
            SKEL_R_CLAVICLE,
            Vec3::new(clavicle_x, 0.0, shoulder_z - 0.01),
            Quat::IDENTITY,
        ),
        (
            SKEL_R_UPPER_ARM,
            Vec3::new(shoulder_x, 0.0, shoulder_z),
            Quat::IDENTITY,
        ),
        (
            SKEL_R_FOREARM,
            Vec3::new(shoulder_x + 0.03, 0.02, shoulder_z - upper_arm),
            Quat::IDENTITY,
        ),
        (
            SKEL_R_HAND,
            Vec3::new(shoulder_x + 0.05, 0.05, shoulder_z - upper_arm - forearm),
            Quat::IDENTITY,
        ),
        (
            SKEL_L_THIGH,
            Vec3::new(-hip_x, 0.0, thigh_z),
            Quat::IDENTITY,
        ),
        (
            SKEL_L_CALF,
            Vec3::new(-hip_x, 0.01, knee_z),
            Quat::IDENTITY,
        ),
        (
            SKEL_L_FOOT,
            Vec3::new(-hip_x, 0.02, heel_z),
            Quat::IDENTITY,
        ),
        (
            SKEL_R_THIGH,
            Vec3::new(hip_x, 0.0, thigh_z),
            Quat::IDENTITY,
        ),
        (
            SKEL_R_CALF,
            Vec3::new(hip_x, 0.01, knee_z),
            Quat::IDENTITY,
        ),
        (
            SKEL_R_FOOT,
            Vec3::new(hip_x, 0.02, heel_z),
            Quat::IDENTITY,
        ),
    ];

    local_bones
        .into_iter()
        .map(|(id, local_pos, local_rot)| {
            let world_pos = root_pos + root_rot * local_pos;
            let world_rot = root_rot * local_rot;
            (id, TransformPod::from_glam(world_pos, world_rot))
        })
        .collect()
}
