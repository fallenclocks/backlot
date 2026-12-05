//! Binary skinned mesh + sparse corrective morph target contract (`.bmesh` v1)
//! and real-time orifice-driven morph weight + LBS skinning solver.
//!
//! Wire-compatible between `crates/backlot-stage/src/body_mesh.rs` and
//! `tools/blender/backlot_body_kit.py` in canonical `z_up_rh` coordinates
//! (`-Y` forward, `+Z` up, `+X` character left, meters). Contains zero engine-specific
//! bone indices, hashes, or model names.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::OnceLock;

use glam::{Mat3, Mat4, Vec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::deform_field::{
    DEFORM_REGION_ALL, DEFORM_REGION_BELLY, DEFORM_REGION_HEAD_FACE, DEFORM_REGION_KNOWN_MASK,
    DEFORM_REGION_LIMB, DEFORM_REGION_PELVIS_LOWER, DEFORM_REGION_TORSO_CHEST,
};

/// 4-byte binary magic header for `.bmesh` v1 files (`"BMES"`).
pub const BMESH_MAGIC: [u8; 4] = *b"BMES";
/// Supported `.bmesh` format version (`1`).
pub const BMESH_VERSION: u16 = 1;
/// Exact binary header size in bytes (`24`).
pub const BMESH_HEADER_BYTES: usize = 24;
/// Exact per-bone palette entry size in bytes (`u16 id + u16 pad + [f32; 16] inv_bind = 68`).
pub const BMESH_BONE_ENTRY_BYTES: usize = 68;
/// Exact per-vertex rest record size in bytes (`pos[3] + normal[3] + uv[2] + bone_ids[4] + weights[4] + region_mask + material_id + pad[3] = 64`).
pub const BMESH_VERTEX_BYTES: usize = 64;
/// Exact per-index size in bytes (`u32`).
pub const BMESH_INDEX_BYTES: usize = 4;
/// Exact per-sparse-morph-delta size in bytes (`vert_idx: u32 + dpos[3] + dnorm[3] = 28`).
pub const BMESH_MORPH_DELTA_BYTES: usize = 28;
/// Exact FNV-1a-64 trailer checksum size in bytes (`8`).
pub const BMESH_TRAILER_BYTES: usize = 8;

/// Maximum `.bmesh` payload size accepted by loader (`64 MiB`).
pub const MAX_BMESH_BYTES: usize = 64 * 1024 * 1024;
/// Maximum vertex count allowed in a `.bmesh` asset.
pub const MAX_BMESH_VERTICES: u32 = 500_000;
/// Maximum triangle index count allowed in a `.bmesh` asset.
pub const MAX_BMESH_INDICES: u32 = 3_000_000;
/// Maximum bone palette entries allowed in a `.bmesh` asset.
pub const MAX_BMESH_BONES: u16 = 512;
/// Maximum morph targets allowed in a `.bmesh` asset.
pub const MAX_BMESH_MORPHS: u16 = 256;
/// Maximum UTF-8 byte length of a morph target name.
pub const MAX_MORPH_NAME_BYTES: usize = 128;

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Compute deterministic 64-bit FNV-1a checksum matching `local_sdf::fnv1a_64` and `bclip::fnv1a_64`.
#[inline]
pub fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h = FNV1A_OFFSET_BASIS;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(FNV1A_PRIME);
    }
    h
}

/// Number of standardized semantic morph channels (`15`).
pub const MORPH_CHANNEL_COUNT: usize = 15;

/// Standardized 15 semantic corrective morph channel names driven across oral, vaginal, and anal regions.
pub const MORPH_CHANNELS: [&str; MORPH_CHANNEL_COUNT] = [
    "oral_open_jaw",
    "oral_dilate",
    "oral_lip_seal_o",
    "oral_drag_in",
    "oral_evert_out",
    "cheek_bulge_l",
    "cheek_bulge_r",
    "vaginal_dilate",
    "vaginal_labia_spread",
    "vaginal_drag_in",
    "vaginal_evert_out",
    "belly_bulge",
    "anal_dilate",
    "anal_drag_in",
    "anal_evert_out",
];

pub const MORPH_IDX_ORAL_OPEN_JAW: usize = 0;
pub const MORPH_IDX_ORAL_DILATE: usize = 1;
pub const MORPH_IDX_ORAL_LIP_SEAL_O: usize = 2;
pub const MORPH_IDX_ORAL_DRAG_IN: usize = 3;
pub const MORPH_IDX_ORAL_EVERT_OUT: usize = 4;
pub const MORPH_IDX_CHEEK_BULGE_L: usize = 5;
pub const MORPH_IDX_CHEEK_BULGE_R: usize = 6;
pub const MORPH_IDX_VAGINAL_DILATE: usize = 7;
pub const MORPH_IDX_VAGINAL_LABIA_SPREAD: usize = 8;
pub const MORPH_IDX_VAGINAL_DRAG_IN: usize = 9;
pub const MORPH_IDX_VAGINAL_EVERT_OUT: usize = 10;
pub const MORPH_IDX_BELLY_BULGE: usize = 11;
pub const MORPH_IDX_ANAL_DILATE: usize = 12;
pub const MORPH_IDX_ANAL_DRAG_IN: usize = 13;
pub const MORPH_IDX_ANAL_EVERT_OUT: usize = 14;

/// Look up the canonical index `0..15` inside [`MORPH_CHANNELS`] for a semantic morph name.
#[inline]
pub fn morph_channel_index(name: &str) -> Option<usize> {
    let trimmed = name.trim();
    MORPH_CHANNELS.iter().position(|&c| c == trimmed)
}

/// Errors returned while decoding, validating, or encoding a `.bmesh` v1 binary asset.
#[derive(Debug, Error)]
pub enum BodyMeshError {
    #[error("I/O error reading/writing .bmesh: {0}")]
    Io(#[from] io::Error),
    #[error(".bmesh buffer length {len} exceeds maximum {max} bytes")]
    Oversized { len: usize, max: usize },
    #[error(".bmesh buffer too short ({len} < {min} bytes)")]
    TooShort { len: usize, min: usize },
    #[error("invalid .bmesh magic {0:?} (expected BMES)")]
    BadMagic([u8; 4]),
    #[error("unsupported .bmesh version {0} (expected 1)")]
    UnsupportedVersion(u16),
    #[error(".bmesh FNV-1a-64 checksum mismatch: expected {expected:#018x}, got {actual:#018x}")]
    ChecksumMismatch { expected: u64, actual: u64 },
    #[error("invalid .bmesh header: {0}")]
    InvalidHeader(String),
    #[error("truncated .bmesh payload while reading {0}")]
    Truncated(&'static str),
    #[error("byte length mismatch in .bmesh ({0} trailing bytes)")]
    SizeMismatch(usize),
    #[error("invalid triangle index count {0} (must be divisible by 3)")]
    InvalidIndexCount(u32),
    #[error("triangle index {index} out of bounds for vertex_count {vertex_count}")]
    IndexOutOfBounds { index: u32, vertex_count: u32 },
    #[error("vertex {vertex_idx} slot {slot} palette index {palette_idx} >= bone_count {bone_count}")]
    PaletteIndexOutOfBounds {
        vertex_idx: usize,
        slot: usize,
        palette_idx: u16,
        bone_count: u16,
    },
    #[error("vertex {vertex_idx} material_id {material_id} >= material_count {material_count}")]
    MaterialOutOfBounds {
        vertex_idx: usize,
        material_id: u8,
        material_count: u16,
    },
    #[error("vertex {vertex_idx} bone weight sum {sum} invalid for skinned mesh")]
    InvalidWeightSum { vertex_idx: usize, sum: f32 },
    #[error("morph target {morph_idx} delta vert_idx {vert_idx} >= vertex_count {vertex_count}")]
    MorphVertexOutOfBounds {
        morph_idx: usize,
        vert_idx: u32,
        vertex_count: u32,
    },
    #[error("morph target name must not be empty")]
    EmptyMorphName,
    #[error("morph target name length {len} exceeds maximum {max} bytes")]
    MorphNameTooLong { len: usize, max: usize },
    #[error("morph target name is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),
    #[error("non-finite floating point value in .bmesh field `{0}`")]
    NonFiniteFloat(&'static str),
    #[error("negative bone weight in vertex {0}")]
    NegativeWeight(usize),
    #[error("integer overflow while computing .bmesh byte offsets")]
    IntegerOverflow,
}

/// 24-byte binary `.bmesh` v1 header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyMeshHeader {
    pub version: u16,
    pub flags: u16,
    pub vertex_count: u32,
    pub index_count: u32,
    pub bone_count: u16,
    pub morph_count: u16,
    pub material_count: u16,
    pub reserved: u16,
}

impl Default for BodyMeshHeader {
    fn default() -> Self {
        Self {
            version: BMESH_VERSION,
            flags: 0,
            vertex_count: 0,
            index_count: 0,
            bone_count: 0,
            morph_count: 0,
            material_count: 1,
            reserved: 0,
        }
    }
}

/// 68-byte bone palette entry mapping palette index -> canonical bone ID + inverse bind matrix.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BodyMeshBone {
    pub canonical_bone_id: u16,
    /// Column-major 4x4 inverse bind-pose matrix transforming mesh rest space into bone-local space.
    pub inv_bind_mat4: [f32; 16],
}

impl BodyMeshBone {
    /// Construct a palette entry from a `glam::Mat4` inverse bind matrix.
    pub fn from_mat4(canonical_bone_id: u16, inv_bind: Mat4) -> Self {
        Self {
            canonical_bone_id,
            inv_bind_mat4: inv_bind.to_cols_array(),
        }
    }

    /// Decode `inv_bind_mat4` as a column-major `glam::Mat4`.
    #[inline]
    pub fn inv_bind_glam(&self) -> Mat4 {
        Mat4::from_cols_array(&self.inv_bind_mat4)
    }
}

/// 64-byte rest vertex record inside a `.bmesh` v1 asset.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BodyMeshVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// Indices into [`BodyMeshAsset::bones`].
    pub bone_ids: [u16; 4],
    pub bone_weights: [f32; 4],
    /// `DEFORM_REGION_*` bitmask identifying the anatomical soft-tissue region.
    pub region_mask: u32,
    pub material_id: u8,
}

