use std::collections::BTreeMap;

use backlot_bridge::{
    RAGE9_BIPED_V1_EXTENDED_BONES, RAGE9_BIPED_V1_FINGER_BONES, RAGE9_BIPED_V1_PROP_SOCKETS,
};
use serde::{Deserialize, Serialize};

use crate::{cr_skeleton::CrSkeletonPoseView, dumpers::SkeletonRigDump};

/// Number of non-core extended canonical bones (`PH_{L,R}_Hand` + 38 finger phalanges).
pub const RDR2_RAGE8_EXTENDED_PAIR_COUNT: usize = 40;

/// Compile-time `(canonical_id, rdr2_rage8_tag)` pairs for both `PH_{L,R}_Hand` prop sockets and
/// all 38 `SKEL_{L,R}_Finger*` phalanges, hashed via [`rdr2_convert_bone_name_to_id`].
pub const RDR2_RAGE8_EXTENDED_PAIRS: [(u16, u16); RDR2_RAGE8_EXTENDED_PAIR_COUNT] = {
    let mut out = [(0u16, 0u16); RDR2_RAGE8_EXTENDED_PAIR_COUNT];
    let mut n = 0usize;
    let mut i = 0usize;
    while i < RAGE9_BIPED_V1_PROP_SOCKETS.len() {
        let (name, id) = RAGE9_BIPED_V1_PROP_SOCKETS[i];
        out[n] = (id, rdr2_convert_bone_name_to_id(name));
        n += 1;
        i += 1;
    }
    let mut j = 0usize;
    while j < RAGE9_BIPED_V1_FINGER_BONES.len() {
        let (name, id) = RAGE9_BIPED_V1_FINGER_BONES[j];
        out[n] = (id, rdr2_convert_bone_name_to_id(name));
        n += 1;
        j += 1;
    }
    assert!(n == RDR2_RAGE8_EXTENDED_PAIR_COUNT);
    out
};

/// Canonical Backlot `rage9_biped_v1` bone tag ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CanonicalBoneId(pub u16);

/// Native engine bone tag ID (differs between GTA V RAGE 7, RDR2 RAGE 8, and GTA VI RAGE 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EngineBoneId(pub u16);

/// Array index (`0..bone_count-1`) inside an instance's `crSkeleton` buffer (`ATTACH_ENTITY_TO_ENTITY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SkeletonBoneIndex(pub i32);

/// Bidirectional bone-ID translator between canonical Backlot bone IDs and target-engine IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoneIdMap {
    canonical_to_engine: BTreeMap<u16, u16>,
    engine_to_canonical: BTreeMap<u16, u16>,
}

impl Default for BoneIdMap {
    fn default() -> Self {
        Self::gta5_canonical()
    }
}

impl BoneIdMap {
    /// Identity map where engine IDs match canonical `rage9_biped_v1` (GTA V RAGE 7 baseline)
    /// across all 62 extended canonical bones (22 core + 2 `PH_*_Hand` + 38 finger phalanges).
    pub fn gta5_canonical() -> Self {
        let mut canonical_to_engine = BTreeMap::new();
        let mut engine_to_canonical = BTreeMap::new();
        for &(_, id) in RAGE9_BIPED_V1_EXTENDED_BONES {
            canonical_to_engine.insert(id, id);
            engine_to_canonical.insert(id, id);
        }
        Self {
            canonical_to_engine,
            engine_to_canonical,
        }
    }

