use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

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

// --- Prop Hand Sockets (`PH_*_Hand`) ---
pub const PH_L_HAND: u16 = 60309;
pub const PH_R_HAND: u16 = 28422;

// --- Left Hand Finger Phalanges (19 bones: 3 thumb + 4×4 fingers) ---
pub const SKEL_L_FINGER00: u16 = 26610;
pub const SKEL_L_FINGER01: u16 = 4089;
pub const SKEL_L_FINGER02: u16 = 4090;
pub const SKEL_L_FINGER10: u16 = 26611;
pub const SKEL_L_FINGER11: u16 = 4169;
pub const SKEL_L_FINGER12: u16 = 4170;
pub const SKEL_L_FINGER13: u16 = 4171;
pub const SKEL_L_FINGER20: u16 = 26612;
pub const SKEL_L_FINGER21: u16 = 4185;
pub const SKEL_L_FINGER22: u16 = 4186;
pub const SKEL_L_FINGER23: u16 = 4187;
pub const SKEL_L_FINGER30: u16 = 26613;
pub const SKEL_L_FINGER31: u16 = 4137;
pub const SKEL_L_FINGER32: u16 = 4138;
pub const SKEL_L_FINGER33: u16 = 4139;
pub const SKEL_L_FINGER40: u16 = 26614;
pub const SKEL_L_FINGER41: u16 = 4153;
pub const SKEL_L_FINGER42: u16 = 4154;
pub const SKEL_L_FINGER43: u16 = 4155;

// --- Right Hand Finger Phalanges (19 bones: 3 thumb + 4×4 fingers) ---
pub const SKEL_R_FINGER00: u16 = 58866;
pub const SKEL_R_FINGER01: u16 = 64016;
pub const SKEL_R_FINGER02: u16 = 64017;
pub const SKEL_R_FINGER10: u16 = 58867;
pub const SKEL_R_FINGER11: u16 = 64096;
pub const SKEL_R_FINGER12: u16 = 64097;
pub const SKEL_R_FINGER13: u16 = 64098;
pub const SKEL_R_FINGER20: u16 = 58868;
pub const SKEL_R_FINGER21: u16 = 64112;
pub const SKEL_R_FINGER22: u16 = 64113;
pub const SKEL_R_FINGER23: u16 = 64114;
pub const SKEL_R_FINGER30: u16 = 58869;
pub const SKEL_R_FINGER31: u16 = 64064;
pub const SKEL_R_FINGER32: u16 = 64065;
pub const SKEL_R_FINGER33: u16 = 64066;
pub const SKEL_R_FINGER40: u16 = 58870;
pub const SKEL_R_FINGER41: u16 = 64080;
pub const SKEL_R_FINGER42: u16 = 64081;
pub const SKEL_R_FINGER43: u16 = 64082;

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

/// Canonical prop-hand attachment sockets (`PH_L_Hand`, `PH_R_Hand`).
pub const RAGE9_BIPED_V1_PROP_SOCKETS: &[(&str, u16)] = &[
    ("PH_L_Hand", PH_L_HAND),
    ("PH_R_Hand", PH_R_HAND),
];