impl Default for BodyMeshVertex {
    fn default() -> Self {
        Self {
            pos: [0.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
            bone_ids: [0; 4],
            bone_weights: [1.0, 0.0, 0.0, 0.0],
            region_mask: DEFORM_REGION_ALL,
            material_id: 0,
        }
    }
}

/// Single 28-byte sparse corrective morph delta applied in rest space prior to skinning.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BodyMorphDelta {
    pub vert_idx: u32,
    pub dpos: [f32; 3],
    pub dnorm: [f32; 3],
}

/// Named sparse corrective morph target stored in a `.bmesh` v1 asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BodyMorphTarget {
    pub name: String,
    pub deltas: Vec<BodyMorphDelta>,
}

/// Decoded and validated `.bmesh` v1 skinned mesh + sparse morph target container.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BodyMeshAsset {
    pub header: BodyMeshHeader,
    pub bones: Vec<BodyMeshBone>,
    pub vertices: Vec<BodyMeshVertex>,
    pub indices: Vec<u32>,
    pub morphs: Vec<BodyMorphTarget>,
}

impl BodyMeshAsset {
    /// Construct a new [`BodyMeshAsset`] with synchronized header counts and validate invariants.
    pub fn new(
        bones: Vec<BodyMeshBone>,
        vertices: Vec<BodyMeshVertex>,
        indices: Vec<u32>,
        morphs: Vec<BodyMorphTarget>,
        material_count: u16,
    ) -> Result<Self, BodyMeshError> {
        let asset = Self {
            header: BodyMeshHeader {
                version: BMESH_VERSION,
                flags: 0,
                vertex_count: u32::try_from(vertices.len())
                    .map_err(|_| BodyMeshError::IntegerOverflow)?,
                index_count: u32::try_from(indices.len())
                    .map_err(|_| BodyMeshError::IntegerOverflow)?,
                bone_count: u16::try_from(bones.len())
                    .map_err(|_| BodyMeshError::IntegerOverflow)?,
                morph_count: u16::try_from(morphs.len())
                    .map_err(|_| BodyMeshError::IntegerOverflow)?,
                material_count: material_count.max(1),
                reserved: 0,
            },
            bones,
            vertices,
            indices,
            morphs,
        };
        asset.validate()?;
        Ok(asset)
    }

    /// Look up a morph target by exact semantic name.
    pub fn morph_by_name(&self, name: &str) -> Option<&BodyMorphTarget> {
        self.morphs.iter().find(|m| m.name == name)
    }

    /// Validate all structural bounds, finite floats, palette indices, triangle indices, and morph targets.
    pub fn validate(&self) -> Result<(), BodyMeshError> {
        if self.header.version != BMESH_VERSION {
            return Err(BodyMeshError::UnsupportedVersion(self.header.version));
        }
        if self.vertices.len() > MAX_BMESH_VERTICES as usize {
            return Err(BodyMeshError::InvalidHeader(format!(
                "vertex_count {} exceeds {MAX_BMESH_VERTICES}",
                self.vertices.len()
            )));
        }
        if self.indices.len() > MAX_BMESH_INDICES as usize {
            return Err(BodyMeshError::InvalidHeader(format!(
                "index_count {} exceeds {MAX_BMESH_INDICES}",
                self.indices.len()
            )));
        }
        if !self.indices.len().is_multiple_of(3) {
            return Err(BodyMeshError::InvalidIndexCount(self.indices.len() as u32));
        }
        if self.bones.len() > MAX_BMESH_BONES as usize {
            return Err(BodyMeshError::InvalidHeader(format!(
                "bone_count {} exceeds {MAX_BMESH_BONES}",
                self.bones.len()
            )));
        }
        if self.morphs.len() > MAX_BMESH_MORPHS as usize {
            return Err(BodyMeshError::InvalidHeader(format!(
                "morph_count {} exceeds {MAX_BMESH_MORPHS}",
                self.morphs.len()
            )));
        }
        if !self.vertices.is_empty() && self.header.material_count == 0 {
            return Err(BodyMeshError::InvalidHeader(
                "material_count must be >= 1 when vertices are non-empty".into(),
            ));
        }

        for bone in &self.bones {
            if !bone.inv_bind_mat4.iter().all(|v| v.is_finite()) {
                return Err(BodyMeshError::NonFiniteFloat("inv_bind_mat4"));
            }
        }

        let bone_count = self.bones.len() as u16;
        let mat_count = self.header.material_count;
        for (v_idx, v) in self.vertices.iter().enumerate() {
            if !v.pos.iter().all(|x| x.is_finite()) {
                return Err(BodyMeshError::NonFiniteFloat("vertex.pos"));
            }
            if !v.normal.iter().all(|x| x.is_finite()) {
                return Err(BodyMeshError::NonFiniteFloat("vertex.normal"));
            }
            if !v.uv.iter().all(|x| x.is_finite()) {
                return Err(BodyMeshError::NonFiniteFloat("vertex.uv"));
            }
            if !v.bone_weights.iter().all(|x| x.is_finite()) {
                return Err(BodyMeshError::NonFiniteFloat("vertex.bone_weights"));
            }
            if (v.material_id as u16) >= mat_count {
                return Err(BodyMeshError::MaterialOutOfBounds {
                    vertex_idx: v_idx,
                    material_id: v.material_id,
                    material_count: mat_count,
                });
            }
            let mut w_sum = 0.0_f32;
            for slot in 0..4 {
                let w = v.bone_weights[slot];
                if w < 0.0 {
                    return Err(BodyMeshError::NegativeWeight(v_idx));
                }
                w_sum += w;
                let pid = v.bone_ids[slot];
                if (w > 0.0 || (bone_count > 0 && pid != 0)) && pid >= bone_count {
                    return Err(BodyMeshError::PaletteIndexOutOfBounds {
                        vertex_idx: v_idx,
                        slot,
                        palette_idx: pid,
                        bone_count,
                    });
                }
            }
            if bone_count > 0 && (!w_sum.is_finite() || (w_sum - 1.0).abs() > 1e-2) {
                return Err(BodyMeshError::InvalidWeightSum {
                    vertex_idx: v_idx,
                    sum: w_sum,
                });
            }
        }

        let v_count_u32 = self.vertices.len() as u32;
        for &idx in &self.indices {
            if idx >= v_count_u32 {
                return Err(BodyMeshError::IndexOutOfBounds {
                    index: idx,
                    vertex_count: v_count_u32,
                });
            }
        }

        for (m_idx, morph) in self.morphs.iter().enumerate() {
            let name_len = morph.name.len();
            if name_len == 0 {
                return Err(BodyMeshError::EmptyMorphName);
            }
            if name_len > MAX_MORPH_NAME_BYTES {
                return Err(BodyMeshError::MorphNameTooLong {
                    len: name_len,
                    max: MAX_MORPH_NAME_BYTES,
                });
            }
            for delta in &morph.deltas {
                if delta.vert_idx >= v_count_u32 {
                    return Err(BodyMeshError::MorphVertexOutOfBounds {
                        morph_idx: m_idx,
                        vert_idx: delta.vert_idx,
                        vertex_count: v_count_u32,
                    });
                }
                if !delta.dpos.iter().all(|x| x.is_finite()) {
                    return Err(BodyMeshError::NonFiniteFloat("morph.dpos"));
                }
                if !delta.dnorm.iter().all(|x| x.is_finite()) {
                    return Err(BodyMeshError::NonFiniteFloat("morph.dnorm"));
                }
            }
        }

        Ok(())
    }

    /// Decode and validate a `.bmesh` v1 binary buffer with FNV-1a-64 checksum verification.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, BodyMeshError> {
        if bytes.len() > MAX_BMESH_BYTES {
            return Err(BodyMeshError::Oversized {
                len: bytes.len(),
                max: MAX_BMESH_BYTES,
            });
        }
        let min_len = BMESH_HEADER_BYTES + BMESH_TRAILER_BYTES;
        if bytes.len() < min_len {
            return Err(BodyMeshError::TooShort {
                len: bytes.len(),
                min: min_len,
            });
        }

        let magic: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if magic != BMESH_MAGIC {
            return Err(BodyMeshError::BadMagic(magic));
        }
        let version = read_u16_le(bytes, 4)?;
        if version != BMESH_VERSION {
            return Err(BodyMeshError::UnsupportedVersion(version));
        }

        let payload_end = bytes.len() - BMESH_TRAILER_BYTES;
        let stored_checksum = read_u64_le(bytes, payload_end)?;
        let expected_checksum = fnv1a_64(&bytes[..payload_end]);
        if stored_checksum != expected_checksum {
            return Err(BodyMeshError::ChecksumMismatch {
                expected: expected_checksum,
                actual: stored_checksum,
            });
        }

        let flags = read_u16_le(bytes, 6)?;
        let vertex_count = read_u32_le(bytes, 8)?;
        let index_count = read_u32_le(bytes, 12)?;
        let bone_count = read_u16_le(bytes, 16)?;
        let morph_count = read_u16_le(bytes, 18)?;
        let material_count = read_u16_le(bytes, 20)?;
        let reserved = read_u16_le(bytes, 22)?;

        if vertex_count > MAX_BMESH_VERTICES {
            return Err(BodyMeshError::InvalidHeader(format!(
                "vertex_count {vertex_count} exceeds {MAX_BMESH_VERTICES}"
            )));
        }
        if index_count > MAX_BMESH_INDICES {
            return Err(BodyMeshError::InvalidHeader(format!(
                "index_count {index_count} exceeds {MAX_BMESH_INDICES}"
            )));
        }
        if !index_count.is_multiple_of(3) {
            return Err(BodyMeshError::InvalidIndexCount(index_count));
        }
        if bone_count > MAX_BMESH_BONES {
            return Err(BodyMeshError::InvalidHeader(format!(
                "bone_count {bone_count} exceeds {MAX_BMESH_BONES}"
            )));
        }
        if morph_count > MAX_BMESH_MORPHS {
            return Err(BodyMeshError::InvalidHeader(format!(
                "morph_count {morph_count} exceeds {MAX_BMESH_MORPHS}"
            )));
        }