    /// Exact RDR2 (RAGE 8) bone-ID mapping verified from `ScriptHookRDR2DotNet` `Bone.cs` for
    /// the 22 core bones, plus all 2 `PH_{L,R}_Hand` prop sockets and 38 `SKEL_{L,R}_Finger*`
    /// phalanges computed at compile time via [`rdr2_convert_bone_name_to_id`].
    pub fn rdr2_rage8() -> Self {
        const PAIRS: &[(u16, u16)] = &[
            (backlot_bridge::bones::SKEL_ROOT, 0),
            (backlot_bridge::bones::SKEL_PELVIS, 56200),
            (backlot_bridge::bones::SKEL_SPINE0, 14410),
            (backlot_bridge::bones::SKEL_SPINE1, 14411),
            (backlot_bridge::bones::SKEL_SPINE2, 14412),
            (backlot_bridge::bones::SKEL_SPINE3, 14413),
            (backlot_bridge::bones::SKEL_NECK_1, 14284),
            (backlot_bridge::bones::SKEL_HEAD, 21030),
            (backlot_bridge::bones::SKEL_L_CLAVICLE, 30226),
            (backlot_bridge::bones::SKEL_L_UPPER_ARM, 37873),
            (backlot_bridge::bones::SKEL_L_FOREARM, 53675),
            (backlot_bridge::bones::SKEL_L_HAND, 34606),
            (backlot_bridge::bones::SKEL_R_CLAVICLE, 54802),
            (backlot_bridge::bones::SKEL_R_UPPER_ARM, 46065),
            (backlot_bridge::bones::SKEL_R_FOREARM, 54187),
            (backlot_bridge::bones::SKEL_R_HAND, 22798),
            (backlot_bridge::bones::SKEL_L_THIGH, 65478),
            (backlot_bridge::bones::SKEL_L_CALF, 55120),
            (backlot_bridge::bones::SKEL_L_FOOT, 45454),
            (backlot_bridge::bones::SKEL_R_THIGH, 6884),
            (backlot_bridge::bones::SKEL_R_CALF, 43312),
            (backlot_bridge::bones::SKEL_R_FOOT, 33646),
        ];
        let mut map = Self::from_pairs(PAIRS);
        for &(canon, eng) in RDR2_RAGE8_EXTENDED_PAIRS.iter() {
            map.canonical_to_engine.insert(canon, eng);
            map.engine_to_canonical.insert(eng, canon);
        }
        map
    }

    /// Construct a `BoneIdMap` from explicit `(canonical_id, engine_id)` pairs.
    pub fn from_pairs(pairs: &[(u16, u16)]) -> Self {
        let mut canonical_to_engine = BTreeMap::new();
        let mut engine_to_canonical = BTreeMap::new();
        for &(canon, eng) in pairs {
            canonical_to_engine.insert(canon, eng);
            engine_to_canonical.insert(eng, canon);
        }
        Self {
            canonical_to_engine,
            engine_to_canonical,
        }
    }

    /// Auto-build a `BoneIdMap` on Day 1 by matching normalized bone names from a dumped
    /// `crSkeletonData` rig against all 62 `RAGE9_BIPED_V1_EXTENDED_BONES` (22 core bones,
    /// `PH_{L,R}_Hand` prop sockets, and 38 finger phalanges).
    pub fn from_rig_dump(dump: &SkeletonRigDump) -> Self {
        let mut canonical_by_norm = BTreeMap::new();
        for &(canon_name, canon_id) in RAGE9_BIPED_V1_EXTENDED_BONES {
            canonical_by_norm.insert(normalize_bone_name(canon_name), canon_id);
        }
        let mut pairs = Vec::new();
        for bone in &dump.bones {
            let norm = normalize_bone_name(&bone.name);
            if let Some(&canon_id) = canonical_by_norm.get(&norm) {
                pairs.push((canon_id, bone.bone_id));
            }
        }
        Self::from_pairs(&pairs)
    }

    pub fn to_engine(&self, id: CanonicalBoneId) -> EngineBoneId {
        EngineBoneId(
            self.canonical_to_engine
                .get(&id.0)
                .copied()
                .unwrap_or(id.0),
        )
    }

    pub fn to_canonical(&self, id: EngineBoneId) -> CanonicalBoneId {
        CanonicalBoneId(
            self.engine_to_canonical
                .get(&id.0)
                .copied()
                .unwrap_or(id.0),
        )
    }