/// All 38 canonical finger phalanx bones (`SKEL_{L,R}_Finger00..43`).
pub const RAGE9_BIPED_V1_FINGER_BONES: &[(&str, u16)] = &[
    ("SKEL_L_Finger00", SKEL_L_FINGER00),
    ("SKEL_L_Finger01", SKEL_L_FINGER01),
    ("SKEL_L_Finger02", SKEL_L_FINGER02),
    ("SKEL_L_Finger10", SKEL_L_FINGER10),
    ("SKEL_L_Finger11", SKEL_L_FINGER11),
    ("SKEL_L_Finger12", SKEL_L_FINGER12),
    ("SKEL_L_Finger13", SKEL_L_FINGER13),
    ("SKEL_L_Finger20", SKEL_L_FINGER20),
    ("SKEL_L_Finger21", SKEL_L_FINGER21),
    ("SKEL_L_Finger22", SKEL_L_FINGER22),
    ("SKEL_L_Finger23", SKEL_L_FINGER23),
    ("SKEL_L_Finger30", SKEL_L_FINGER30),
    ("SKEL_L_Finger31", SKEL_L_FINGER31),
    ("SKEL_L_Finger32", SKEL_L_FINGER32),
    ("SKEL_L_Finger33", SKEL_L_FINGER33),
    ("SKEL_L_Finger40", SKEL_L_FINGER40),
    ("SKEL_L_Finger41", SKEL_L_FINGER41),
    ("SKEL_L_Finger42", SKEL_L_FINGER42),
    ("SKEL_L_Finger43", SKEL_L_FINGER43),
    ("SKEL_R_Finger00", SKEL_R_FINGER00),
    ("SKEL_R_Finger01", SKEL_R_FINGER01),
    ("SKEL_R_Finger02", SKEL_R_FINGER02),
    ("SKEL_R_Finger10", SKEL_R_FINGER10),
    ("SKEL_R_Finger11", SKEL_R_FINGER11),
    ("SKEL_R_Finger12", SKEL_R_FINGER12),
    ("SKEL_R_Finger13", SKEL_R_FINGER13),
    ("SKEL_R_Finger20", SKEL_R_FINGER20),
    ("SKEL_R_Finger21", SKEL_R_FINGER21),
    ("SKEL_R_Finger22", SKEL_R_FINGER22),
    ("SKEL_R_Finger23", SKEL_R_FINGER23),
    ("SKEL_R_Finger30", SKEL_R_FINGER30),
    ("SKEL_R_Finger31", SKEL_R_FINGER31),
    ("SKEL_R_Finger32", SKEL_R_FINGER32),
    ("SKEL_R_Finger33", SKEL_R_FINGER33),
    ("SKEL_R_Finger40", SKEL_R_FINGER40),
    ("SKEL_R_Finger41", SKEL_R_FINGER41),
    ("SKEL_R_Finger42", SKEL_R_FINGER42),
    ("SKEL_R_Finger43", SKEL_R_FINGER43),
];

/// Full 62-bone extended registry (22 core + 2 `PH_*_Hand` sockets + 38 finger phalanges).
pub const RAGE9_BIPED_V1_EXTENDED_BONES: &[(&str, u16)] = &[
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
    ("PH_L_Hand", PH_L_HAND),
    ("PH_R_Hand", PH_R_HAND),
    ("SKEL_L_Finger00", SKEL_L_FINGER00),
    ("SKEL_L_Finger01", SKEL_L_FINGER01),
    ("SKEL_L_Finger02", SKEL_L_FINGER02),
    ("SKEL_L_Finger10", SKEL_L_FINGER10),
    ("SKEL_L_Finger11", SKEL_L_FINGER11),
    ("SKEL_L_Finger12", SKEL_L_FINGER12),
    ("SKEL_L_Finger13", SKEL_L_FINGER13),
    ("SKEL_L_Finger20", SKEL_L_FINGER20),
    ("SKEL_L_Finger21", SKEL_L_FINGER21),
    ("SKEL_L_Finger22", SKEL_L_FINGER22),
    ("SKEL_L_Finger23", SKEL_L_FINGER23),
    ("SKEL_L_Finger30", SKEL_L_FINGER30),
    ("SKEL_L_Finger31", SKEL_L_FINGER31),
    ("SKEL_L_Finger32", SKEL_L_FINGER32),
    ("SKEL_L_Finger33", SKEL_L_FINGER33),
    ("SKEL_L_Finger40", SKEL_L_FINGER40),
    ("SKEL_L_Finger41", SKEL_L_FINGER41),
    ("SKEL_L_Finger42", SKEL_L_FINGER42),
    ("SKEL_L_Finger43", SKEL_L_FINGER43),
    ("SKEL_R_Finger00", SKEL_R_FINGER00),
    ("SKEL_R_Finger01", SKEL_R_FINGER01),
    ("SKEL_R_Finger02", SKEL_R_FINGER02),
    ("SKEL_R_Finger10", SKEL_R_FINGER10),
    ("SKEL_R_Finger11", SKEL_R_FINGER11),
    ("SKEL_R_Finger12", SKEL_R_FINGER12),
    ("SKEL_R_Finger13", SKEL_R_FINGER13),
    ("SKEL_R_Finger20", SKEL_R_FINGER20),
    ("SKEL_R_Finger21", SKEL_R_FINGER21),
    ("SKEL_R_Finger22", SKEL_R_FINGER22),
    ("SKEL_R_Finger23", SKEL_R_FINGER23),
    ("SKEL_R_Finger30", SKEL_R_FINGER30),
    ("SKEL_R_Finger31", SKEL_R_FINGER31),
    ("SKEL_R_Finger32", SKEL_R_FINGER32),
    ("SKEL_R_Finger33", SKEL_R_FINGER33),
    ("SKEL_R_Finger40", SKEL_R_FINGER40),
    ("SKEL_R_Finger41", SKEL_R_FINGER41),
    ("SKEL_R_Finger42", SKEL_R_FINGER42),
    ("SKEL_R_Finger43", SKEL_R_FINGER43),
];