        let header = BodyMeshHeader {
            version,
            flags,
            vertex_count,
            index_count,
            bone_count,
            morph_count,
            material_count,
            reserved,
        };

        let payload = &bytes[..payload_end];
        let mut cursor = BMESH_HEADER_BYTES;

        // 1. Bone palette (bone_count * 68 bytes)
        let bones_bytes = (bone_count as usize)
            .checked_mul(BMESH_BONE_ENTRY_BYTES)
            .ok_or(BodyMeshError::IntegerOverflow)?;
        if cursor
            .checked_add(bones_bytes)
            .ok_or(BodyMeshError::IntegerOverflow)?
            > payload.len()
        {
            return Err(BodyMeshError::Truncated("bone palette"));
        }
        let mut bones = Vec::with_capacity(bone_count as usize);
        for _ in 0..bone_count {
            let canonical_bone_id = read_u16_le(payload, cursor)?;
            let _pad = read_u16_le(payload, cursor + 2)?;
            let mut inv_bind_mat4 = [0.0_f32; 16];
            for (i, dst) in inv_bind_mat4.iter_mut().enumerate() {
                *dst = read_f32_le(payload, cursor + 4 + i * 4)?;
            }
            cursor += BMESH_BONE_ENTRY_BYTES;
            bones.push(BodyMeshBone {
                canonical_bone_id,
                inv_bind_mat4,
            });
        }

        // 2. Rest vertices (vertex_count * 64 bytes)
        let verts_bytes = (vertex_count as usize)
            .checked_mul(BMESH_VERTEX_BYTES)
            .ok_or(BodyMeshError::IntegerOverflow)?;
        if cursor
            .checked_add(verts_bytes)
            .ok_or(BodyMeshError::IntegerOverflow)?
            > payload.len()
        {
            return Err(BodyMeshError::Truncated("vertices"));
        }
        let mut vertices = Vec::with_capacity(vertex_count as usize);
        for _ in 0..vertex_count {
            let pos = [
                read_f32_le(payload, cursor)?,
                read_f32_le(payload, cursor + 4)?,
                read_f32_le(payload, cursor + 8)?,
            ];
            let normal = [
                read_f32_le(payload, cursor + 12)?,
                read_f32_le(payload, cursor + 16)?,
                read_f32_le(payload, cursor + 20)?,
            ];
            let uv = [
                read_f32_le(payload, cursor + 24)?,
                read_f32_le(payload, cursor + 28)?,
            ];
            let bone_ids = [
                read_u16_le(payload, cursor + 32)?,
                read_u16_le(payload, cursor + 34)?,
                read_u16_le(payload, cursor + 36)?,
                read_u16_le(payload, cursor + 38)?,
            ];
            let bone_weights = [
                read_f32_le(payload, cursor + 40)?,
                read_f32_le(payload, cursor + 44)?,
                read_f32_le(payload, cursor + 48)?,
                read_f32_le(payload, cursor + 52)?,
            ];
            let region_mask = read_u32_le(payload, cursor + 56)?;
            let material_id = payload[cursor + 60];
            cursor += BMESH_VERTEX_BYTES;
            vertices.push(BodyMeshVertex {
                pos,
                normal,
                uv,
                bone_ids,
                bone_weights,
                region_mask,
                material_id,
            });
        }

        // 3. Triangle indices (index_count * 4 bytes)
        let idx_bytes = (index_count as usize)
            .checked_mul(BMESH_INDEX_BYTES)
            .ok_or(BodyMeshError::IntegerOverflow)?;
        if cursor
            .checked_add(idx_bytes)
            .ok_or(BodyMeshError::IntegerOverflow)?
            > payload.len()
        {
            return Err(BodyMeshError::Truncated("indices"));
        }
        let mut indices = Vec::with_capacity(index_count as usize);
        for _ in 0..index_count {
            indices.push(read_u32_le(payload, cursor)?);
            cursor += BMESH_INDEX_BYTES;
        }

        // 4. Sparse morph targets
        let mut morphs = Vec::with_capacity(morph_count as usize);
        for _ in 0..morph_count {
            if cursor
                .checked_add(6)
                .ok_or(BodyMeshError::IntegerOverflow)?
                > payload.len()
            {
                return Err(BodyMeshError::Truncated("morph header"));
            }
            let name_len = read_u16_le(payload, cursor)? as usize;
            let delta_count = read_u32_le(payload, cursor + 2)? as usize;
            cursor += 6;

            if name_len == 0 {
                return Err(BodyMeshError::EmptyMorphName);
            }
            if name_len > MAX_MORPH_NAME_BYTES {
                return Err(BodyMeshError::MorphNameTooLong {
                    len: name_len,
                    max: MAX_MORPH_NAME_BYTES,
                });
            }
            let name_end = cursor
                .checked_add(name_len)
                .ok_or(BodyMeshError::IntegerOverflow)?;
            if name_end > payload.len() {
                return Err(BodyMeshError::Truncated("morph name"));
            }
            let name = std::str::from_utf8(&payload[cursor..name_end])?.to_string();
            cursor = name_end;

            let delta_bytes = delta_count
                .checked_mul(BMESH_MORPH_DELTA_BYTES)
                .ok_or(BodyMeshError::IntegerOverflow)?;
            if cursor
                .checked_add(delta_bytes)
                .ok_or(BodyMeshError::IntegerOverflow)?
                > payload.len()
            {
                return Err(BodyMeshError::Truncated("morph deltas"));
            }
            let mut deltas = Vec::with_capacity(delta_count);
            for _ in 0..delta_count {
                let vert_idx = read_u32_le(payload, cursor)?;
                let dpos = [
                    read_f32_le(payload, cursor + 4)?,
                    read_f32_le(payload, cursor + 8)?,
                    read_f32_le(payload, cursor + 12)?,
                ];
                let dnorm = [
                    read_f32_le(payload, cursor + 16)?,
                    read_f32_le(payload, cursor + 20)?,
                    read_f32_le(payload, cursor + 24)?,
                ];
                cursor += BMESH_MORPH_DELTA_BYTES;
                deltas.push(BodyMorphDelta {
                    vert_idx,
                    dpos,
                    dnorm,
                });
            }
            morphs.push(BodyMorphTarget { name, deltas });
        }

        if cursor != payload.len() {
            return Err(BodyMeshError::SizeMismatch(payload.len() - cursor));
        }

        let asset = Self {
            header,
            bones,
            vertices,
            indices,
            morphs,
        };
        asset.validate()?;
        Ok(asset)
    }

    /// Validate and encode this asset into `.bmesh` v1 binary bytes with FNV-1a-64 trailer.
    pub fn try_to_bytes(&self) -> Result<Vec<u8>, BodyMeshError> {
        self.validate()?;

        let vertex_count = u32::try_from(self.vertices.len())
            .map_err(|_| BodyMeshError::IntegerOverflow)?;
        let index_count = u32::try_from(self.indices.len())
            .map_err(|_| BodyMeshError::IntegerOverflow)?;
        let bone_count = u16::try_from(self.bones.len())
            .map_err(|_| BodyMeshError::IntegerOverflow)?;
        let morph_count = u16::try_from(self.morphs.len())
            .map_err(|_| BodyMeshError::IntegerOverflow)?;

        let morph_est: usize = self
            .morphs
            .iter()
            .map(|m| 6 + m.name.len() + m.deltas.len() * BMESH_MORPH_DELTA_BYTES)
            .sum();
        let cap = BMESH_HEADER_BYTES
            + self.bones.len() * BMESH_BONE_ENTRY_BYTES
            + self.vertices.len() * BMESH_VERTEX_BYTES
            + self.indices.len() * BMESH_INDEX_BYTES
            + morph_est
            + BMESH_TRAILER_BYTES;
        if cap > MAX_BMESH_BYTES {
            return Err(BodyMeshError::Oversized {
                len: cap,
                max: MAX_BMESH_BYTES,
            });
        }

        let mut buf = Vec::with_capacity(cap);
        buf.extend_from_slice(&BMESH_MAGIC);
        buf.extend_from_slice(&BMESH_VERSION.to_le_bytes());
        buf.extend_from_slice(&self.header.flags.to_le_bytes());
        buf.extend_from_slice(&vertex_count.to_le_bytes());
        buf.extend_from_slice(&index_count.to_le_bytes());
        buf.extend_from_slice(&bone_count.to_le_bytes());
        buf.extend_from_slice(&morph_count.to_le_bytes());
        buf.extend_from_slice(&self.header.material_count.to_le_bytes());
        buf.extend_from_slice(&self.header.reserved.to_le_bytes());

        for bone in &self.bones {
            buf.extend_from_slice(&bone.canonical_bone_id.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            for v in bone.inv_bind_mat4 {
                buf.extend_from_slice(&v.to_le_bytes());
            }
        }

        for v in &self.vertices {
            for c in v.pos {
                buf.extend_from_slice(&c.to_le_bytes());
            }
            for c in v.normal {
                buf.extend_from_slice(&c.to_le_bytes());
            }
            for c in v.uv {
                buf.extend_from_slice(&c.to_le_bytes());
            }
            for id in v.bone_ids {
                buf.extend_from_slice(&id.to_le_bytes());
            }
            for w in v.bone_weights {
                buf.extend_from_slice(&w.to_le_bytes());
            }
            buf.extend_from_slice(&v.region_mask.to_le_bytes());
            buf.push(v.material_id);
            buf.extend_from_slice(&[0u8; 3]);
        }

        for &idx in &self.indices {
            buf.extend_from_slice(&idx.to_le_bytes());
        }

        for morph in &self.morphs {
            let name_bytes = morph.name.as_bytes();
            let delta_count = u32::try_from(morph.deltas.len())
                .map_err(|_| BodyMeshError::IntegerOverflow)?;
            buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(&delta_count.to_le_bytes());
            buf.extend_from_slice(name_bytes);
            for d in &morph.deltas {
                buf.extend_from_slice(&d.vert_idx.to_le_bytes());
                for c in d.dpos {
                    buf.extend_from_slice(&c.to_le_bytes());
                }
                for c in d.dnorm {
                    buf.extend_from_slice(&c.to_le_bytes());
                }
            }
        }

        let checksum = fnv1a_64(&buf);
        buf.extend_from_slice(&checksum.to_le_bytes());
        Ok(buf)
    }

    /// Encode this asset into `.bmesh` v1 binary bytes, panicking on invariant violations.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.try_to_bytes()
            .expect("BodyMeshAsset::to_bytes: invalid mesh or header metadata")
    }

    /// Load and validate a `.bmesh` v1 file from disk with size bounds.
    pub fn load_from_file(path: &Path) -> Result<Self, BodyMeshError> {
        let meta = fs::metadata(path)?;
        if meta.len() as usize > MAX_BMESH_BYTES {
            return Err(BodyMeshError::Oversized {
                len: meta.len() as usize,
                max: MAX_BMESH_BYTES,
            });
        }
        let bytes = fs::read(path)?;
        Self::from_bytes(&bytes)
    }

    /// Validate and write this `.bmesh` v1 asset to disk.
    pub fn save_to_file(&self, path: &Path) -> Result<(), BodyMeshError> {
        let bytes = self.try_to_bytes()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, bytes)?;
        Ok(())
    }
}