    pub fn contains_canonical(&self, canonical_id: u16) -> bool {
        self.canonical_to_engine.contains_key(&canonical_id)
    }

    pub fn mapped_count(&self) -> usize {
        self.canonical_to_engine.len()
    }

    /// Remap an engine-native [`CrSkeletonPoseView`] into canonical `rage9_biped_v1` bone IDs
    /// so `derive_skeleton_metrics_from_cr_skeleton` and `backlot-stage` solvers work identically
    /// across RDR2 (RAGE 8) and GTA VI (RAGE 9).
    pub fn remap_pose_view_to_canonical(&self, view: &CrSkeletonPoseView) -> CrSkeletonPoseView {
        let mut out = view.clone();
        for id in &mut out.bone_ids {
            *id = self.to_canonical(EngineBoneId(*id)).0;
        }
        out
    }
}

fn normalize_bone_name(name: &str) -> String {
    name.bytes()
        .filter(|&b| b != b'_')
        .map(|b| (b as char).to_ascii_lowercase())
        .collect()
}

/// Retail RDR2 (RAGE 8) `rage::crSkeletonData::ConvertBoneNameToId` (instruction-verified):
/// computes uppercase ELF-32 hash of `name` and maps `(hash % 0xFE8F) + 0x170` into a `u16` tag.
///
/// Note: `SKEL_ROOT` is stored with `m_Id == 0` in RAGE assets; all other bones (including
/// `FACIAL_*`, `SKEL_*_Finger*`, `MH_*`, `PH_*`, and custom `.yft` bones) use this exact hash.
pub const fn rdr2_convert_bone_name_to_id(name: &str) -> u16 {
    let bytes = name.as_bytes();
    let mut hash: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let mut ch = bytes[i];
        if ch >= b'a' && ch <= b'z' {
            ch -= 32;
        }
        hash = (hash << 4).wrapping_add(ch as u32);
        let hi = hash & 0xF000_0000;
        if hi != 0 {
            hash ^= hi >> 24;
        }
        hash &= !hi;
        i += 1;
    }
    ((hash % 0xFE8F) + 0x170) as u16
}

