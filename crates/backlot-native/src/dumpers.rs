use std::{collections::BTreeSet, io, path::Path};

use backlot_bridge::{write_file_atomic, RAGE9_BIPED_V1_BONES};
use serde::{Deserialize, Serialize};

use crate::bone_map::BoneIdMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeDumpEntry {
    pub hash: u64,
    pub handler_rva: u64,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableDump {
    pub schema_version: u32,
    pub game_build: String,
    pub natives: Vec<NativeDumpEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkeletonBoneDump {
    pub bone_id: u16,
    pub index: u16,
    pub parent_index: i16,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkeletonRigDump {
    pub schema_version: u32,
    pub rig_name: String,
    pub bones: Vec<SkeletonBoneDump>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimDictDumpEntry {
    pub dict_hash: u64,
    pub dict_name: String,
    pub clip_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimDictTableDump {
    pub schema_version: u32,
    pub dicts: Vec<AnimDictDumpEntry>,
}

/// Verify which canonical `rage9_biped_v1` bone IDs are missing from a dumped runtime `crSkeletonData`.
pub fn validate_rig_dump_against_biped_v1(dump: &SkeletonRigDump) -> Vec<&'static str> {
    let present_ids: BTreeSet<u16> = dump.bones.iter().map(|b| b.bone_id).collect();
    RAGE9_BIPED_V1_BONES
        .iter()
        .filter_map(|&(name, id)| (!present_ids.contains(&id)).then_some(name))
        .collect()
}

/// Verify which canonical `rage9_biped_v1` bones are missing from `dump` after mapping engine
/// bone IDs through `map` (essential for non-GTA5 targets such as `rdr2_testbed` and `gta6`).
pub fn validate_rig_dump_with_map(dump: &SkeletonRigDump, map: &BoneIdMap) -> Vec<&'static str> {
    let present_canon: BTreeSet<u16> = dump
        .bones
        .iter()
        .map(|b| map.to_canonical(crate::bone_map::EngineBoneId(b.bone_id)).0)
        .collect();
    RAGE9_BIPED_V1_BONES
        .iter()
        .filter_map(|&(name, id)| (!present_canon.contains(&id)).then_some(name))
        .collect()
}

pub fn write_native_table_dump(path: &Path, dump: &NativeTableDump) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(dump).map_err(io::Error::other)?;
    write_file_atomic(path, &json)
}

pub fn write_skeleton_rig_dump(path: &Path, dump: &SkeletonRigDump) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(dump).map_err(io::Error::other)?;
    write_file_atomic(path, &json)
}

pub fn write_anim_dict_dump(path: &Path, dump: &AnimDictTableDump) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(dump).map_err(io::Error::other)?;
    write_file_atomic(path, &json)
}