/// 32-byte GPU-ready skinned vertex output matching `DeformVertexPod` in `backlot_tier2_deform.hlsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SkinnedMeshVertex {
    pub pos: [f32; 3],
    pub region_mask: u32,
    pub normal: [f32; 3],
    pub material_id: u32,
}

const _: () = {
    assert!(core::mem::size_of::<SkinnedMeshVertex>() == 32);
    assert!(core::mem::offset_of!(SkinnedMeshVertex, pos) == 0);
    assert!(core::mem::offset_of!(SkinnedMeshVertex, region_mask) == 12);
    assert!(core::mem::offset_of!(SkinnedMeshVertex, normal) == 16);
    assert!(core::mem::offset_of!(SkinnedMeshVertex, material_id) == 28);
};

/// Anatomical orifice region targeted by [`solve_body_morph_weights`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MorphOrificeRegion {
    #[default]
    Oral,
    Vaginal,
    Anal,
}

/// 15-element corrective morph weight vector aligned 1-to-1 with [`MORPH_CHANNELS`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct BodyMorphWeights {
    pub weights: [f32; MORPH_CHANNEL_COUNT],
}

impl BodyMorphWeights {
    /// Read weight by channel index `0..15` (returns `0.0` if out of bounds or non-finite).
    #[inline]
    pub fn get(&self, idx: usize) -> f32 {
        self.weights
            .get(idx)
            .copied()
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
    }

    /// Read weight by canonical channel name from [`MORPH_CHANNELS`].
    #[inline]
    pub fn by_name(&self, name: &str) -> f32 {
        morph_channel_index(name)
            .map(|idx| self.get(idx))
            .unwrap_or(0.0)
    }

    /// Set weight by canonical channel name from [`MORPH_CHANNELS`], returning `true` if recognized.
    #[inline]
    pub fn set_by_name(&mut self, name: &str, value: f32) -> bool {
        if let Some(idx) = morph_channel_index(name) {
            self.weights[idx] = if value.is_finite() {
                value.clamp(0.0, 1.5)
            } else {
                0.0
            };
            true
        } else {
            false
        }
    }

    /// Clamp every channel to `[0.0, 1.5]` and zero any `NaN`/`Inf` entries.
    pub fn sanitized(self) -> Self {
        let mut out = [0.0_f32; MORPH_CHANNEL_COUNT];
        for (dst, &src) in out.iter_mut().zip(self.weights.iter()) {
            *dst = if src.is_finite() {
                src.clamp(0.0, 1.5)
            } else {
                0.0
            };
        }
        Self { weights: out }
    }