/// Look up any canonical `rage9_biped_v1` bone, `PH_*_Hand` socket, or finger phalanx ID by name.
pub fn bone_name_to_id(name: &str) -> Option<u16> {
    RAGE9_BIPED_V1_EXTENDED_BONES
        .iter()
        .find_map(|&(bone_name, id)| (bone_name == name).then_some(id))
}

/// Look up any canonical `rage9_biped_v1` bone, `PH_*_Hand` socket, or finger phalanx name by `u16` ID.
pub fn bone_id_to_name(id: u16) -> Option<&'static str> {
    RAGE9_BIPED_V1_EXTENDED_BONES
        .iter()
        .find_map(|&(bone_name, bone_id)| (bone_id == id).then_some(bone_name))
}

/// Resolve any skeleton bone name to a deterministic `u16` bone ID.
///
/// Returns the canonical `rage9_biped_v1` (core, `PH_*_Hand`, or finger) ID when matched;
/// otherwise computes the exact same folded 64-bit FNV-1a ID (skipping `0` and all 62 canonical IDs)
/// as `tools/blender/backlot_export.py::resolve_bclip_bone_id`.
pub fn resolve_bone_id(name: &str) -> u16 {
    if let Some(canonical) = bone_name_to_id(name) {
        return canonical;
    }
    let h = crate::types::hash_canonical_str(name);
    let mut cand = (((h >> 48) ^ (h >> 32) ^ (h >> 16) ^ h) & 0xFFFF) as u16;
    for _ in 0..=u16::MAX {
        if cand != 0 && !is_canonical_extended_bone(cand) {
            return cand;
        }
        cand = cand.wrapping_add(1);
    }
    cand
}

/// Returns `true` if `bone_id` is one of the 2 canonical `PH_{L,R}_Hand` prop sockets.
pub const fn is_canonical_prop_socket(bone_id: u16) -> bool {
    matches!(bone_id, PH_L_HAND | PH_R_HAND)
}

/// Returns `true` if `bone_id` is one of the 38 canonical `SKEL_{L,R}_Finger*` phalanx bones.
pub const fn is_canonical_finger_bone(bone_id: u16) -> bool {
    matches!(
        bone_id,
        SKEL_L_FINGER00
            | SKEL_L_FINGER01
            | SKEL_L_FINGER02
            | SKEL_L_FINGER10
            | SKEL_L_FINGER11
            | SKEL_L_FINGER12
            | SKEL_L_FINGER13
            | SKEL_L_FINGER20
            | SKEL_L_FINGER21
            | SKEL_L_FINGER22
            | SKEL_L_FINGER23
            | SKEL_L_FINGER30
            | SKEL_L_FINGER31
            | SKEL_L_FINGER32
            | SKEL_L_FINGER33
            | SKEL_L_FINGER40
            | SKEL_L_FINGER41
            | SKEL_L_FINGER42
            | SKEL_L_FINGER43
            | SKEL_R_FINGER00
            | SKEL_R_FINGER01
            | SKEL_R_FINGER02
            | SKEL_R_FINGER10
            | SKEL_R_FINGER11
            | SKEL_R_FINGER12
            | SKEL_R_FINGER13
            | SKEL_R_FINGER20
            | SKEL_R_FINGER21
            | SKEL_R_FINGER22
            | SKEL_R_FINGER23
            | SKEL_R_FINGER30
            | SKEL_R_FINGER31
            | SKEL_R_FINGER32
            | SKEL_R_FINGER33
            | SKEL_R_FINGER40
            | SKEL_R_FINGER41
            | SKEL_R_FINGER42
            | SKEL_R_FINGER43
    )
}