/// Auto-classify auxiliary/custom `.yft` bone names into canonical `@role:aux.*` semantic role
/// tokens so retargeted clips and secondary motion layers can target custom bones across rigs
/// without hardcoding per-mod bone names.
///
/// Core facial (`FACIAL_*`, `FB_*`) and standard skeletal bones (except `SKEL_Tail*`) return `None`
/// so facial cheeks (`FACIAL_L_Cheek`) or standard spine/pelvis bones are never misclassified.
pub fn classify_aux_semantic_role(bone_name: &str) -> Option<&'static str> {
    let trimmed = bone_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper.starts_with("FACIAL_") || upper.starts_with("FB_") {
        return None;
    }

    let is_left = upper.contains("_L_")
        || upper.starts_with("L_")
        || upper.ends_with("_L")
        || upper.contains("LEFT");
    let is_right = upper.contains("_R_")
        || upper.starts_with("R_")
        || upper.ends_with("_R")
        || upper.contains("RIGHT");

    // Cloth & hair prefixes (e.g. `CLOTH_*`, `HAIR_*`, ponytails, skirts, capes).
    if upper.starts_with("CLOTH_")
        || upper.starts_with("HAIR_")
        || upper.contains("PONYTAIL")
        || upper.contains("BRAID")
        || upper.contains("SKIRT")
        || upper.contains("COATTAIL")
        || upper.contains("CAPE")
        || upper.contains("SCARF")
    {
        return Some("@role:aux.cloth_hair");
    }

    // Tail bones (allowed even with `SKEL_Tail*` on quadrupeds / custom `.yft` rigs).
    if upper.contains("TAIL") && !upper.contains("COATTAIL") && !upper.contains("PONYTAIL") {
        return Some("@role:aux.tail");
    }

    // Wings (custom `.yft` / creature rigs).
    if upper.contains("WING") {
        return if is_left && !is_right {
            Some("@role:aux.wing_l")
        } else if is_right && !is_left {
            Some("@role:aux.wing_r")
        } else {
            Some("@role:aux.wing")
        };
    }

    // Do not misclassify core humanoid `SKEL_*` bones below this point.
    if upper.starts_with("SKEL_") {
        return None;
    }

    if upper.contains("BREAST")
        || upper.contains("CHEST")
        || upper.contains("PEC")
        || upper.contains("BUST")
        || upper.contains("BOOB")
    {
        return if is_left && !is_right {
            Some("@role:aux.chest_l")
        } else if is_right && !is_left {
            Some("@role:aux.chest_r")
        } else {
            Some("@role:aux.chest")
        };
    }

    if upper.contains("GLUTE")
        || upper.contains("BUTT")
        || upper.contains("ASS")
        || upper.contains("HIPPAD")
    {
        return if is_left && !is_right {
            Some("@role:aux.glute_l")
        } else if is_right && !is_left {
            Some("@role:aux.glute_r")
        } else {
            Some("@role:aux.glute")
        };
    }

    if upper.contains("BELLY")
        || upper.contains("ABDOMEN")
        || upper.contains("STOMACH")
        || upper.contains("GUT")
    {
        return Some("@role:aux.belly");
    }

    if upper.contains("GENITAL")
        || upper.contains("GROIN")
        || upper.contains("PHALLUS")
        || upper.contains("PENIS")
        || upper.contains("VULVA")
        || upper.contains("VAGINA")
        || upper.contains("PELVISAUX")
        || upper.contains("PELVIS_FRONT")
    {
        return Some("@role:aux.genital");
    }

    None
}