    /// Combine two independent region weight vectors cleanly by per-channel maximum.
    pub fn merged_max(self, other: Self) -> Self {
        let a = self.sanitized();
        let b = other.sanitized();
        let mut out = [0.0_f32; MORPH_CHANNEL_COUNT];
        for i in 0..MORPH_CHANNEL_COUNT {
            out[i] = a.weights[i].max(b.weights[i]);
        }
        Self { weights: out }
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if !x.is_finite() || edge1 <= edge0 {
        return 0.0;
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn sanitize_finite(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

/// Solve standardized 15-channel [`BodyMorphWeights`] for an engaged anatomical orifice region.
///
/// - Computes exact radial dilation `clamp((rim_radius - rest_radius) / (max_safe_dilation - rest_radius))`.
/// - Drives jaw opening (`oral_open_jaw`) and O-lip seal (`oral_lip_seal_o`) on oral engagement.
/// - Drives viscoelastic `drag_in` (positive inward velocity) vs `evert_out` (negative withdrawal velocity).
/// - Drives asymmetric `cheek_bulge_l` (`+X`) vs `cheek_bulge_r` (`-X`) from `lateral_offset_m`.
/// - Drives `belly_bulge` smoothly at deep vaginal insertion (`normalized_depth >= 0.55`).
#[allow(clippy::too_many_arguments)]
pub fn solve_body_morph_weights(
    region: MorphOrificeRegion,
    rim_radius_m: f32,
    rest_radius_m: f32,
    max_safe_dilation_m: f32,
    depth_m: f32,
    max_depth_m: f32,
    axial_vel_mps: f32,
    normalized_depth: f32,
    lateral_offset_m: f32,
) -> BodyMorphWeights {
    let rest_r = sanitize_finite(rest_radius_m, 0.012).clamp(0.002, 0.10);
    let max_safe_r = sanitize_finite(max_safe_dilation_m, rest_r + 0.015).clamp(rest_r + 0.002, 0.25);
    let rim_r = sanitize_finite(rim_radius_m, rest_r).clamp(0.0, 0.30);

    let raw_depth = sanitize_finite(depth_m, 0.0);
    let safe_max_d = sanitize_finite(max_depth_m, 0.12).clamp(0.005, 0.50);
    let safe_depth = raw_depth.clamp(0.0, safe_max_d);
    let depth_ratio = (safe_depth / safe_max_d).clamp(0.0, 1.0);
    let norm_d_in = sanitize_finite(normalized_depth, depth_ratio).clamp(0.0, 1.0);
    let eff_depth = if raw_depth < 0.0 {
        0.0
    } else {
        norm_d_in.max(depth_ratio)
    };
    let pre_approach = if raw_depth < 0.0 {
        smoothstep(-0.03, 0.0, raw_depth)
    } else {
        1.0
    };
    let raw_dilation = ((rim_r - rest_r) / (max_safe_r - rest_r).max(1e-4)).clamp(0.0, 1.0);
    let dilation = (raw_dilation * pre_approach).clamp(0.0, 1.0);

    let vel = sanitize_finite(axial_vel_mps, 0.0).clamp(-3.0, 3.0);
    let lat_m = sanitize_finite(lateral_offset_m, 0.0).clamp(-0.12, 0.12);

    // Engagement gate: 0 when completely disengaged (no dilation and no insertion depth).
    let engaged = if eff_depth > 1e-4 || dilation > 1e-4 {
        (0.35 * dilation + 0.65 * smoothstep(0.0, 0.15, eff_depth)).clamp(0.0, 1.0)
    } else {
        0.0
    };

    // Viscoelastic axial skin drag (inward +vel -> drag_in, outward -vel -> evert_out).
    const VEL_SCALE_MPS: f32 = 0.35;
    let drag_in = if vel > 1e-4 {
        ((vel / VEL_SCALE_MPS).tanh() * engaged).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let evert_out = if vel < -1e-4 {
        (((-vel) / VEL_SCALE_MPS).tanh() * engaged).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let mut weights = [0.0_f32; MORPH_CHANNEL_COUNT];
    match region {
        MorphOrificeRegion::Oral => {
            let open_drive = if dilation > 1e-4 || eff_depth > 1e-4 {
                (0.82 * dilation.powf(0.78) + 0.18 * smoothstep(0.0, 0.25, eff_depth))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            let lip_seal = (smoothstep(0.02, 0.25, eff_depth)
                * (0.35 + 0.65 * smoothstep(0.0, 0.60, dilation)))
            .clamp(0.0, 1.0);

            // Asymmetric cheek puff (`+X` = character left, `-X` = character right in z_up_rh).
            let cheek_gate = smoothstep(0.20, 0.85, eff_depth);
            let lat_norm = (lat_m / 0.030).clamp(-1.0, 1.0);
            let cheek_l = (cheek_gate * (0.25 * dilation + 0.75 * lat_norm.max(0.0))).clamp(0.0, 1.0);
            let cheek_r =
                (cheek_gate * (0.25 * dilation + 0.75 * (-lat_norm).max(0.0))).clamp(0.0, 1.0);

            weights[MORPH_IDX_ORAL_OPEN_JAW] = open_drive;
            weights[MORPH_IDX_ORAL_DILATE] = dilation;
            weights[MORPH_IDX_ORAL_LIP_SEAL_O] = lip_seal;
            weights[MORPH_IDX_ORAL_DRAG_IN] = drag_in;
            weights[MORPH_IDX_ORAL_EVERT_OUT] = evert_out;
            weights[MORPH_IDX_CHEEK_BULGE_L] = cheek_l;
            weights[MORPH_IDX_CHEEK_BULGE_R] = cheek_r;
        }
        MorphOrificeRegion::Vaginal => {
            let labia_spread = if dilation > 1e-4 || eff_depth > 1e-4 {
                (0.75 * dilation.powf(0.72) + 0.25 * smoothstep(0.0, 0.20, eff_depth))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            let belly_bulge =
                (smoothstep(0.55, 1.0, eff_depth) * (0.45 + 0.55 * dilation)).clamp(0.0, 1.0);

            weights[MORPH_IDX_VAGINAL_DILATE] = dilation;
            weights[MORPH_IDX_VAGINAL_LABIA_SPREAD] = labia_spread;
            weights[MORPH_IDX_VAGINAL_DRAG_IN] = drag_in;
            weights[MORPH_IDX_VAGINAL_EVERT_OUT] = evert_out;
            weights[MORPH_IDX_BELLY_BULGE] = belly_bulge;
        }
        MorphOrificeRegion::Anal => {
            let depth_assist = 0.20 * smoothstep(0.0, 0.25, eff_depth);
            weights[MORPH_IDX_ANAL_DILATE] = if dilation > 1e-4 || eff_depth > 1e-4 {
                dilation.max(depth_assist).clamp(0.0, 1.0)
            } else {
                0.0
            };
            weights[MORPH_IDX_ANAL_DRAG_IN] = drag_in;
            weights[MORPH_IDX_ANAL_EVERT_OUT] = evert_out;
        }
    }

    BodyMorphWeights { weights }
}

/// Asymmetric viscoelastic temporal filter for [`BodyMorphWeights`].
///
/// Tissue yields rapidly on contact/insertion (`tau_open = 45 ms`), stretches/rebounds more slowly
/// upon withdrawal (`tau_rebound = 220 ms`), and smooths velocity-driven mucosal drag/eversion
/// (`tau_drag = 55 ms`) so high-frequency 1-frame contact jitter never snaps orifices shut.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BodyMorphViscoelasticFilter {
    pub current: BodyMorphWeights,
}

impl BodyMorphViscoelasticFilter {
    pub fn step(&mut self, target: BodyMorphWeights, dt: f32) -> BodyMorphWeights {
        let safe_dt = if dt.is_finite() && dt > 1e-6 {
            dt.clamp(1.0 / 240.0, 0.25)
        } else {
            return self.current;
        };
        const TAU_OPEN_SEC: f32 = 0.045;
        const TAU_REBOUND_SEC: f32 = 0.220;
        const TAU_DRAG_SEC: f32 = 0.055;

        for idx in 0..MORPH_CHANNEL_COUNT {
            let cur = sanitize_finite(self.current.weights[idx], 0.0).clamp(0.0, 1.0);
            let tgt = sanitize_finite(target.weights[idx], 0.0).clamp(0.0, 1.0);
            let is_drag = matches!(
                idx,
                MORPH_IDX_ORAL_DRAG_IN
                    | MORPH_IDX_ORAL_EVERT_OUT
                    | MORPH_IDX_VAGINAL_DRAG_IN
                    | MORPH_IDX_VAGINAL_EVERT_OUT
                    | MORPH_IDX_ANAL_DRAG_IN
                    | MORPH_IDX_ANAL_EVERT_OUT
            );
            let tau = if is_drag {
                TAU_DRAG_SEC
            } else if tgt >= cur {
                TAU_OPEN_SEC
            } else {
                TAU_REBOUND_SEC
            };
            let alpha = (1.0 - (-safe_dt / tau).exp()).clamp(0.0, 1.0);
            let next = (cur + (tgt - cur) * alpha).clamp(0.0, 1.0);
            self.current.weights[idx] = if next <= 1e-5 && tgt <= 1e-5 { 0.0 } else { next };
        }
        self.current
    }

    pub fn is_settled_zero(&self) -> bool {
        self.current.weights.iter().all(|&w| w <= 1e-4)
    }
}

fn helper_bone_parent_table() -> &'static Vec<(u16, u16)> {
    static TABLE: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        use backlot_bridge::bones::{resolve_bone_id, SKEL_HEAD, SKEL_NECK_1, SKEL_PELVIS, SKEL_SPINE1, SKEL_SPINE3};
        const HELPER_PARENTS: &[(&str, u16)] = &[
            ("FACIAL_jaw", SKEL_HEAD),
            ("FACIAL_lipUpper", SKEL_HEAD),
            ("FACIAL_lipLower", SKEL_HEAD),
            ("FACIAL_lipCornerL", SKEL_HEAD),
            ("FACIAL_lipCornerR", SKEL_HEAD),
            ("FACIAL_cheekL", SKEL_HEAD),
            ("FACIAL_cheekR", SKEL_HEAD),
            ("FACIAL_throatBulge", SKEL_NECK_1),
            ("AUX_chest_L", SKEL_SPINE3),
            ("AUX_chest_R", SKEL_SPINE3),
            ("AUX_belly_upper", SKEL_SPINE1),
            ("AUX_belly_lower", SKEL_SPINE1),
            ("AUX_glute_L", SKEL_PELVIS),
            ("AUX_glute_R", SKEL_PELVIS),
            ("AUX_pelvis_anterior", SKEL_PELVIS),
            ("AUX_pelvis_orifice_upper", SKEL_PELVIS),
            ("AUX_pelvis_orifice_lower", SKEL_PELVIS),
            ("AUX_pelvis_orifice_L", SKEL_PELVIS),
            ("AUX_pelvis_orifice_R", SKEL_PELVIS),
            ("AUX_pelvis_canal_01", SKEL_PELVIS),
            ("AUX_pelvis_canal_02", SKEL_PELVIS),
            ("AUX_genital_01", SKEL_PELVIS),
            ("AUX_genital_02", SKEL_PELVIS),
            ("AUX_genital_03", SKEL_PELVIS),
            ("AUX_PELVIS_RING_TOP", SKEL_PELVIS),
            ("AUX_PELVIS_RING_BOT", SKEL_PELVIS),
            ("AUX_PELVIS_RING_L", SKEL_PELVIS),
            ("AUX_PELVIS_RING_R", SKEL_PELVIS),
            ("AUX_LABIA_L", SKEL_PELVIS),
            ("AUX_LABIA_R", SKEL_PELVIS),
            ("AUX_SPHINCTER_RING", SKEL_PELVIS),
            ("AUX_PERINEUM", SKEL_PELVIS),
        ];
        HELPER_PARENTS
            .iter()
            .map(|&(name, parent_id)| (resolve_bone_id(name), parent_id))
            .collect()
    })
}

fn fallback_helper_parent_id(canonical_bone_id: u16) -> Option<u16> {
    if let Some(pid) = backlot_bridge::extended_bone_parent_id(canonical_bone_id) {
        return Some(pid);
    }
    helper_bone_parent_table()
        .iter()
        .find_map(|&(id, parent_id)| (id == canonical_bone_id).then_some(parent_id))
}

/// Apply weighted sparse corrective morph targets in rest space BEFORE Linear Blend Skinning (LBS),
/// returning GPU-ready [`SkinnedMeshVertex`] records matching `DeformVertexPod`.
pub fn skin_and_morph_bmesh(
    asset: &BodyMeshAsset,
    bone_world_mats: &[(u16, Mat4)],
    weights: &BodyMorphWeights,
) -> Vec<SkinnedMeshVertex> {
    let v_count = asset.vertices.len();
    if v_count == 0 {
        return Vec::new();
    }

    let safe_weights = weights.sanitized();

    // 1. Accumulate weighted sparse morph deltas in rest space before skinning.
    let mut rest_pos: Vec<Vec3> = asset
        .vertices
        .iter()
        .map(|v| Vec3::from_array(v.pos))
        .collect();
    let mut rest_norm: Vec<Vec3> = asset
        .vertices
        .iter()
        .map(|v| Vec3::from_array(v.normal))
        .collect();

    for morph in &asset.morphs {
        let Some(ch_idx) = morph_channel_index(&morph.name) else {
            continue;
        };
        let w = safe_weights.weights[ch_idx];
        if w <= 1e-6 || !w.is_finite() {
            continue;
        }
        for delta in &morph.deltas {
            let idx = delta.vert_idx as usize;
            if idx >= v_count {
                continue;
            }
            let dp = Vec3::from_array(delta.dpos);
            let dn = Vec3::from_array(delta.dnorm);
            if dp.is_finite() {
                rest_pos[idx] += dp * w;
            }
            if dn.is_finite() {
                rest_norm[idx] += dn * w;
            }
        }
    }

    // 2. Precompute per-palette skinning matrix (`world_mat * inv_bind_mat4`) with helper/missing bone inheritance.
    let bone_count = asset.bones.len();
    let mut present_skins: Vec<Option<Mat4>> = Vec::with_capacity(bone_count);
    let mut bone_rest_pos: Vec<Vec3> = Vec::with_capacity(bone_count);
    for bone in &asset.bones {
        let inv_bind = bone.inv_bind_glam();
        let rest_pos = if inv_bind.is_finite() && inv_bind.determinant().abs() > 1e-8 {
            let p = inv_bind.inverse().w_axis.truncate();
            if p.is_finite() { p } else { -inv_bind.w_axis.truncate() }
        } else {
            -inv_bind.w_axis.truncate()
        };
        bone_rest_pos.push(if rest_pos.is_finite() { rest_pos } else { Vec3::ZERO });

        let world_mat = bone_world_mats
            .iter()
            .find_map(|&(id, mat)| (id == bone.canonical_bone_id && mat.is_finite()).then_some(mat));
        let skin_opt = world_mat.and_then(|wm| {
            let candidate = wm * inv_bind;
            candidate.is_finite().then_some(candidate)
        });
        present_skins.push(skin_opt);
    }

    let zero_match_fallback = if present_skins.iter().any(Option::is_some) {
        Mat4::IDENTITY
    } else {
        use backlot_bridge::bones::{SKEL_PELVIS, SKEL_ROOT};
        bone_world_mats
            .iter()
            .find_map(|&(id, mat)| (id == SKEL_PELVIS && mat.is_finite()).then_some(mat))
            .or_else(|| {
                bone_world_mats
                    .iter()
                    .find_map(|&(id, mat)| (id == SKEL_ROOT && mat.is_finite()).then_some(mat))
            })
            .unwrap_or(Mat4::IDENTITY)
    };

    type SkinEntry = (Mat4, Mat3, Option<(glam::Quat, glam::Quat)>);
    let mut skin_mats: Vec<SkinEntry> = Vec::with_capacity(bone_count);
    for (i, bone) in asset.bones.iter().enumerate() {
        let skin = if let Some(s) = present_skins[i] {
            s
        } else {
            let mut inherited = None;
            let mut cur_id = bone.canonical_bone_id;
            for _ in 0..8 {
                let Some(parent_id) = fallback_helper_parent_id(cur_id) else {
                    break;
                };
                if let Some(s) = asset
                    .bones
                    .iter()
                    .enumerate()
                    .find_map(|(pi, pb)| (pb.canonical_bone_id == parent_id).then_some(present_skins[pi]).flatten())
                {
                    inherited = Some(s);
                    break;
                }
                cur_id = parent_id;
            }
            if let Some(s) = inherited {
                s
            } else {
                let target_rest = bone_rest_pos[i];
                present_skins
                    .iter()
                    .enumerate()
                    .filter_map(|(j, s_opt)| s_opt.map(|s| ((target_rest - bone_rest_pos[j]).length_squared(), s)))
                    .min_by(|(da, _), (db, _)| da.total_cmp(db))
                    .map(|(_, s)| s)
                    .unwrap_or(zero_match_fallback)
            }
        };
        let lin = Mat3::from_mat4(skin);
        let det = lin.determinant();
        let norm_mat = if det.is_finite() && det.abs() > 1e-8 {
            let inv_t = lin.inverse().transpose();
            if inv_t.is_finite() {
                inv_t
            } else {
                lin
            }
        } else {
            lin
        };
        let c0 = skin.x_axis.truncate();
        let c1 = skin.y_axis.truncate();
        let c2 = skin.z_axis.truncate();
        let n0 = c0.length();
        let n1 = c1.length();
        let n2 = c2.length();
        let dq = if n0.is_finite()
            && n1.is_finite()
            && n2.is_finite()
            && (n0 - 1.0).abs() < 0.05
            && (n1 - 1.0).abs() < 0.05
            && (n2 - 1.0).abs() < 0.05
            && det.is_finite()
            && det > 0.5
            && c0.dot(c1).abs() < 0.05
            && c0.dot(c2).abs() < 0.05
            && c1.dot(c2).abs() < 0.05
        {
            let rot_m = Mat3::from_cols(c0 / n0, c1 / n1, c2 / n2);
            let qr = glam::Quat::from_mat3(&rot_m).normalize();
            let t = skin.w_axis.truncate();
            let tq = glam::Quat::from_xyzw(t.x, t.y, t.z, 0.0);
            let qd_raw = tq * qr;
            let qd = glam::Quat::from_xyzw(
                0.5 * qd_raw.x,
                0.5 * qd_raw.y,
                0.5 * qd_raw.z,
                0.5 * qd_raw.w,
            );
            (qr.is_finite() && qd.is_finite()).then_some((qr, qd))
        } else {
            None
        };
        skin_mats.push((skin, norm_mat, dq));
    }

    // 3. Antipodal-aligned Dual-Quaternion Skinning (with automatic LBS fallback when
    //    any influencing bone carries non-uniform scale) + safe normal renormalization.
    let mut out = Vec::with_capacity(v_count);
    for (i, v) in asset.vertices.iter().enumerate() {
        let p_rest = rest_pos[i];
        let n_rest = rest_norm[i].try_normalize().unwrap_or(Vec3::Z);

        let mut all_rigid = !skin_mats.is_empty();
        let mut best_w = -1.0_f32;
        let mut qr_ref: Option<glam::Quat> = None;
        for slot in 0..4 {
            let w = v.bone_weights[slot];
            if !w.is_finite() || w <= 0.0 {
                continue;
            }
            let pid = v.bone_ids[slot] as usize;
            let Some(&(_, _, dq_opt)) = skin_mats.get(pid) else {
                continue;
            };
            match dq_opt {
                Some((qr, _)) => {
                    if w > best_w {
                        best_w = w;
                        qr_ref = Some(qr);
                    }
                }
                None => {
                    all_rigid = false;
                    break;
                }
            }
        }

        let (final_pos, final_norm) = if all_rigid {
            if let Some(ref_q) = qr_ref {
                let mut qr_acc = glam::Vec4::ZERO;
                let mut qd_acc = glam::Vec4::ZERO;
                for slot in 0..4 {
                    let w = v.bone_weights[slot];
                    if !w.is_finite() || w <= 0.0 {
                        continue;
                    }
                    let pid = v.bone_ids[slot] as usize;
                    let Some(&(_, _, Some((mut qr, mut qd)))) = skin_mats.get(pid) else {
                        continue;
                    };
                    if qr.dot(ref_q) < 0.0 {
                        qr = -qr;
                        qd = -qd;
                    }
                    qr_acc += glam::Vec4::new(qr.x, qr.y, qr.z, qr.w) * w;
                    qd_acc += glam::Vec4::new(qd.x, qd.y, qd.z, qd.w) * w;
                }
                let q_len = qr_acc.length();
                if q_len.is_finite() && q_len > 1e-6 {
                    let qr = glam::Quat::from_xyzw(
                        qr_acc.x / q_len,
                        qr_acc.y / q_len,
                        qr_acc.z / q_len,
                        qr_acc.w / q_len,
                    );
                    let qd = glam::Quat::from_xyzw(
                        qd_acc.x / q_len,
                        qd_acc.y / q_len,
                        qd_acc.z / q_len,
                        qd_acc.w / q_len,
                    );
                    let dq_t = qd * qr.conjugate();
                    let trans = Vec3::new(2.0 * dq_t.x, 2.0 * dq_t.y, 2.0 * dq_t.z);
                    let pos = qr.mul_vec3(p_rest) + trans;
                    let norm = qr
                        .mul_vec3(n_rest)
                        .try_normalize()
                        .filter(|n| n.is_finite())
                        .unwrap_or(n_rest);
                    (if pos.is_finite() { pos } else { p_rest }, norm)
                } else {
                    (p_rest, n_rest)
                }
            } else {
                (p_rest, n_rest)
            }
        } else {
            let mut acc_pos = Vec3::ZERO;
            let mut acc_norm = Vec3::ZERO;
            let mut w_sum = 0.0_f32;
            if !skin_mats.is_empty() {
                for slot in 0..4 {
                    let w = v.bone_weights[slot];
                    if !w.is_finite() || w <= 0.0 {
                        continue;
                    }
                    let pid = v.bone_ids[slot] as usize;
                    let Some(&(skin, norm_mat, _)) = skin_mats.get(pid) else {
                        continue;
                    };
                    acc_pos += skin.transform_point3(p_rest) * w;
                    acc_norm += (norm_mat * n_rest) * w;
                    w_sum += w;
                }
            }
            let pos = if w_sum > 1e-6 {
                let p = acc_pos / w_sum;
                if p.is_finite() {
                    p
                } else {
                    p_rest
                }
            } else {
                p_rest
            };
            let norm = if w_sum > 1e-6 {
                acc_norm
                    .try_normalize()
                    .filter(|n| n.is_finite())
                    .unwrap_or(n_rest)
            } else {
                n_rest
            };
            (pos, norm)
        };

        out.push(SkinnedMeshVertex {
            pos: final_pos.to_array(),
            region_mask: v.region_mask,
            normal: final_norm.to_array(),
            material_id: v.material_id as u32,
        });
    }

    out
}

/// Convenience wrapper over [`skin_and_morph_bmesh`] accepting world-space `(canonical_bone_id, TransformPod)` slices.
pub fn skin_and_morph_bmesh_from_pods(
    asset: &BodyMeshAsset,
    bone_world_tfs: &[(u16, backlot_bridge::TransformPod)],
    weights: &BodyMorphWeights,
) -> Vec<SkinnedMeshVertex> {
    let mats: Vec<(u16, Mat4)> = bone_world_tfs
        .iter()
        .map(|&(id, tf)| {
            let mut q = tf.rotation_quat();
            if !q.is_finite() {
                q = glam::Quat::IDENTITY;
            }
            let mut p = tf.position_vec3();
            if !p.is_finite() {
                p = Vec3::ZERO;
            }
            (id, Mat4::from_rotation_translation(q.normalize(), p))
        })
        .collect();
    skin_and_morph_bmesh(asset, &mats, weights)
}

#[inline]
fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, BodyMeshError> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or(BodyMeshError::Truncated("u16"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, BodyMeshError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or(BodyMeshError::Truncated("u32"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64, BodyMeshError> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or(BodyMeshError::Truncated("u64"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[inline]
fn read_f32_le(bytes: &[u8], offset: usize) -> Result<f32, BodyMeshError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or(BodyMeshError::Truncated("f32"))?;
    Ok(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn sample_asset() -> BodyMeshAsset {
        let pivot = Vec3::new(0.0, 0.0, 1.0);
        let bones = vec![
            BodyMeshBone::from_mat4(11816, Mat4::IDENTITY),
            BodyMeshBone::from_mat4(31086, Mat4::from_translation(-pivot)),
        ];
        let vertices = vec![
            BodyMeshVertex {
                pos: [0.0, -0.1, 1.05],
                normal: [0.0, -1.0, 0.0],
                uv: [0.25, 0.5],
                bone_ids: [1, 0, 0, 0],
                bone_weights: [1.0, 0.0, 0.0, 0.0],
                region_mask: DEFORM_REGION_HEAD_FACE,
                material_id: 1,
            },
            BodyMeshVertex {
                pos: [0.05, -0.05, 0.95],
                normal: [1.0, 0.0, 0.0],
                uv: [0.5, 0.25],
                bone_ids: [0, 1, 0, 0],
                bone_weights: [0.5, 0.5, 0.0, 0.0],
                region_mask: DEFORM_REGION_PELVIS_LOWER,
                material_id: 3,
            },
            BodyMeshVertex {
                pos: [-0.05, 0.05, 0.90],
                normal: [0.0, 1.0, 0.0],
                uv: [0.75, 0.1],
                bone_ids: [0, 0, 0, 0],
                bone_weights: [1.0, 0.0, 0.0, 0.0],
                region_mask: DEFORM_REGION_PELVIS_LOWER,
                material_id: 5,
            },
        ];
        let indices = vec![0, 1, 2];
        let morphs = vec![BodyMorphTarget {
            name: "oral_dilate".to_string(),
            deltas: vec![BodyMorphDelta {
                vert_idx: 0,
                dpos: [0.015, 0.0, 0.0],
                dnorm: [0.1, 0.0, 0.0],
            }],
        }];
        BodyMeshAsset::new(bones, vertices, indices, morphs, 8).expect("valid sample asset")
    }

    #[test]
    fn bmesh_binary_roundtrip_and_exact_header_offsets() {
        let asset = sample_asset();
        let bytes = asset.to_bytes();

        // Expected size:
        // 24 (header) + 2*68 (bones) + 3*64 (verts) + 3*4 (indices) + (6 + 11 + 28) (morph) + 8 (trailer)
        assert_eq!(bytes.len(), 24 + 136 + 192 + 12 + 45 + 8);
        assert_eq!(&bytes[0..4], b"BMES");
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 1);
        assert_eq!(u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]), 3);
        assert_eq!(u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]), 3);
        assert_eq!(u16::from_le_bytes([bytes[16], bytes[17]]), 2);
        assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 1);
        assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 8);

        let decoded = BodyMeshAsset::from_bytes(&bytes).expect("decode roundtrip");
        assert_eq!(decoded, asset);
    }

    #[test]
    fn bmesh_rejects_corruption_nan_and_oob_indices() {
        let asset = sample_asset();
        let valid = asset.to_bytes();

        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(matches!(
            BodyMeshAsset::from_bytes(&bad_magic),
            Err(BodyMeshError::BadMagic(_))
        ));

        let mut bad_ver = valid.clone();
        bad_ver[4] = 2;
        assert!(matches!(
            BodyMeshAsset::from_bytes(&bad_ver),
            Err(BodyMeshError::UnsupportedVersion(2))
        ));

        let mut bad_payload = valid.clone();
        bad_payload[30] ^= 0x10;
        assert!(matches!(
            BodyMeshAsset::from_bytes(&bad_payload),
            Err(BodyMeshError::ChecksumMismatch { .. })
        ));

        let mut bad_trailer = valid.clone();
        let last = bad_trailer.len() - 1;
        bad_trailer[last] ^= 0xFF;
        assert!(matches!(
            BodyMeshAsset::from_bytes(&bad_trailer),
            Err(BodyMeshError::ChecksumMismatch { .. })
        ));

        // Invalid triangle index count (% 3 != 0)
        let mut bad_idx_count = asset.clone();
        bad_idx_count.indices.pop();
        assert!(matches!(
            bad_idx_count.try_to_bytes(),
            Err(BodyMeshError::InvalidIndexCount(2))
        ));

        // Out-of-bounds triangle index
        let mut oob_idx = asset.clone();
        oob_idx.indices[2] = 99;
        assert!(matches!(
            oob_idx.try_to_bytes(),
            Err(BodyMeshError::IndexOutOfBounds { index: 99, .. })
        ));

        // Out-of-bounds palette index
        let mut oob_pal = asset.clone();
        oob_pal.vertices[0].bone_ids[0] = 7;
        assert!(matches!(
            oob_pal.try_to_bytes(),
            Err(BodyMeshError::PaletteIndexOutOfBounds { palette_idx: 7, .. })
        ));

        // Out-of-bounds morph vertex index
        let mut oob_morph = asset.clone();
        oob_morph.morphs[0].deltas[0].vert_idx = 12;
        assert!(matches!(
            oob_morph.try_to_bytes(),
            Err(BodyMeshError::MorphVertexOutOfBounds { vert_idx: 12, .. })
        ));

        // NaN guard in vertex position and morph delta
        let mut nan_pos = asset.clone();
        nan_pos.vertices[0].pos[0] = f32::NAN;
        assert!(matches!(
            nan_pos.try_to_bytes(),
            Err(BodyMeshError::NonFiniteFloat("vertex.pos"))
        ));

        let mut nan_morph = asset;
        nan_morph.morphs[0].deltas[0].dpos[1] = f32::INFINITY;
        assert!(matches!(
            nan_morph.try_to_bytes(),
            Err(BodyMeshError::NonFiniteFloat("morph.dpos"))
        ));
    }

    #[test]
    fn morph_channels_constant_has_15_unique_semantic_names() {
        assert_eq!(MORPH_CHANNELS.len(), 15);
        let unique: std::collections::BTreeSet<&str> = MORPH_CHANNELS.iter().copied().collect();
        assert_eq!(unique.len(), 15);
        for (i, &name) in MORPH_CHANNELS.iter().enumerate() {
            assert_eq!(morph_channel_index(name), Some(i));
        }
        assert_eq!(morph_channel_index("unknown_morph"), None);
    }

    #[test]
    fn solve_body_morph_weights_oral_vaginal_anal_and_nan_guards() {
        // Rest state -> all zeros
        let rest = solve_body_morph_weights(
            MorphOrificeRegion::Oral,
            0.010,
            0.012,
            0.028,
            0.0,
            0.12,
            0.0,
            0.0,
            0.0,
        );
        assert_eq!(rest.weights, [0.0; 15]);

        // NaN resilience
        let nan_safe = solve_body_morph_weights(
            MorphOrificeRegion::Vaginal,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
            f32::NAN,
            f32::NAN,
            f32::NAN,
            f32::NAN,
        );
        assert!(nan_safe.weights.iter().all(|w| w.is_finite() && (0.0..=1.0).contains(w)));

        // Oral: dilation, jaw open, lip seal, inward drag, asymmetric left cheek bulge
        let oral_in = solve_body_morph_weights(
            MorphOrificeRegion::Oral,
            0.020,
            0.012,
            0.028,
            0.075,
            0.12,
            0.40,
            0.625,
            0.022,
        );
        assert!((oral_in.by_name("oral_dilate") - 0.5).abs() < 1e-4);
        assert!(oral_in.by_name("oral_open_jaw") > 0.45);
        assert!(oral_in.by_name("oral_lip_seal_o") > 0.5);
        assert!(oral_in.by_name("oral_drag_in") > 0.4);
        assert_eq!(oral_in.by_name("oral_evert_out"), 0.0);
        assert!(oral_in.by_name("cheek_bulge_l") > oral_in.by_name("cheek_bulge_r"));
        assert_eq!(oral_in.by_name("vaginal_dilate"), 0.0);
        assert_eq!(oral_in.by_name("anal_dilate"), 0.0);

        // Oral withdrawal -> evert_out > 0, drag_in == 0, right cheek offset -> cheek_bulge_r > l
        let oral_out = solve_body_morph_weights(
            MorphOrificeRegion::Oral,
            0.024,
            0.012,
            0.028,
            0.080,
            0.12,
            -0.50,
            0.67,
            -0.024,
        );
        assert!(oral_out.by_name("oral_evert_out") > 0.5);
        assert_eq!(oral_out.by_name("oral_drag_in"), 0.0);
        assert!(oral_out.by_name("cheek_bulge_r") > oral_out.by_name("cheek_bulge_l"));

        // Vaginal deep insertion -> belly_bulge engages
        let vag_shallow = solve_body_morph_weights(
            MorphOrificeRegion::Vaginal,
            0.022,
            0.012,
            0.032,
            0.03,
            0.12,
            0.25,
            0.25,
            0.0,
        );
        assert_eq!(vag_shallow.by_name("belly_bulge"), 0.0);
        assert!(vag_shallow.by_name("vaginal_labia_spread") > 0.3);

        let vag_deep = solve_body_morph_weights(
            MorphOrificeRegion::Vaginal,
            0.028,
            0.012,
            0.032,
            0.115,
            0.12,
            0.30,
            0.96,
            0.0,
        );
        assert!((vag_deep.by_name("vaginal_dilate") - 0.8).abs() < 1e-4);
        assert!(vag_deep.by_name("belly_bulge") > 0.75);
        assert_eq!(vag_deep.by_name("oral_dilate"), 0.0);
        assert_eq!(vag_deep.by_name("anal_dilate"), 0.0);

        // Anal dilation + eversion
        let anal = solve_body_morph_weights(
            MorphOrificeRegion::Anal,
            0.020,
            0.010,
            0.026,
            0.06,
            0.10,
            -0.35,
            0.60,
            0.0,
        );
        assert!((anal.by_name("anal_dilate") - 0.625).abs() < 1e-4);
        assert!(anal.by_name("anal_evert_out") > 0.4);
        assert_eq!(anal.by_name("anal_drag_in"), 0.0);
        assert_eq!(anal.by_name("vaginal_dilate"), 0.0);
    }

    #[test]
    fn skin_and_morph_bmesh_applies_rest_morph_before_lbs_skinning() {
        let asset = sample_asset();
        let pivot = Vec3::new(0.0, 0.0, 1.0);
        // Rotate bone 31086 +90 deg around Z in world space around its pivot (0, 0, 1).
        let rot_z90 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let bone_mats = vec![
            (11816, Mat4::IDENTITY),
            (31086, Mat4::from_rotation_translation(rot_z90, pivot)),
        ];

        let mut mw = BodyMorphWeights::default();
        assert!(mw.set_by_name("oral_dilate", 1.0));

        let out = skin_and_morph_bmesh(&asset, &bone_mats, &mw);
        assert_eq!(out.len(), 3);

        // Vertex 0 rest pos = (0.0, -0.1, 1.05), morph dpos = (0.015, 0.0, 0.0) -> (0.015, -0.1, 1.05).
        // Subtract pivot (0, 0, 1) -> (0.015, -0.1, 0.05).
        // Rotate +90 deg around Z -> (0.1, 0.015, 0.05) + pivot -> (0.1, 0.015, 1.05).
        let v0 = out[0];
        assert!((v0.pos[0] - 0.1).abs() < 1e-5, "got {:?}", v0.pos);
        assert!((v0.pos[1] - 0.015).abs() < 1e-5, "got {:?}", v0.pos);
        assert!((v0.pos[2] - 1.05).abs() < 1e-5, "got {:?}", v0.pos);
        assert_eq!(v0.region_mask, DEFORM_REGION_HEAD_FACE);
        assert_eq!(v0.material_id, 1);

        let n_len = Vec3::from_array(v0.normal).length();
        assert!((n_len - 1.0).abs() < 1e-5);
    }

    #[test]
    fn skin_and_morph_bmesh_missing_aux_bone_inherits_parent_at_distant_world_pos() {
        use backlot_bridge::bones::{resolve_bone_id, SKEL_HEAD, SKEL_PELVIS};

        let lip_upper_id = resolve_bone_id("FACIAL_lipUpper");
        let labia_l_id = resolve_bone_id("AUX_LABIA_L");
        let custom_mod_id = resolve_bone_id("CUSTOM_MOD_BONE");

        let pelvis_rest = Vec3::new(0.0, 0.0, 0.90);
        let head_rest = Vec3::new(0.0, 0.0, 1.56);
        let lip_rest = Vec3::new(0.0, -0.09, 1.61);
        let labia_rest = Vec3::new(0.02, -0.04, 0.84);
        let custom_rest = Vec3::new(0.05, 0.0, 0.88);

        let bones = vec![
            BodyMeshBone::from_mat4(SKEL_PELVIS, Mat4::from_translation(-pelvis_rest)),
            BodyMeshBone::from_mat4(SKEL_HEAD, Mat4::from_translation(-head_rest)),
            BodyMeshBone::from_mat4(lip_upper_id, Mat4::from_translation(-lip_rest)),
            BodyMeshBone::from_mat4(labia_l_id, Mat4::from_translation(-labia_rest)),
            BodyMeshBone::from_mat4(custom_mod_id, Mat4::from_translation(-custom_rest)),
        ];

        let p0_rest = Vec3::new(0.0, -0.095, 1.615);
        let p1_rest = Vec3::new(0.018, -0.042, 0.842);
        let p2_rest = Vec3::new(0.052, 0.01, 0.885);

        let vertices = vec![
            BodyMeshVertex {
                pos: p0_rest.to_array(),
                normal: [0.0, -1.0, 0.0],
                uv: [0.2, 0.8],
                bone_ids: [2, 0, 0, 0], // FACIAL_lipUpper -> should inherit SKEL_HEAD
                bone_weights: [1.0, 0.0, 0.0, 0.0],
                region_mask: DEFORM_REGION_HEAD_FACE,
                material_id: 1,
            },
            BodyMeshVertex {
                pos: p1_rest.to_array(),
                normal: [0.0, -1.0, 0.0],
                uv: [0.5, 0.4],
                bone_ids: [3, 0, 0, 0], // AUX_LABIA_L -> should inherit SKEL_PELVIS
                bone_weights: [1.0, 0.0, 0.0, 0.0],
                region_mask: DEFORM_REGION_PELVIS_LOWER,
                material_id: 3,
            },
            BodyMeshVertex {
                pos: p2_rest.to_array(),
                normal: [1.0, 0.0, 0.0],
                uv: [0.7, 0.5],
                bone_ids: [4, 0, 0, 0], // CUSTOM_MOD_BONE -> nearest present bone SKEL_PELVIS
                bone_weights: [1.0, 0.0, 0.0, 0.0],
                region_mask: DEFORM_REGION_PELVIS_LOWER,
                material_id: 0,
            },
        ];

        let asset = BodyMeshAsset::new(bones, vertices, vec![0, 1, 2], Vec::new(), 8)
            .expect("valid distant asset");

        let root_world = Vec3::new(-310.0, 795.0, 118.0);
        let rot = Quat::from_rotation_z(135.0_f32.to_radians());
        let pelvis_world = root_world + rot * pelvis_rest;
        let head_world = root_world + rot * head_rest;

        // Only SKEL_PELVIS and SKEL_HEAD exist in live bone_world_mats (FACIAL_lipUpper, AUX_LABIA_L, CUSTOM_MOD_BONE omitted).
        let bone_mats = vec![
            (SKEL_PELVIS, Mat4::from_rotation_translation(rot, pelvis_world)),
            (SKEL_HEAD, Mat4::from_rotation_translation(rot, head_world)),
        ];

        let out = skin_and_morph_bmesh(&asset, &bone_mats, &BodyMorphWeights::default());
        assert_eq!(out.len(), 3);

        let expected = [
            root_world + rot * p0_rest,
            root_world + rot * p1_rest,
            root_world + rot * p2_rest,
        ];
        for (idx, (v, exp)) in out.iter().zip(expected.iter()).enumerate() {
            let got = Vec3::from_array(v.pos);
            let err = (got - *exp).length();
            assert!(
                err < 1e-4,
                "vert {idx} drifted by {err} m: got={got:?}, expected={exp:?}"
            );
            assert!(
                (got - root_world).length() < 2.0,
                "vert {idx} spiked away from root {root_world:?}: got={got:?}"
            );
        }
    }

    #[test]
    fn skin_and_morph_bmesh_dqs_preserves_elbow_volume_under_90_deg_twist() {
        use backlot_bridge::bones::{SKEL_L_FOREARM, SKEL_L_UPPER_ARM};

        let upper_pivot = Vec3::new(0.15, 0.0, 1.35);
        let fore_pivot = Vec3::new(0.45, 0.0, 1.35);
        let bones = vec![
            BodyMeshBone::from_mat4(SKEL_L_UPPER_ARM, Mat4::from_translation(-upper_pivot)),
            BodyMeshBone::from_mat4(SKEL_L_FOREARM, Mat4::from_translation(-fore_pivot)),
        ];

        let r = 0.055_f32;
        let ring_offsets = [
            Vec3::new(0.0, r, 0.0),
            Vec3::new(0.0, 0.0, r),
            Vec3::new(0.0, -r, 0.0),
            Vec3::new(0.0, 0.0, -r),
        ];
        let vertices: Vec<BodyMeshVertex> = ring_offsets
            .iter()
            .map(|&off| BodyMeshVertex {
                pos: (fore_pivot + off).to_array(),
                normal: off.normalize().to_array(),
                uv: [0.5, 0.5],
                bone_ids: [0, 1, 0, 0],
                bone_weights: [0.5, 0.5, 0.0, 0.0],
                region_mask: DEFORM_REGION_LIMB,
                material_id: 0,
            })
            .collect();

        let asset =
            BodyMeshAsset::new(bones, vertices, vec![0, 1, 2], Vec::new(), 4).expect("dqs asset");
        let twist_90 = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let bone_mats = vec![
            (SKEL_L_UPPER_ARM, Mat4::from_translation(upper_pivot)),
            (
                SKEL_L_FOREARM,
                Mat4::from_rotation_translation(twist_90, fore_pivot),
            ),
        ];

        let out = skin_and_morph_bmesh(&asset, &bone_mats, &BodyMorphWeights::default());
        assert_eq!(out.len(), 4);
        for (idx, v) in out.iter().enumerate() {
            let p = Vec3::from_array(v.pos);
            let radial = p.y.hypot(p.z);
            let ratio = radial / r;
            assert!(
                ratio >= 0.98,
                "vertex {idx} pinched under 90 deg twist: radial={radial:.5} vs rest {r:.5} (ratio={ratio:.4})"
            );
        }
    }

    #[test]
    fn viscoelastic_morph_filter_fast_open_and_smooth_rebound() {
        // Pre-entry beyond -30 mm stays strictly zero; -10 mm gently pre-opens when rim > rest.
        let far = solve_body_morph_weights(
            MorphOrificeRegion::Oral,
            0.024,
            0.012,
            0.030,
            -0.05,
            0.12,
            0.0,
            0.0,
            0.0,
        );
        assert!(far.weights.iter().all(|&w| w == 0.0));

        let pre = solve_body_morph_weights(
            MorphOrificeRegion::Oral,
            0.024,
            0.012,
            0.030,
            -0.01,
            0.12,
            0.0,
            0.0,
            0.0,
        );
        assert!(pre.by_name("oral_open_jaw") > 0.1 && pre.by_name("oral_open_jaw") < 0.7);

        let rest_rim = solve_body_morph_weights(
            MorphOrificeRegion::Oral,
            0.012,
            0.012,
            0.030,
            0.0,
            0.12,
            0.0,
            0.0,
            0.0,
        );
        assert!(rest_rim.weights.iter().all(|&w| w == 0.0));

        // Narrow tip depth assists closed anal sphincter smoothly without distorting dilation tests.
        let anal_tip = solve_body_morph_weights(
            MorphOrificeRegion::Anal,
            0.010,
            0.010,
            0.026,
            0.04,
            0.10,
            0.1,
            0.25,
            0.0,
        );
        assert!(anal_tip.by_name("anal_dilate") > 0.1);

        // Viscoelastic filter: opens fast (tau=45ms) and rebounds slower (tau=220ms).
        let mut filter = BodyMorphViscoelasticFilter::default();
        let mut target = BodyMorphWeights::default();
        target.set_by_name("vaginal_dilate", 1.0);
        let dt = 1.0 / 60.0;
        for _ in 0..6 {
            filter.step(target, dt);
        }
        let peak = filter.current.by_name("vaginal_dilate");
        assert!(peak > 0.80, "fast open should exceed 0.80 in 100 ms, got {peak:.3}");

        let rebound_1 = filter.step(BodyMorphWeights::default(), dt).by_name("vaginal_dilate");
        assert!(
            rebound_1 > peak * 0.85 && rebound_1 < peak,
            "withdrawal should rebound slowly (~92% after 16.7ms), peak={peak:.3}, next={rebound_1:.3}"
        );
        for _ in 0..180 {
            filter.step(BodyMorphWeights::default(), dt);
        }
        assert!(filter.is_settled_zero(), "filter should settle to rest zero after release");
    }
}