/// Returns `true` if `bone_id` is in the 62-bone extended registry (core + prop sockets + fingers).
pub const fn is_canonical_extended_bone(bone_id: u16) -> bool {
    is_canonical_biped_bone(bone_id)
        || is_canonical_prop_socket(bone_id)
        || is_canonical_finger_bone(bone_id)
}

/// Return the canonical parent bone ID across all 62 extended `rage9_biped_v1` bones.
pub const fn extended_bone_parent_id(bone_id: u16) -> Option<u16> {
    if let Some(p) = bone_parent_id(bone_id) {
        return Some(p);
    }
    match bone_id {
        PH_L_HAND => Some(SKEL_L_HAND),
        PH_R_HAND => Some(SKEL_R_HAND),
        SKEL_L_FINGER00 | SKEL_L_FINGER10 | SKEL_L_FINGER20 | SKEL_L_FINGER30 | SKEL_L_FINGER40 => {
            Some(SKEL_L_HAND)
        }
        SKEL_L_FINGER01 => Some(SKEL_L_FINGER00),
        SKEL_L_FINGER02 => Some(SKEL_L_FINGER01),
        SKEL_L_FINGER11 => Some(SKEL_L_FINGER10),
        SKEL_L_FINGER12 => Some(SKEL_L_FINGER11),
        SKEL_L_FINGER13 => Some(SKEL_L_FINGER12),
        SKEL_L_FINGER21 => Some(SKEL_L_FINGER20),
        SKEL_L_FINGER22 => Some(SKEL_L_FINGER21),
        SKEL_L_FINGER23 => Some(SKEL_L_FINGER22),
        SKEL_L_FINGER31 => Some(SKEL_L_FINGER30),
        SKEL_L_FINGER32 => Some(SKEL_L_FINGER31),
        SKEL_L_FINGER33 => Some(SKEL_L_FINGER32),
        SKEL_L_FINGER41 => Some(SKEL_L_FINGER40),
        SKEL_L_FINGER42 => Some(SKEL_L_FINGER41),
        SKEL_L_FINGER43 => Some(SKEL_L_FINGER42),
        SKEL_R_FINGER00 | SKEL_R_FINGER10 | SKEL_R_FINGER20 | SKEL_R_FINGER30 | SKEL_R_FINGER40 => {
            Some(SKEL_R_HAND)
        }
        SKEL_R_FINGER01 => Some(SKEL_R_FINGER00),
        SKEL_R_FINGER02 => Some(SKEL_R_FINGER01),
        SKEL_R_FINGER11 => Some(SKEL_R_FINGER10),
        SKEL_R_FINGER12 => Some(SKEL_R_FINGER11),
        SKEL_R_FINGER13 => Some(SKEL_R_FINGER12),
        SKEL_R_FINGER21 => Some(SKEL_R_FINGER20),
        SKEL_R_FINGER22 => Some(SKEL_R_FINGER21),
        SKEL_R_FINGER23 => Some(SKEL_R_FINGER22),
        SKEL_R_FINGER31 => Some(SKEL_R_FINGER30),
        SKEL_R_FINGER32 => Some(SKEL_R_FINGER31),
        SKEL_R_FINGER33 => Some(SKEL_R_FINGER32),
        SKEL_R_FINGER41 => Some(SKEL_R_FINGER40),
        SKEL_R_FINGER42 => Some(SKEL_R_FINGER41),
        SKEL_R_FINGER43 => Some(SKEL_R_FINGER42),
        _ => None,
    }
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

/// Canonical RAGE 7/8/9 and Backlot facial bone names (`FACIAL_*`, `FB_*`, `FACE_*`, `@role:face.*`)
/// recognized as animation bones (descendants of `SKEL_Head`, not cloth/hair helpers).
pub const KNOWN_FACIAL_BONE_NAMES: &[&str] = &[
    "FACIAL_jaw",
    "FACIAL_lipUpper",
    "FACIAL_lipLower",
    "FACIAL_lipCornerL",
    "FACIAL_lipCornerR",
    "FACIAL_cheekL",
    "FACIAL_cheekR",
    "FACIAL_throatBulge",
    "FACIAL_noseTip",
    "FACIAL_tongue",
    "FACIAL_tongueA",
    "FACIAL_tongueB",
    "FACIAL_tongueC",
    "FACIAL_tongueD",
    "FACIAL_C_Jaw",
    "FACIAL_C_LipUpper",
    "FACIAL_C_LipLower",
    "FACIAL_C_UpperLip",
    "FACIAL_C_LowerLip",
    "FACIAL_L_LipCorner",
    "FACIAL_R_LipCorner",
    "FACIAL_L_LipUpper",
    "FACIAL_R_LipUpper",
    "FACIAL_L_LipLower",
    "FACIAL_R_LipLower",
    "FACIAL_L_CheekLower",
    "FACIAL_R_CheekLower",
    "FACIAL_L_CheekInner",
    "FACIAL_R_CheekInner",
    "FACIAL_L_CheekOuter",
    "FACIAL_R_CheekOuter",
    "FACIAL_L_Masseter",
    "FACIAL_R_Masseter",
    "FACIAL_C_Tongue",
    "FACIAL_C_Tongue1",
    "FACIAL_C_Tongue2",
    "FACIAL_C_Tongue3",
    "FACIAL_C_Tongue4",
    "FACIAL_C_NoseTip",
    "FB_Jaw_000",
    "FB_Jaw",
    "FB_UpperLip_000",
    "FB_LowerLip_000",
    "FB_L_Lip_Corner_000",
    "FB_R_Lip_Corner_000",
    "FB_Tongue_000",
    "FB_Tongue_001",
    "FB_Tongue_002",
    "FB_Tongue_003",
    "FB_Tongue",
    "FB_NoseTip_000",
    "FB_L_Cheek_000",
    "FB_R_Cheek_000",
    "FB_L_Masseter_000",
    "FB_R_Masseter_000",
    "FACE_Jaw",
    "FACE_Tongue",
    "@role:face.jaw",
    "@role:face.lip_upper",
    "@role:face.lip_upper_l",
    "@role:face.lip_upper_r",
    "@role:face.lip_lower",
    "@role:face.lip_lower_l",
    "@role:face.lip_lower_r",
    "@role:face.lip_corner_l",
    "@role:face.lip_corner_r",
    "@role:face.cheek_l",
    "@role:face.cheek_r",
    "@role:face.cheek_lower_l",
    "@role:face.cheek_lower_r",
    "@role:face.cheek_inner_l",
    "@role:face.cheek_inner_r",
    "@role:face.cheek_outer_l",
    "@role:face.cheek_outer_r",
    "@role:face.masseter_l",
    "@role:face.masseter_r",
    "@role:face.tongue",
    "@role:face.tongue_2",
    "@role:face.tongue_3",
    "@role:face.tongue_4",
    "@role:face.nose_tip",
];

/// Returns `true` if `bone_name` targets a facial animation bone (`@role:face.*`, `FB_*`,
/// `FACIAL_*`, `FACE_*`).
#[inline]
pub fn is_facial_bone_name(bone_name: &str) -> bool {
    let trimmed = bone_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.len() >= 11 && trimmed[..11].eq_ignore_ascii_case("@role:face.") {
        return true;
    }
    let upper = trimmed.to_ascii_uppercase();
    upper.starts_with("FB_") || upper.starts_with("FACIAL_") || upper.starts_with("FACE_")
}

/// Returns `true` if `bone_id` matches the deterministic folded FNV-1a ID of any known facial
/// animation bone in [`KNOWN_FACIAL_BONE_NAMES`].
pub fn is_known_facial_bone_id(bone_id: u16) -> bool {
    static IDS: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    let table = IDS.get_or_init(|| {
        let mut ids: Vec<u16> = KNOWN_FACIAL_BONE_NAMES
            .iter()
            .map(|name| resolve_bone_id(name))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    });
    table.binary_search(&bone_id).is_ok()
}

/// Returns `true` if `bone_id` is an animation bone (one of the 22 canonical biped bones,
/// 38 canonical finger phalanges, or known facial animation bones) rather than a cloth/hair/physics helper.
pub fn is_animation_bone(bone_id: u16) -> bool {
    is_canonical_biped_bone(bone_id)
        || is_canonical_finger_bone(bone_id)
        || is_known_facial_bone_id(bone_id)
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

/// Return direct child bone IDs across the 22 canonical biped bones and 38 canonical finger phalanges.
pub const fn extended_bone_children(bone_id: u16) -> &'static [u16] {
    match bone_id {
        SKEL_L_HAND => &[
            SKEL_L_FINGER00,
            SKEL_L_FINGER10,
            SKEL_L_FINGER20,
            SKEL_L_FINGER30,
            SKEL_L_FINGER40,
        ],
        SKEL_L_FINGER00 => &[SKEL_L_FINGER01],
        SKEL_L_FINGER01 => &[SKEL_L_FINGER02],
        SKEL_L_FINGER10 => &[SKEL_L_FINGER11],
        SKEL_L_FINGER11 => &[SKEL_L_FINGER12],
        SKEL_L_FINGER12 => &[SKEL_L_FINGER13],
        SKEL_L_FINGER20 => &[SKEL_L_FINGER21],
        SKEL_L_FINGER21 => &[SKEL_L_FINGER22],
        SKEL_L_FINGER22 => &[SKEL_L_FINGER23],
        SKEL_L_FINGER30 => &[SKEL_L_FINGER31],
        SKEL_L_FINGER31 => &[SKEL_L_FINGER32],
        SKEL_L_FINGER32 => &[SKEL_L_FINGER33],
        SKEL_L_FINGER40 => &[SKEL_L_FINGER41],
        SKEL_L_FINGER41 => &[SKEL_L_FINGER42],
        SKEL_L_FINGER42 => &[SKEL_L_FINGER43],
        SKEL_R_HAND => &[
            SKEL_R_FINGER00,
            SKEL_R_FINGER10,
            SKEL_R_FINGER20,
            SKEL_R_FINGER30,
            SKEL_R_FINGER40,
        ],
        SKEL_R_FINGER00 => &[SKEL_R_FINGER01],
        SKEL_R_FINGER01 => &[SKEL_R_FINGER02],
        SKEL_R_FINGER10 => &[SKEL_R_FINGER11],
        SKEL_R_FINGER11 => &[SKEL_R_FINGER12],
        SKEL_R_FINGER12 => &[SKEL_R_FINGER13],
        SKEL_R_FINGER20 => &[SKEL_R_FINGER21],
        SKEL_R_FINGER21 => &[SKEL_R_FINGER22],
        SKEL_R_FINGER22 => &[SKEL_R_FINGER23],
        SKEL_R_FINGER30 => &[SKEL_R_FINGER31],
        SKEL_R_FINGER31 => &[SKEL_R_FINGER32],
        SKEL_R_FINGER32 => &[SKEL_R_FINGER33],
        SKEL_R_FINGER40 => &[SKEL_R_FINGER41],
        SKEL_R_FINGER41 => &[SKEL_R_FINGER42],
        SKEL_R_FINGER42 => &[SKEL_R_FINGER43],
        _ => canonical_bone_children(bone_id),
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

/// Canonical rest centers in actor space, without heap allocation.
pub fn default_biped_rest_positions(skel: SkeletonMetrics) -> [(u16, Vec3); 22] {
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

/// Compute 22-bone world-space `TransformPod`s via Forward Kinematics across an ordered slice
/// of `(overrides, additive, blend_weight)` layers in a single parent-to-child FK pass.
pub fn solve_fk_world_bones_layered(
    root: TransformPod,
    skel: SkeletonMetrics,
    layers: &[(&[crate::types::BonePoseOverride], bool, f32)],
) -> Vec<(u16, TransformPod)> {
    let local_rest = default_biped_local_bones(skel);
    let mut local_pos = [Vec3::ZERO; 22];
    let mut local_rot = [Quat::IDENTITY; 22];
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
        world_pos[i] = p_pos + p_rot * local_pos[i];
        world_rot[i] = (p_rot * local_rot[i]).normalize();
        out.push((bone_id, TransformPod::from_glam(world_pos[i], world_rot[i])));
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

/// Data-driven canonical rest-pose limb alignment rule for one skeleton segment
/// (`bone_id -> child_bone_id`) in Backlot canonical `z_up_rh` (`+X` left, `-Y` forward, `+Z` up).
///
/// Replaces hardcoded humanoid bone pairs so bipeds, quadrupeds, and custom `.yft` rigs all share
/// the exact same retargeting engine across RDR2 (RAGE 8), GTA VI (RAGE 9), and Blender.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RetargetLimbSpec {
    /// Canonical bone ID of the limb segment being aligned.
    pub bone_id: u16,
    /// Direct child canonical bone ID defining this segment's bone-axis direction.
    pub child_bone_id: u16,
    /// Target canonical reference direction in `z_up_rh` (`+X` left, `-Y` forward, `+Z` up).
    pub canonical_dir: [f32; 3],
    /// When `true`, `child_bone_id` is a ground-contact end-effector (e.g., foot or hoof) whose
    /// rest orientation is already world-level and must NOT inherit parent limb rest slant.
    #[serde(default)]
    pub child_is_world_level: bool,
}

/// Data-driven skeleton retargeting profile (UE5 `IKRetargeter` / Unity `Avatar` model).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetargetRigProfile {
    pub profile_id: String,
    pub limbs: Vec<RetargetLimbSpec>,
}

impl RetargetRigProfile {
    /// Canonical Backlot `rage9_biped_v1` T-pose reference profile (`±X` horizontal arms,
    /// `-Z` vertical legs, flat-on-floor feet).
    pub fn rage9_biped_v1() -> Self {
        Self {
            profile_id: "rage9_biped_v1".into(),
            limbs: vec![
                RetargetLimbSpec {
                    bone_id: SKEL_L_UPPER_ARM,
                    child_bone_id: SKEL_L_FOREARM,
                    canonical_dir: [1.0, 0.0, 0.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_L_FOREARM,
                    child_bone_id: SKEL_L_HAND,
                    canonical_dir: [1.0, 0.0, 0.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_R_UPPER_ARM,
                    child_bone_id: SKEL_R_FOREARM,
                    canonical_dir: [-1.0, 0.0, 0.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_R_FOREARM,
                    child_bone_id: SKEL_R_HAND,
                    canonical_dir: [-1.0, 0.0, 0.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_L_THIGH,
                    child_bone_id: SKEL_L_CALF,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_L_CALF,
                    child_bone_id: SKEL_L_FOOT,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: true,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_R_THIGH,
                    child_bone_id: SKEL_R_CALF,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_R_CALF,
                    child_bone_id: SKEL_R_FOOT,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: true,
                },
            ],
        }
    }

    /// Reference quadruped standing profile (all four limbs vertical `-Z` with world-level hooves/paws).
    pub fn quadruped_v1() -> Self {
        Self {
            profile_id: "quadruped_v1".into(),
            limbs: vec![
                RetargetLimbSpec {
                    bone_id: SKEL_L_UPPER_ARM,
                    child_bone_id: SKEL_L_FOREARM,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_L_FOREARM,
                    child_bone_id: SKEL_L_HAND,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: true,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_R_UPPER_ARM,
                    child_bone_id: SKEL_R_FOREARM,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_R_FOREARM,
                    child_bone_id: SKEL_R_HAND,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: true,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_L_THIGH,
                    child_bone_id: SKEL_L_CALF,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_L_CALF,
                    child_bone_id: SKEL_L_FOOT,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: true,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_R_THIGH,
                    child_bone_id: SKEL_R_CALF,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: false,
                },
                RetargetLimbSpec {
                    bone_id: SKEL_R_CALF,
                    child_bone_id: SKEL_R_FOOT,
                    canonical_dir: [0.0, 0.0, -1.0],
                    child_is_world_level: true,
                },
            ],
        }
    }
}

/// Retarget Canonical T-Pose `.bclip` bone overrides (`BclipFlags::TPOSE_REFERENCE`, where arms
/// extend along `±X`) onto [`default_biped_local_bones`] (whose standing-idle rest arms hang
/// downward near `-Z`).
///
/// Uses the exact telescoping rest-basis transform `q_native = R_parent * q_tpose * R_self^-1`,
/// where `R_self` is derived directly from `default_biped_local_bones` arm bone offsets (zero
/// magic constants). Leaf hand bones use `R_self = IDENTITY` so canonical hand sockets (e.g.
/// handheld props) evaluate at their exact Blender world positions and orientations.
pub fn retarget_tpose_overrides_to_default_biped(
    skel: SkeletonMetrics,
    overrides: &mut [crate::types::BonePoseOverride],
) {
    let local_rest = default_biped_local_bones(skel);
    let find_dir = |bone_id: u16| -> Vec3 {
        local_rest
            .iter()
            .find_map(|&(id, tf)| {
                (id == bone_id).then(|| tf.position_vec3().normalize_or(Vec3::NEG_Z))
            })
            .unwrap_or(Vec3::NEG_Z)
    };

    let r_l_uarm = Quat::from_rotation_arc(Vec3::X, find_dir(SKEL_L_FOREARM));
    let r_l_farm = Quat::from_rotation_arc(Vec3::X, find_dir(SKEL_L_HAND));
    let r_r_uarm = Quat::from_rotation_arc(Vec3::NEG_X, find_dir(SKEL_R_FOREARM));
    let r_r_farm = Quat::from_rotation_arc(Vec3::NEG_X, find_dir(SKEL_R_HAND));

    for ov in overrides.iter_mut() {
        let (r_parent, r_self) = match ov.bone_id {
            SKEL_L_UPPER_ARM => (Quat::IDENTITY, r_l_uarm),
            SKEL_L_FOREARM => (r_l_uarm, r_l_farm),
            SKEL_L_HAND => (r_l_farm, Quat::IDENTITY),
            SKEL_R_UPPER_ARM => (Quat::IDENTITY, r_r_uarm),
            SKEL_R_FOREARM => (r_r_uarm, r_r_farm),
            SKEL_R_HAND => (r_r_farm, Quat::IDENTITY),
            _ => continue,
        };
        let q_tpose = ov
            .local_rotation
            .map(Quat::from_array)
            .filter(|q| q.is_finite() && q.length_squared() > 1e-12)
            .map(Quat::normalize)
            .unwrap_or(Quat::IDENTITY);
        let q_native = (r_parent * q_tpose * r_self.inverse()).normalize();
        ov.local_rotation = Some(q_native.to_array());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn extended_62_bone_registry_is_unique_and_roundtrips() {
        assert_eq!(RAGE9_BIPED_V1_BONES.len(), 22);
        assert_eq!(RAGE9_BIPED_V1_PROP_SOCKETS.len(), 2);
        assert_eq!(RAGE9_BIPED_V1_FINGER_BONES.len(), 38);
        assert_eq!(RAGE9_BIPED_V1_EXTENDED_BONES.len(), 62);

        let mut seen_ids = BTreeSet::new();
        let mut seen_names = BTreeSet::new();
        for &(name, id) in RAGE9_BIPED_V1_EXTENDED_BONES {
            assert!(seen_names.insert(name), "duplicate bone name `{name}`");
            assert!(seen_ids.insert(id), "duplicate bone id `{id}` for `{name}`");
            if name != "SKEL_ROOT" {
                assert_ne!(id, 0, "non-root bone `{name}` must not use id 0");
            }
            assert_eq!(bone_name_to_id(name), Some(id));
            assert_eq!(bone_id_to_name(id), Some(name));
            assert_eq!(resolve_bone_id(name), id);
            assert!(is_canonical_extended_bone(id));
            if id != SKEL_ROOT {
                assert!(
                    extended_bone_parent_id(id).is_some(),
                    "missing parent for `{name}`"
                );
            }
        }
        assert!(is_canonical_prop_socket(PH_R_HAND));
        assert!(is_canonical_prop_socket(PH_L_HAND));
        assert!(is_canonical_finger_bone(SKEL_R_FINGER12));
        assert!(!is_canonical_finger_bone(SKEL_R_HAND));
    }
}