/// Auto-classify facial rig bone names (`FB_*` in RDR2 / RAGE 8, `FACIAL_*` in GTA V / GTA VI /
/// RAGE 9, or `FACE_*` on custom rigs) into cross-game `@role:face.*` semantic tokens with a
/// specificity priority (`higher wins` when multiple cheek/lip/jaw sub-bones exist).
///
/// Core skeletal (`SKEL_*`) and body auxiliary (`AUX_*`, `CLOTH_*`, etc.) bones return `None`.
pub fn classify_facial_semantic_role(bone_name: &str) -> Option<(&'static str, u8)> {
    let trimmed = bone_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    if !(upper.starts_with("FB_") || upper.starts_with("FACIAL_") || upper.starts_with("FACE_")) {
        return None;
    }

    let is_left = upper.contains("_L_")
        || upper.ends_with("_L")
        || upper.contains("LEFT");
    let is_right = upper.contains("_R_")
        || upper.ends_with("_R")
        || upper.contains("RIGHT");
    let is_center = !is_left && !is_right;

    // Jaw (`FB_Jaw_000`, `FB_Jaw`, `FACIAL_jaw`, `FACIAL_C_Jaw`, etc.)
    if upper.contains("JAW") && !upper.contains("CHIN") {
        let prio = if matches!(
            upper.as_str(),
            "FB_JAW_000" | "FB_JAW" | "FACIAL_JAW" | "FACIAL_C_JAW" | "FACE_JAW"
        ) {
            10
        } else if !upper.contains("UNDER") && !upper.contains("SUB") && !upper.contains("SIDE") {
            8
        } else {
            4
        };
        return Some(("@role:face.jaw", prio));
    }

    // Tongue (`FB_Tongue_000`, `FACIAL_tongueA`, `FACIAL_C_Tongue`, etc.)
    if upper.contains("TONGUE") {
        let prio = if matches!(
            upper.as_str(),
            "FB_TONGUE_000" | "FB_TONGUE" | "FACIAL_TONGUEA" | "FACIAL_TONGUE" | "FACIAL_C_TONGUE"
        ) {
            10
        } else {
            5
        };
        return Some(("@role:face.tongue", prio));
    }

    // Cheeks (`FACIAL_L_CheekLower`, `FB_L_CheekInner_000`, `FB_L_CheekBone_000`, etc.)
    // Prefer soft lower/inner/outer cheek flesh over bony cheekbone when both exist on a rig.
    if upper.contains("CHEEK") {
        let prio = if upper.contains("LOWER")
            || upper.contains("INNER")
            || upper.contains("OUTER")
            || upper.contains("PUFF")
        {
            10
        } else if !upper.contains("BONE") && !upper.contains("HIGH") {
            8
        } else {
            4
        };
        if is_left && !is_right {
            return Some(("@role:face.cheek_l", prio));
        }
        if is_right && !is_left {
            return Some(("@role:face.cheek_r", prio));
        }
    }

    // Lip corners (`FB_L_Lip_Corner_000`, `FACIAL_L_LipCorner`, etc.)
    if upper.contains("LIP") && (upper.contains("CORNER") || upper.contains("CRNR")) {
        let prio = if !upper.contains("SUB") && !upper.contains("IN") {
            10
        } else {
            6
        };
        if is_left && !is_right {
            return Some(("@role:face.lip_corner_l", prio));
        }
        if is_right && !is_left {
            return Some(("@role:face.lip_corner_r", prio));
        }
    }

    // Lower lip (`FB_LowerLip_000`, `FB_LowerLipRoot_000`, `FACIAL_C_LowerLip`, `FACIAL_lipLower`, etc.)
    if upper.contains("LIP")
        && (upper.contains("LOWER") || upper.contains("BOT") || upper.contains("BOTTOM"))
    {
        let prio = if is_center {
            if upper.contains("ROOT") {
                9
            } else {
                10
            }
        } else {
            3
        };
        return Some(("@role:face.lip_lower", prio));
    }

    // Upper lip (`FB_UpperLip_000`, `FB_UpperLipRoot_000`, `FACIAL_C_UpperLip`, `FACIAL_lipUpper`, etc.)
    if upper.contains("LIP") && (upper.contains("UPPER") || upper.contains("TOP")) {
        let prio = if is_center {
            if upper.contains("ROOT") {
                9
            } else {
                10
            }
        } else {
            3
        };
        return Some(("@role:face.lip_upper", prio));
    }

    // Nose tip (`FB_NoseTip_000`, `FB_Nose_000`, `FACIAL_C_NoseTip`, `FACIAL_nose`, etc.)
    if upper.contains("NOSE") && !upper.contains("BRIDGE") && !upper.contains("NOSTRIL") && is_center
    {
        let prio = if upper.contains("TIP") {
            10
        } else if matches!(
            upper.as_str(),
            "FB_NOSE_000" | "FB_NOSE" | "FACIAL_NOSE" | "FACIAL_C_NOSE" | "FACE_NOSE"
        ) {
            9
        } else {
            6
        };
        return Some(("@role:face.nose_tip", prio));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::RAGE9_BIPED_V1_BONES;

    #[test]
    fn extended_62_bone_maps_cover_core_sockets_and_all_38_fingers() {
        let gta5 = BoneIdMap::gta5_canonical();
        let rdr2 = BoneIdMap::rdr2_rage8();
        assert_eq!(gta5.mapped_count(), 62);
        assert_eq!(rdr2.mapped_count(), 62);
        assert_eq!(rdr2.engine_to_canonical.len(), 62, "RDR2 engine tags must be collision-free");
        for &(name, canon_id) in RAGE9_BIPED_V1_EXTENDED_BONES {
            assert!(gta5.contains_canonical(canon_id), "gta5 missing `{name}`");
            assert!(rdr2.contains_canonical(canon_id), "rdr2 missing `{name}`");
            assert_eq!(gta5.to_engine(CanonicalBoneId(canon_id)).0, canon_id);
            let eng = rdr2.to_engine(CanonicalBoneId(canon_id));
            assert_eq!(rdr2.to_canonical(eng).0, canon_id, "rdr2 round-trip `{name}`");
        }
        // Every PH socket & finger tag is the exact RAGE 8 `ConvertBoneNameToId` hash.
        for &(name, canon_id) in RAGE9_BIPED_V1_PROP_SOCKETS
            .iter()
            .chain(RAGE9_BIPED_V1_FINGER_BONES.iter())
        {
            assert_eq!(
                rdr2.to_engine(CanonicalBoneId(canon_id)).0,
                rdr2_convert_bone_name_to_id(name),
                "rdr2 tag for `{name}`"
            );
        }
        assert_eq!(RDR2_RAGE8_EXTENDED_PAIRS.len(), 40);

        // Name-matched rig dumps (Day-1 RAGE 9) pick up sockets & fingers with arbitrary tags.
        let dump = SkeletonRigDump {
            schema_version: 1,
            rig_name: "gta6_test".into(),
            bones: RAGE9_BIPED_V1_EXTENDED_BONES
                .iter()
                .enumerate()
                .map(|(i, &(name, _))| crate::dumpers::SkeletonBoneDump {
                    bone_id: 1000 + i as u16,
                    index: i as u16,
                    parent_index: i as i16 - 1,
                    name: name.to_ascii_uppercase(),
                })
                .collect(),
        };
        let dumped = BoneIdMap::from_rig_dump(&dump);
        assert_eq!(dumped.mapped_count(), 62);
        assert_eq!(
            dumped.to_engine(CanonicalBoneId(backlot_bridge::SKEL_R_FINGER43)).0,
            1000 + 61
        );
        assert_eq!(
            dumped.to_canonical(EngineBoneId(1000 + 23)).0,
            backlot_bridge::PH_R_HAND
        );
    }

    #[test]
    fn rdr2_convert_bone_name_to_id_matches_verified_retail_hashes() {
        assert_eq!(rdr2_convert_bone_name_to_id("SKEL_Pelvis"), 56200);
        assert_eq!(rdr2_convert_bone_name_to_id("skel_pelvis"), 56200);
        assert_eq!(rdr2_convert_bone_name_to_id("SKEL_Head"), 21030);
        assert_eq!(rdr2_convert_bone_name_to_id("SKEL_R_Calf"), 43312);
        assert_eq!(rdr2_convert_bone_name_to_id("SKEL_R_Foot"), 33646);
        assert_eq!(rdr2_convert_bone_name_to_id("SKEL_Spine0"), 14410);
        assert_eq!(rdr2_convert_bone_name_to_id("SKEL_Spine1"), 14411);
        assert_eq!(rdr2_convert_bone_name_to_id("SKEL_Spine2"), 14412);
        assert_eq!(rdr2_convert_bone_name_to_id("SKEL_Spine3"), 14413);

        // Verify consistency across all 21 non-root canonical biped bones in `BoneIdMap::rdr2_rage8()`.
        let map = BoneIdMap::rdr2_rage8();
        for &(name, canon_id) in RAGE9_BIPED_V1_BONES {
            if canon_id == backlot_bridge::bones::SKEL_ROOT {
                continue;
            }
            let expected = map.to_engine(CanonicalBoneId(canon_id)).0;
            // RDR2 names Neck_1 as `SKEL_Neck0` / `SKEL_Neck1`, while all standard names match directly.
            if name != "SKEL_Neck_1" {
                assert_eq!(
                    rdr2_convert_bone_name_to_id(name),
                    expected,
                    "hash mismatch for `{name}`"
                );
            }
        }
    }

    #[test]
    fn classify_aux_semantic_role_maps_custom_bones_without_touching_core_or_facial() {
        assert_eq!(
            classify_aux_semantic_role("AUX_L_Chest"),
            Some("@role:aux.chest_l")
        );
        assert_eq!(
            classify_aux_semantic_role("Breast_R"),
            Some("@role:aux.chest_r")
        );
        assert_eq!(
            classify_aux_semantic_role("AUX_L_Glute"),
            Some("@role:aux.glute_l")
        );
        assert_eq!(
            classify_aux_semantic_role("Glute_R"),
            Some("@role:aux.glute_r")
        );
        assert_eq!(classify_aux_semantic_role("CP_Belly"), Some("@role:aux.belly"));
        assert_eq!(
            classify_aux_semantic_role("AUX_Genital_01"),
            Some("@role:aux.genital")
        );
        assert_eq!(
            classify_aux_semantic_role("SKEL_Tail_01"),
            Some("@role:aux.tail")
        );
        assert_eq!(
            classify_aux_semantic_role("AUX_L_Wing_01"),
            Some("@role:aux.wing_l")
        );
        assert_eq!(
            classify_aux_semantic_role("CLOTH_Coat_L"),
            Some("@role:aux.cloth_hair")
        );
        assert_eq!(
            classify_aux_semantic_role("HAIR_Ponytail_02"),
            Some("@role:aux.cloth_hair")
        );

        // Core facial & skeletal bones must NEVER be misclassified as `@role:aux.*`.
        assert_eq!(classify_aux_semantic_role("FACIAL_L_Cheek"), None);
        assert_eq!(classify_aux_semantic_role("FACIAL_jaw"), None);
        assert_eq!(classify_aux_semantic_role("FB_Jaw"), None);
        assert_eq!(classify_aux_semantic_role("SKEL_Pelvis"), None);
        assert_eq!(classify_aux_semantic_role("SKEL_Spine2"), None);
        assert_eq!(classify_aux_semantic_role("SKEL_Head"), None);
    }

    #[test]
    fn classify_facial_semantic_role_maps_rdr2_fb_and_gta_facial_with_priority() {
        assert_eq!(
            classify_facial_semantic_role("FB_Jaw_000"),
            Some(("@role:face.jaw", 10))
        );
        assert_eq!(
            classify_facial_semantic_role("FACIAL_jaw"),
            Some(("@role:face.jaw", 10))
        );
        assert_eq!(
            classify_facial_semantic_role("FACIAL_C_Jaw"),
            Some(("@role:face.jaw", 10))
        );
        // Soft lower/inner cheek flesh outranks bony cheekbone, while cheekbone still maps as fallback.
        let (_, soft_prio) = classify_facial_semantic_role("FACIAL_L_CheekLower").unwrap();
        let (_, bone_prio) = classify_facial_semantic_role("FB_L_CheekBone_000").unwrap();
        assert!(soft_prio > bone_prio);
        assert_eq!(
            classify_facial_semantic_role("FB_R_CheekBone_000").map(|(r, _)| r),
            Some("@role:face.cheek_r")
        );
        assert_eq!(
            classify_facial_semantic_role("FB_LowerLip_000").map(|(r, _)| r),
            Some("@role:face.lip_lower")
        );
        assert_eq!(
            classify_facial_semantic_role("FB_UpperLip_000").map(|(r, _)| r),
            Some("@role:face.lip_upper")
        );
        assert_eq!(
            classify_facial_semantic_role("FB_L_Lip_Corner_000").map(|(r, _)| r),
            Some("@role:face.lip_corner_l")
        );
        assert_eq!(
            classify_facial_semantic_role("FACIAL_R_LipCorner").map(|(r, _)| r),
            Some("@role:face.lip_corner_r")
        );
        assert_eq!(
            classify_facial_semantic_role("FB_Tongue_000").map(|(r, _)| r),
            Some("@role:face.tongue")
        );
        // Non-facial bones are never classified as `@role:face.*`.
        assert_eq!(classify_facial_semantic_role("SKEL_Head"), None);
        assert_eq!(classify_facial_semantic_role("AUX_L_Chest"), None);
    }
}
