use std::collections::BTreeMap;

use backlot_bridge::RAGE9_BIPED_V1_BONES;
use serde::{Deserialize, Serialize};

use crate::{cr_skeleton::CrSkeletonPoseView, dumpers::SkeletonRigDump};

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
    /// Identity map where engine IDs match canonical `rage9_biped_v1` (GTA V RAGE 7 baseline).
    pub fn gta5_canonical() -> Self {
        let mut canonical_to_engine = BTreeMap::new();
        let mut engine_to_canonical = BTreeMap::new();
        for &(_, id) in RAGE9_BIPED_V1_BONES {
            canonical_to_engine.insert(id, id);
            engine_to_canonical.insert(id, id);
        }
        Self {
            canonical_to_engine,
            engine_to_canonical,
        }
    }

    /// Exact RDR2 (RAGE 8) bone-ID mapping verified from `ScriptHookRDR2DotNet` `Bone.cs`.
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
        Self::from_pairs(PAIRS)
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
    /// `crSkeletonData` rig against `RAGE9_BIPED_V1_BONES`.
    pub fn from_rig_dump(dump: &SkeletonRigDump) -> Self {
        let mut canonical_by_norm = BTreeMap::new();
        for &(canon_name, canon_id) in RAGE9_BIPED_V1_BONES {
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
