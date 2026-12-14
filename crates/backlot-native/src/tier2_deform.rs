//! Cross-API Tier 2 GPU mesh deformation shader blobs, 64-byte POD ABI, lock-free
//! [`Tier2DeformQueue`], and RAGE skinning buffer interception contract (DirectX 12 DXIL +
//! Vulkan 1.3 SPIR-V, zero static links to `d3d12.lib`, `dxgi.lib`, or `vulkan-1.lib`).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;

use backlot_bridge::{EntityHandle, TickId};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::triple_buffer::{SpmcReadGuard, SpmcSnapshotRing};

/// Pre-compiled DirectX 12 SM 6.0 DXIL compute shader blob (`CSMain`, `numthreads(64,1,1)`).
pub const TIER2_DEFORM_DXIL_BYTES: &[u8] =
    include_bytes!("../shaders/compiled/backlot_tier2_deform.dxil");

/// Pre-compiled Vulkan 1.3 SPIR-V compute shader blob (`CSMain`, `numthreads(64,1,1)`).
pub const TIER2_DEFORM_SPIRV_BYTES: &[u8] =
    include_bytes!("../shaders/compiled/backlot_tier2_deform.spv");

/// Pre-compiled DirectX 12 SM 6.0 DXIL temporal velocity shader blob (`CSMainVelocity`, `numthreads(64,1,1)`).
pub const TIER2_DEFORM_VELOCITY_DXIL_BYTES: &[u8] =
    include_bytes!("../shaders/compiled/backlot_tier2_deform_velocity.dxil");

/// Pre-compiled Vulkan 1.3 SPIR-V temporal velocity shader blob (`CSMainVelocity`, `numthreads(64,1,1)`).
pub const TIER2_DEFORM_VELOCITY_SPIRV_BYTES: &[u8] =
    include_bytes!("../shaders/compiled/backlot_tier2_deform_velocity.spv");

/// Pre-compiled DirectX 12 SM 6.0 DXIL compute shader blob (`CSMainMaterialFeedback`, `numthreads(64,1,1)`).
pub const TIER2_MATERIAL_FEEDBACK_DXIL_BYTES: &[u8] =
    include_bytes!("../shaders/compiled/backlot_tier2_material_feedback.dxil");

/// Pre-compiled Vulkan 1.3 SPIR-V compute shader blob (`CSMainMaterialFeedback`, `numthreads(64,1,1)`).
pub const TIER2_MATERIAL_FEEDBACK_SPIRV_BYTES: &[u8] =
    include_bytes!("../shaders/compiled/backlot_tier2_material_feedback.spv");

/// DXBC container four-byte magic header (`"DXBC"`).
pub const DXIL_CONTAINER_MAGIC: [u8; 4] = *b"DXBC";

/// SPIR-V little-endian four-byte magic header (`0x07230203`).
pub const SPIRV_MAGIC_LE: [u8; 4] = [0x03, 0x02, 0x23, 0x07];

/// SPIR-V word 0 magic constant (`0x07230203`).
pub const SPIRV_MAGIC_U32: u32 = 0x0723_0203;

/// Hard cap on simultaneously deformed scene actors (`<= 8`) keeping GPU cost `< 0.1 ms`.
pub const MAX_TIER2_ACTORS: usize = 8;

/// Maximum deformation primitives evaluated per active actor slot.
pub const MAX_TIER2_PRIMITIVES_PER_ACTOR: usize = 24;

/// Maximum total deformation primitives across all active scene actors (`8 * 24`).
pub const MAX_TIER2_TOTAL_PRIMITIVES: usize = MAX_TIER2_ACTORS * MAX_TIER2_PRIMITIVES_PER_ACTOR;

/// Exact byte size of [`NativeDeformFieldPod`] matching `backlot_stage::DeformFieldPod` and HLSL.
pub const NATIVE_DEFORM_FIELD_POD_BYTES: usize = 64;

/// Exact byte size of [`NativeDeformVertexPod`] matching HLSL `DeformVertexPod`.
pub const NATIVE_DEFORM_VERTEX_POD_BYTES: usize = 32;

/// Exact byte size of [`NativeDeformDispatchParams`] matching HLSL `cbuffer DeformDispatchParams`.
pub const NATIVE_DEFORM_DISPATCH_PARAMS_BYTES: usize = 32;

/// Exact byte size of [`NativeDeformVertexWithTangentPod`] matching HLSL `DeformVertexWithTangentPod`.
pub const NATIVE_DEFORM_VERTEX_WITH_TANGENT_POD_BYTES: usize = 48;

/// Exact byte size of [`NativeDeformMaterialFeedbackPod`] matching HLSL `DeformMaterialFeedbackPod`.
pub const NATIVE_DEFORM_MATERIAL_FEEDBACK_POD_BYTES: usize = 16;

/// Exact byte size of [`NativeMaterialFeedbackDispatchParams`] matching HLSL `MaterialFeedbackDispatchParams`.
pub const NATIVE_MATERIAL_FEEDBACK_DISPATCH_PARAMS_BYTES: usize = 64;

/// Exact byte size of [`NativeDeformVelocityPod`] matching HLSL `RWStructuredBuffer<float4> g_dst_velocity`.
pub const NATIVE_DEFORM_VELOCITY_POD_BYTES: usize = 16;

/// Exact byte size of [`NativeDeformVelocityDispatchParams`] matching HLSL `cbuffer DeformVelocityDispatchParams`.
pub const NATIVE_DEFORM_VELOCITY_DISPATCH_PARAMS_BYTES: usize = 48;

/// Compute shader threadgroup width (`[numthreads(64, 1, 1)]`).
pub const DEFORM_THREADGROUP_SIZE: u32 = 64;

/// Target per-frame GPU compute budget in microseconds (`< 0.1 ms` = `100 us`).
pub const TARGET_GPU_BUDGET_US: u32 = 100;

/// Default maximum total vertex displacement in meters (`65 mm`).
pub const DEFAULT_MAX_DISPLACEMENT_M: f32 = 0.065;

/// Default tangent-frame finite-difference step in meters (`2 mm`).
pub const DEFAULT_NORMAL_EPS_M: f32 = 0.002;

/// Shader binary container validation failure.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ShaderBlobError {
    #[error("shader blob too small: expected at least {min_bytes} bytes, got {actual_bytes}")]
    TooSmall { min_bytes: usize, actual_bytes: usize },
    #[error("invalid DXIL/DXBC container magic bytes: {found:?}")]
    InvalidDxilMagic { found: [u8; 4] },
    #[error("DXBC container header size mismatch: header reports {declared} bytes, actual {actual}")]
    DxilSizeMismatch { declared: u32, actual: usize },
    #[error("DXBC container has no valid DXIL/ILDB shader part")]
    MissingDxilPart,
    #[error("SPIR-V binary length {actual_bytes} is not 4-byte word aligned")]
    UnalignedSpirv { actual_bytes: usize },
    #[error("invalid SPIR-V magic word: expected 0x07230203, got 0x{found:08X}")]
    InvalidSpirvMagic { found: u32 },
    #[error("invalid SPIR-V header id bound (0) or non-zero schema ({schema})")]
    InvalidSpirvHeader { id_bound: u32, schema: u32 },
}

/// Verified metadata parsed from a DXIL/DXBC shader container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DxilBlobInfo {
    pub byte_len: usize,
    pub part_count: u32,
    pub has_dxil_part: bool,
}

/// Verified metadata parsed from a SPIR-V shader binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpirvBlobInfo {
    pub byte_len: usize,
    pub word_count: usize,
    pub version_major: u8,
    pub version_minor: u8,
    pub id_bound: u32,
}

/// Validate a compiled DirectX 12 DXIL (`DXBC`) container blob without linking any DX12 DLLs.
pub fn validate_dxil_blob(bytes: &[u8]) -> Result<DxilBlobInfo, ShaderBlobError> {
    if bytes.len() < 32 {
        return Err(ShaderBlobError::TooSmall {
            min_bytes: 32,
            actual_bytes: bytes.len(),
        });
    }
    let magic = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if magic != DXIL_CONTAINER_MAGIC {
        return Err(ShaderBlobError::InvalidDxilMagic { found: magic });
    }
    let declared_size = read_u32_le_slice(bytes, 24);
    if declared_size as usize != bytes.len() {
        return Err(ShaderBlobError::DxilSizeMismatch {
            declared: declared_size,
            actual: bytes.len(),
        });
    }
    let part_count = read_u32_le_slice(bytes, 28);
    let offset_table_end = 32usize.saturating_add((part_count as usize).saturating_mul(4));
    if part_count == 0 || offset_table_end > bytes.len() {
        return Err(ShaderBlobError::MissingDxilPart);
    }

    let mut has_dxil_part = false;
    for i in 0..part_count as usize {
        let part_off = read_u32_le_slice(bytes, 32 + i * 4) as usize;
        if part_off.saturating_add(8) <= bytes.len() {
            let tag = &bytes[part_off..part_off + 4];
            if tag == b"DXIL" || tag == b"ILDB" {
                has_dxil_part = true;
                break;
            }
        }
    }
    if !has_dxil_part {
        return Err(ShaderBlobError::MissingDxilPart);
    }

    Ok(DxilBlobInfo {
        byte_len: bytes.len(),
        part_count,
        has_dxil_part,
    })
}

/// Validate a compiled Vulkan SPIR-V shader binary without linking `vulkan-1.lib`.
pub fn validate_spirv_blob(bytes: &[u8]) -> Result<SpirvBlobInfo, ShaderBlobError> {
    if bytes.len() < 20 {
        return Err(ShaderBlobError::TooSmall {
            min_bytes: 20,
            actual_bytes: bytes.len(),
        });
    }
    if !bytes.len().is_multiple_of(4) {
        return Err(ShaderBlobError::UnalignedSpirv {
            actual_bytes: bytes.len(),
        });
    }
    let magic = read_u32_le_slice(bytes, 0);
    if magic != SPIRV_MAGIC_U32 {
        return Err(ShaderBlobError::InvalidSpirvMagic { found: magic });
    }
    let version = read_u32_le_slice(bytes, 4);
    let version_major = ((version >> 16) & 0xFF) as u8;
    let version_minor = ((version >> 8) & 0xFF) as u8;
    let id_bound = read_u32_le_slice(bytes, 12);
    let schema = read_u32_le_slice(bytes, 16);
    if id_bound == 0 || schema != 0 {
        return Err(ShaderBlobError::InvalidSpirvHeader { id_bound, schema });
    }

    Ok(SpirvBlobInfo {
        byte_len: bytes.len(),
        word_count: bytes.len() / 4,
        version_major,
        version_minor,
        id_bound,
    })
}

/// Exact 64-byte ABI-matched deformation primitive matching `backlot_stage::DeformFieldPod`
/// and HLSL `struct DeformFieldPod` (`backlot_tier2_deform.hlsl`).
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeDeformFieldPod {
    pub center_world: [f32; 3], // offset 0..12
    pub radius_m: f32,          // offset 12..16
    pub axis_world: [f32; 3],   // offset 16..28
    pub strength_m: f32,        // offset 28..32
    pub aux_vec: [f32; 3],      // offset 32..44
    pub falloff_pow: f32,       // offset 44..48
    pub kind: u32,              // offset 48..52
    pub actor_slot: u32,        // offset 52..56
    pub region_mask: u32,       // offset 56..60
    pub flags: u32,             // offset 60..64
}

const _: () = {
    assert!(core::mem::size_of::<NativeDeformFieldPod>() == NATIVE_DEFORM_FIELD_POD_BYTES);
    assert!(core::mem::align_of::<NativeDeformFieldPod>() == 16);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, center_world) == 0);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, radius_m) == 12);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, axis_world) == 16);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, strength_m) == 28);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, aux_vec) == 32);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, falloff_pow) == 44);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, kind) == 48);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, actor_slot) == 52);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, region_mask) == 56);
    assert!(core::mem::offset_of!(NativeDeformFieldPod, flags) == 60);
};

impl Default for NativeDeformFieldPod {
    fn default() -> Self {
        Self {
            center_world: [0.0, 0.0, 0.0],
            radius_m: 0.05,
            axis_world: [0.0, 1.0, 0.0],
            strength_m: 0.0,
            aux_vec: [0.0, 0.0, 0.0],
            falloff_pow: 2.0,
            kind: 0,
            actor_slot: 0,
            region_mask: 0xFFFF_FFFF,
            flags: 0,
        }
    }
}

impl NativeDeformFieldPod {
    /// Serialize into the exact 64-byte GPU structured buffer layout (pure safe Rust, LE).
    pub fn to_bytes(&self) -> [u8; NATIVE_DEFORM_FIELD_POD_BYTES] {
        let mut out = [0u8; NATIVE_DEFORM_FIELD_POD_BYTES];
        write_f32_le(&mut out, 0, self.center_world[0]);
        write_f32_le(&mut out, 4, self.center_world[1]);
        write_f32_le(&mut out, 8, self.center_world[2]);
        write_f32_le(&mut out, 12, self.radius_m);
        write_f32_le(&mut out, 16, self.axis_world[0]);
        write_f32_le(&mut out, 20, self.axis_world[1]);
        write_f32_le(&mut out, 24, self.axis_world[2]);
        write_f32_le(&mut out, 28, self.strength_m);
        write_f32_le(&mut out, 32, self.aux_vec[0]);
        write_f32_le(&mut out, 36, self.aux_vec[1]);
        write_f32_le(&mut out, 40, self.aux_vec[2]);
        write_f32_le(&mut out, 44, self.falloff_pow);
        write_u32_le(&mut out, 48, self.kind);
        write_u32_le(&mut out, 52, self.actor_slot);
        write_u32_le(&mut out, 56, self.region_mask);
        write_u32_le(&mut out, 60, self.flags);
        out
    }

    /// Deserialize from the exact 64-byte GPU structured buffer layout (pure safe Rust, LE).
    pub fn from_bytes(bytes: &[u8; NATIVE_DEFORM_FIELD_POD_BYTES]) -> Self {
        Self {
            center_world: [
                read_f32_le_slice(bytes, 0),
                read_f32_le_slice(bytes, 4),
                read_f32_le_slice(bytes, 8),
            ],
            radius_m: read_f32_le_slice(bytes, 12),
            axis_world: [
                read_f32_le_slice(bytes, 16),
                read_f32_le_slice(bytes, 20),
                read_f32_le_slice(bytes, 24),
            ],
            strength_m: read_f32_le_slice(bytes, 28),
            aux_vec: [
                read_f32_le_slice(bytes, 32),
                read_f32_le_slice(bytes, 36),
                read_f32_le_slice(bytes, 40),
            ],
            falloff_pow: read_f32_le_slice(bytes, 44),
            kind: read_u32_le_slice(bytes, 48),
            actor_slot: read_u32_le_slice(bytes, 52),
            region_mask: read_u32_le_slice(bytes, 56),
            flags: read_u32_le_slice(bytes, 60),
        }
    }
}

/// Exact 32-byte vertex layout matching HLSL `struct DeformVertexPod`.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeDeformVertexPod {
    pub pos: [f32; 3],    // offset 0..12
    pub pad0: f32,        // offset 12..16
    pub normal: [f32; 3], // offset 16..28
    pub pad1: f32,        // offset 28..32
}

const _: () = {
    assert!(core::mem::size_of::<NativeDeformVertexPod>() == NATIVE_DEFORM_VERTEX_POD_BYTES);
    assert!(core::mem::align_of::<NativeDeformVertexPod>() == 16);
    assert!(core::mem::offset_of!(NativeDeformVertexPod, pos) == 0);
    assert!(core::mem::offset_of!(NativeDeformVertexPod, pad0) == 12);
    assert!(core::mem::offset_of!(NativeDeformVertexPod, normal) == 16);
    assert!(core::mem::offset_of!(NativeDeformVertexPod, pad1) == 28);
};

impl NativeDeformVertexPod {
    /// Construct a 32-byte GPU vertex storing `region_mask` in `pad0` and `material_id` in `pad1`.
    #[inline]
    pub const fn with_region_and_material(
        pos: [f32; 3],
        normal: [f32; 3],
        region_mask: u32,
        material_id: u32,
    ) -> Self {
        Self {
            pos,
            pad0: f32::from_bits(region_mask),
            normal,
            pad1: f32::from_bits(material_id),
        }
    }

    /// Decode the bit-packed anatomical `region_mask` from `pad0`.
    #[inline]
    pub const fn region_mask(&self) -> u32 {
        self.pad0.to_bits()
    }

    /// Decode the bit-packed `material_id` from `pad1`.
    #[inline]
    pub const fn material_id(&self) -> u32 {
        self.pad1.to_bits()
    }
}

/// 48-byteskinned vertex + tangent POD matching HLSL `DeformVertexWithTangentPod`.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeDeformVertexWithTangentPod {
    pub pos: [f32; 3],     // offset 0..12
    pub pad0: f32,         // offset 12..16
    pub normal: [f32; 3],  // offset 16..28
    pub pad1: f32,         // offset 28..32
    pub tangent: [f32; 4], // offset 32..48
}

const _: () = {
    assert!(
        core::mem::size_of::<NativeDeformVertexWithTangentPod>()
            == NATIVE_DEFORM_VERTEX_WITH_TANGENT_POD_BYTES
    );
    assert!(core::mem::align_of::<NativeDeformVertexWithTangentPod>() == 16);
    assert!(core::mem::offset_of!(NativeDeformVertexWithTangentPod, pos) == 0);
    assert!(core::mem::offset_of!(NativeDeformVertexWithTangentPod, pad0) == 12);
    assert!(core::mem::offset_of!(NativeDeformVertexWithTangentPod, normal) == 16);
    assert!(core::mem::offset_of!(NativeDeformVertexWithTangentPod, pad1) == 28);
    assert!(core::mem::offset_of!(NativeDeformVertexWithTangentPod, tangent) == 32);
};

/// 16-byte per-vertex strain & thermal feedback output matching HLSL `DeformMaterialFeedbackPod`.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeDeformMaterialFeedbackPod {
    pub strain_heat: [f32; 4], // .x=stretch_blanch, .y=compression_crease, .z=heat_flush, .w=moisture_sheen
}

const _: () = {
    assert!(
        core::mem::size_of::<NativeDeformMaterialFeedbackPod>()
            == NATIVE_DEFORM_MATERIAL_FEEDBACK_POD_BYTES
    );
    assert!(core::mem::align_of::<NativeDeformMaterialFeedbackPod>() == 16);
    assert!(core::mem::offset_of!(NativeDeformMaterialFeedbackPod, strain_heat) == 0);
};

/// Exact 64-byte constant buffer matching HLSL `cbuffer MaterialFeedbackDispatchParams`.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeMaterialFeedbackDispatchParams {
    pub actor_slot: u32,          // offset 0..4
    pub primitive_offset: u32,    // offset 4..8
    pub primitive_count: u32,     // offset 8..12
    pub vertex_count: u32,        // offset 12..16
    pub region_mask_filter: u32,  // offset 16..20
    pub max_displacement_m: f32,  // offset 20..24
    pub normal_eps_m: f32,        // offset 24..28
    pub flags: u32,               // offset 28..32
    pub heat_moisture: [f32; 4],  // offset 32..48 (.x=heat, .y=moisture, .z=env_wetness, .w=preserve_flag)
    pub gains: [f32; 4],          // offset 48..64 (.x=blanch, .y=flush, .z=moisture, .w=wrinkle)
}

const _: () = {
    assert!(
        core::mem::size_of::<NativeMaterialFeedbackDispatchParams>()
            == NATIVE_MATERIAL_FEEDBACK_DISPATCH_PARAMS_BYTES
    );
    assert!(core::mem::align_of::<NativeMaterialFeedbackDispatchParams>() == 16);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, actor_slot) == 0);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, primitive_offset) == 4);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, primitive_count) == 8);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, vertex_count) == 12);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, region_mask_filter) == 16);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, max_displacement_m) == 20);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, normal_eps_m) == 24);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, flags) == 28);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, heat_moisture) == 32);
    assert!(core::mem::offset_of!(NativeMaterialFeedbackDispatchParams, gains) == 48);
};

impl Default for NativeMaterialFeedbackDispatchParams {
    fn default() -> Self {
        Self {
            actor_slot: 0,
            primitive_offset: 0,
            primitive_count: 0,
            vertex_count: 0,
            region_mask_filter: 0xFFFF_FFFF,
            max_displacement_m: DEFAULT_MAX_DISPLACEMENT_M,
            normal_eps_m: DEFAULT_NORMAL_EPS_M,
            flags: 0,
            heat_moisture: [0.0, 0.0, 0.0, 1.0],
            gains: [0.35, 0.45, 0.40, 0.30],
        }
    }
}

/// Exact 32-byte constant buffer matching HLSL `cbuffer DeformDispatchParams`.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeDeformDispatchParams {
    pub actor_slot: u32,         // offset 0..4
    pub primitive_offset: u32,   // offset 4..8
    pub primitive_count: u32,    // offset 8..12
    pub vertex_count: u32,       // offset 12..16
    pub region_mask_filter: u32, // offset 16..20
    pub max_displacement_m: f32, // offset 20..24
    pub normal_eps_m: f32,       // offset 24..28
    pub flags: u32,              // offset 28..32
}

const _: () = {
    assert!(
        core::mem::size_of::<NativeDeformDispatchParams>() == NATIVE_DEFORM_DISPATCH_PARAMS_BYTES
    );
    assert!(core::mem::align_of::<NativeDeformDispatchParams>() == 16);
    assert!(core::mem::offset_of!(NativeDeformDispatchParams, actor_slot) == 0);
    assert!(core::mem::offset_of!(NativeDeformDispatchParams, primitive_offset) == 4);
    assert!(core::mem::offset_of!(NativeDeformDispatchParams, primitive_count) == 8);
    assert!(core::mem::offset_of!(NativeDeformDispatchParams, vertex_count) == 12);
    assert!(core::mem::offset_of!(NativeDeformDispatchParams, region_mask_filter) == 16);
    assert!(core::mem::offset_of!(NativeDeformDispatchParams, max_displacement_m) == 20);
    assert!(core::mem::offset_of!(NativeDeformDispatchParams, normal_eps_m) == 24);
    assert!(core::mem::offset_of!(NativeDeformDispatchParams, flags) == 28);
};

impl Default for NativeDeformDispatchParams {
    fn default() -> Self {
        Self {
            actor_slot: 0,
            primitive_offset: 0,
            primitive_count: 0,
            vertex_count: 0,
            region_mask_filter: 0xFFFF_FFFF,
            max_displacement_m: DEFAULT_MAX_DISPLACEMENT_M,
            normal_eps_m: DEFAULT_NORMAL_EPS_M,
            flags: 0,
        }
    }
}

impl NativeDeformDispatchParams {
    /// Serialize into the exact 32-byte constant buffer layout (pure safe Rust, LE).
    pub fn to_bytes(&self) -> [u8; NATIVE_DEFORM_DISPATCH_PARAMS_BYTES] {
        let mut out = [0u8; NATIVE_DEFORM_DISPATCH_PARAMS_BYTES];
        write_u32_le(&mut out, 0, self.actor_slot);
        write_u32_le(&mut out, 4, self.primitive_offset);
        write_u32_le(&mut out, 8, self.primitive_count);
        write_u32_le(&mut out, 12, self.vertex_count);
        write_u32_le(&mut out, 16, self.region_mask_filter);
        write_f32_le(&mut out, 20, self.max_displacement_m);
        write_f32_le(&mut out, 24, self.normal_eps_m);
        write_u32_le(&mut out, 28, self.flags);
        out
    }
}

/// 16-byte per-vertex temporal displacement velocity output matching HLSL `float4`
/// (`d_curr - d_prev` in `.xyz`, scalar magnitude in `.w`) for RAGE TAA/DLSS velocity injection.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct NativeDeformVelocityPod {
    pub delta_world: [f32; 3], // offset 0..12
    pub magnitude_m: f32,      // offset 12..16
}

const _: () = {
    assert!(core::mem::size_of::<NativeDeformVelocityPod>() == NATIVE_DEFORM_VELOCITY_POD_BYTES);
    assert!(core::mem::align_of::<NativeDeformVelocityPod>() == 16);
    assert!(core::mem::offset_of!(NativeDeformVelocityPod, delta_world) == 0);
    assert!(core::mem::offset_of!(NativeDeformVelocityPod, magnitude_m) == 12);
};

/// Exact 48-byte constant buffer matching HLSL `cbuffer DeformVelocityDispatchParams` (`CSMainVelocity`).
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeDeformVelocityDispatchParams {
    pub actor_slot: u32,            // offset 0..4
    pub primitive_offset: u32,      // offset 4..8
    pub primitive_count: u32,       // offset 8..12
    pub prev_primitive_offset: u32, // offset 12..16
    pub prev_primitive_count: u32,  // offset 16..20
    pub vertex_count: u32,          // offset 20..24
    pub region_mask_filter: u32,    // offset 24..28
    pub max_displacement_m: f32,    // offset 28..32
    pub normal_eps_m: f32,          // offset 32..36
    pub flags: u32,                 // offset 36..40
    pub _pad0: u32,                 // offset 40..44
    pub _pad1: u32,                 // offset 44..48
}

const _: () = {
    assert!(
        core::mem::size_of::<NativeDeformVelocityDispatchParams>()
            == NATIVE_DEFORM_VELOCITY_DISPATCH_PARAMS_BYTES
    );
    assert!(core::mem::align_of::<NativeDeformVelocityDispatchParams>() == 16);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, actor_slot) == 0);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, primitive_offset) == 4);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, primitive_count) == 8);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, prev_primitive_offset) == 12);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, prev_primitive_count) == 16);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, vertex_count) == 20);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, region_mask_filter) == 24);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, max_displacement_m) == 28);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, normal_eps_m) == 32);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, flags) == 36);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, _pad0) == 40);
    assert!(core::mem::offset_of!(NativeDeformVelocityDispatchParams, _pad1) == 44);
};

impl Default for NativeDeformVelocityDispatchParams {
    fn default() -> Self {
        Self {
            actor_slot: 0,
            primitive_offset: 0,
            primitive_count: 0,
            prev_primitive_offset: 0,
            prev_primitive_count: 0,
            vertex_count: 0,
            region_mask_filter: 0xFFFF_FFFF,
            max_displacement_m: DEFAULT_MAX_DISPLACEMENT_M,
            normal_eps_m: DEFAULT_NORMAL_EPS_M,
            flags: 0,
            _pad0: 0,
            _pad1: 0,
        }
    }
}

impl NativeDeformVelocityDispatchParams {
    /// Serialize into the exact 48-byte constant buffer layout (pure safe Rust, LE).
    pub fn to_bytes(&self) -> [u8; NATIVE_DEFORM_VELOCITY_DISPATCH_PARAMS_BYTES] {
        let mut out = [0u8; NATIVE_DEFORM_VELOCITY_DISPATCH_PARAMS_BYTES];
        write_u32_le(&mut out, 0, self.actor_slot);
        write_u32_le(&mut out, 4, self.primitive_offset);
        write_u32_le(&mut out, 8, self.primitive_count);
        write_u32_le(&mut out, 12, self.prev_primitive_offset);
        write_u32_le(&mut out, 16, self.prev_primitive_count);
        write_u32_le(&mut out, 20, self.vertex_count);
        write_u32_le(&mut out, 24, self.region_mask_filter);
        write_f32_le(&mut out, 28, self.max_displacement_m);
        write_f32_le(&mut out, 32, self.normal_eps_m);
        write_u32_le(&mut out, 36, self.flags);
        write_u32_le(&mut out, 40, self._pad0);
        write_u32_le(&mut out, 44, self._pad1);
        out
    }
}

/// Active graphics backend executing Tier 2 vertex deformation compute dispatches.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Tier2GraphicsBackend {
    #[default]
    None = 0,
    DirectX12 = 1,
    Vulkan = 2,
    CpuReference = 3,
}

impl Tier2GraphicsBackend {
    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::DirectX12,
            2 => Self::Vulkan,
            3 => Self::CpuReference,
            _ => Self::None,
        }
    }
}

/// Per-actor native binding entry inside [`Tier2DeformSnapshot`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier2ActorBinding {
    pub actor: EntityHandle,
    pub actor_slot: u32,
    /// Native RAGE entity pointer (`CPed*`) when available, or `0` in headless/mock sessions.
    pub actor_entity_ptr: u64,
    /// Optional RAGE skinning vertex buffer / drawable identity hash (`0` if unbound).
    pub vertex_buffer_hash: u64,
    /// Contiguous start index inside [`Tier2DeformSnapshot::primitives`].
    pub primitive_offset: u32,
    /// Number of primitives for this actor (`<= MAX_TIER2_PRIMITIVES_PER_ACTOR`).
    pub primitive_count: u32,
    /// Bitmask of regions already covered by Tier 1 helper bones.
    pub tier1_region_mask: u32,
}

/// Per-frame GPU dispatch budget and activity telemetry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier2BudgetTelemetry {
    pub active_actor_count: u32,
    pub total_primitive_count: u32,
    pub total_vertices_deformed: u32,
    pub total_dispatch_groups: u32,
    pub estimated_gpu_us: u32,
    pub within_budget: bool,
}

/// Reusable, fixed-capacity double-buffered per-frame deformation snapshot published tear-free
/// across threads (`curr` + `prev` primitives for TAA/DLSS temporal velocity compensation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tier2DeformSnapshot {
    pub tick: TickId,
    pub backend: Tier2GraphicsBackend,
    pub actors: Vec<Tier2ActorBinding>,
    pub primitives: Vec<NativeDeformFieldPod>,
    /// Previous tick identifier used for TAA/DLSS `d_curr - d_prev` velocity synthesis.
    #[serde(default)]
    pub prev_tick: TickId,
    /// Previous tick actor primitive slices indexed by `actor_slot` / `actor_entity_ptr` / `actor`.
    #[serde(default)]
    pub prev_actors: Vec<Tier2ActorBinding>,
    /// Contiguous previous-tick deformation primitives for temporal velocity compute (`CSMainVelocity`).
    #[serde(default)]
    pub prev_primitives: Vec<NativeDeformFieldPod>,
    pub telemetry: Tier2BudgetTelemetry,
}

impl Default for Tier2DeformSnapshot {
    fn default() -> Self {
        Self::with_fixed_capacity()
    }
}

impl Tier2DeformSnapshot {
    /// Allocate a snapshot pre-sized to full Tier 2 capacity (`8` actors, `192` primitives) so
    /// SPMC ring publication performs zero heap allocations on steady-state frames.
    pub fn with_fixed_capacity() -> Self {
        Self {
            tick: 0,
            backend: Tier2GraphicsBackend::None,
            actors: Vec::with_capacity(MAX_TIER2_ACTORS),
            primitives: Vec::with_capacity(MAX_TIER2_TOTAL_PRIMITIVES),
            prev_tick: 0,
            prev_actors: Vec::with_capacity(MAX_TIER2_ACTORS),
            prev_primitives: Vec::with_capacity(MAX_TIER2_TOTAL_PRIMITIVES),
            telemetry: Tier2BudgetTelemetry {
                within_budget: true,
                ..Default::default()
            },
        }
    }

    /// Clear current and previous buffers for `tick` while preserving pre-allocated vector capacity.
    pub fn clear_for_tick(&mut self, tick: TickId, backend: Tier2GraphicsBackend) {
        self.tick = tick;
        self.backend = backend;
        self.actors.clear();
        self.primitives.clear();
        self.prev_tick = 0;
        self.prev_actors.clear();
        self.prev_primitives.clear();
        self.telemetry = Tier2BudgetTelemetry {
            within_budget: true,
            ..Default::default()
        };
    }

    /// Populate previous-frame primitives for temporal TAA/DLSS velocity computation without
    /// allocating when backing capacity is already sized to `MAX_TIER2_*`.
    pub fn set_previous_frame(
        &mut self,
        prev_tick: TickId,
        prev_actors: &[Tier2ActorBinding],
        prev_primitives: &[NativeDeformFieldPod],
    ) {
        self.prev_tick = prev_tick;
        self.prev_actors.clear();
        self.prev_actors
            .extend_from_slice(&prev_actors[..prev_actors.len().min(MAX_TIER2_ACTORS)]);
        self.prev_primitives.clear();
        self.prev_primitives
            .extend_from_slice(&prev_primitives[..prev_primitives.len().min(MAX_TIER2_TOTAL_PRIMITIVES)]);
    }

    /// Copy `src` into `self` reusing backing allocations cleanly (zero heap allocation when
    /// capacities already hold `MAX_TIER2_ACTORS` / `MAX_TIER2_TOTAL_PRIMITIVES`).
    pub fn copy_from_reusing_capacity(&mut self, src: &Self) {
        self.tick = src.tick;
        self.backend = src.backend;
        self.actors.clear();
        self.actors
            .extend_from_slice(&src.actors[..src.actors.len().min(MAX_TIER2_ACTORS)]);
        self.primitives.clear();
        self.primitives.extend_from_slice(
            &src.primitives[..src.primitives.len().min(MAX_TIER2_TOTAL_PRIMITIVES)],
        );
        self.prev_tick = src.prev_tick;
        self.prev_actors.clear();
        self.prev_actors
            .extend_from_slice(&src.prev_actors[..src.prev_actors.len().min(MAX_TIER2_ACTORS)]);
        self.prev_primitives.clear();
        self.prev_primitives.extend_from_slice(
            &src.prev_primitives[..src.prev_primitives.len().min(MAX_TIER2_TOTAL_PRIMITIVES)],
        );
        self.telemetry = src.telemetry;
    }

    /// Append one active scene actor and its contiguous slice of deformation primitives.
    ///
    /// Strictly enforces `<= MAX_TIER2_ACTORS` (`8`), `<= MAX_TIER2_PRIMITIVES_PER_ACTOR` (`24`),
    /// and `<= MAX_TIER2_TOTAL_PRIMITIVES` (`192`). Returns the assigned `actor_slot` on success.
    pub fn push_actor_primitives(
        &mut self,
        mut binding: Tier2ActorBinding,
        actor_primitives: &[NativeDeformFieldPod],
    ) -> Option<u32> {
        if self.actors.len() >= MAX_TIER2_ACTORS {
            return None;
        }
        let slot = self.actors.len() as u32;
        let offset = self.primitives.len() as u32;
        let room = MAX_TIER2_TOTAL_PRIMITIVES.saturating_sub(self.primitives.len());
        let take_n = actor_primitives
            .len()
            .min(MAX_TIER2_PRIMITIVES_PER_ACTOR)
            .min(room);

        for prim in &actor_primitives[..take_n] {
            let mut p = *prim;
            p.actor_slot = slot;
            self.primitives.push(p);
        }

        binding.actor_slot = slot;
        binding.primitive_offset = offset;
        binding.primitive_count = take_n as u32;
        self.actors.push(binding);

        self.telemetry.active_actor_count = self.actors.len() as u32;
        self.telemetry.total_primitive_count = self.primitives.len() as u32;
        Some(slot)
    }

    /// Borrow the contiguous primitive slice owned by `actor_slot`.
    pub fn primitives_for_slot(&self, actor_slot: u32) -> &[NativeDeformFieldPod] {
        let Some(binding) = self.actors.get(actor_slot as usize) else {
            return &[];
        };
        let start = binding.primitive_offset as usize;
        let end = start
            .saturating_add(binding.primitive_count as usize)
            .min(self.primitives.len());
        if start <= end {
            &self.primitives[start..end]
        } else {
            &[]
        }
    }

    /// Look up an active scene actor binding by RAGE entity pointer (`actor_entity_ptr != 0`).
    pub fn find_actor_by_entity_ptr(&self, actor_entity_ptr: u64) -> Option<&Tier2ActorBinding> {
        if actor_entity_ptr == 0 {
            return None;
        }
        let mut matches = self
            .actors
            .iter()
            .filter(|a| a.actor_entity_ptr == actor_entity_ptr);
        let actor = matches.next()?;
        matches.next().is_none().then_some(actor)
    }

    /// Diagnostic lookup only. Even a unique scene VB can be shared by a bystander.
    pub fn find_actor_by_vertex_buffer_hash(
        &self,
        vertex_buffer_hash: u64,
    ) -> Option<&Tier2ActorBinding> {
        if vertex_buffer_hash == 0 {
            return None;
        }
        let mut matches = self
            .actors
            .iter()
            .filter(|a| a.vertex_buffer_hash == vertex_buffer_hash);
        let actor = matches.next()?;
        matches.next().is_none().then_some(actor)
    }

    fn draw_owner(&self, candidate: &SkinningBufferCandidate) -> Option<&Tier2ActorBinding> {
        let owner = self.find_actor_by_entity_ptr(candidate.actor_entity_ptr)?;
        if candidate.vertex_buffer_hash == 0
            || owner.vertex_buffer_hash != candidate.vertex_buffer_hash
            || self.actors.iter().any(|other| {
                other.actor_entity_ptr != owner.actor_entity_ptr
                    && (other.actor.raw == owner.actor.raw || other.actor_slot == owner.actor_slot)
            })
        {
            return None;
        }
        Some(owner)
    }

    /// Look up a previous-frame actor binding by RAGE entity pointer (`actor_entity_ptr != 0`).
    pub fn find_prev_actor_by_entity_ptr(
        &self,
        actor_entity_ptr: u64,
    ) -> Option<&Tier2ActorBinding> {
        if actor_entity_ptr == 0 {
            return None;
        }
        let mut matches = self
            .prev_actors
            .iter()
            .filter(|a| a.actor_entity_ptr == actor_entity_ptr);
        let actor = matches.next()?;
        matches.next().is_none().then_some(actor)
    }

    /// Look up a previous-frame actor binding by `EntityHandle`.
    pub fn find_prev_actor_by_handle(&self, actor: EntityHandle) -> Option<&Tier2ActorBinding> {
        if !actor.is_valid() {
            return None;
        }
        self.prev_actors.iter().find(|a| a.actor == actor)
    }

    /// Borrow the contiguous previous-frame primitive slice owned by `prev_binding`.
    pub fn prev_primitives_for_binding(&self, prev_binding: &Tier2ActorBinding) -> &[NativeDeformFieldPod] {
        let start = prev_binding.primitive_offset as usize;
        let end = start
            .saturating_add(prev_binding.primitive_count as usize)
            .min(self.prev_primitives.len());
        if start <= end {
            &self.prev_primitives[start..end]
        } else {
            &[]
        }
    }
}

/// Wait-free, SEH-safe SPMC mailbox transferring Tier 2 deformation snapshots from the simulation
/// thread to DX12 / Vulkan render hooks without ever blocking or allocating on hot frames.
#[derive(Debug)]
pub struct Tier2DeformQueue {
    snapshots: SpmcSnapshotRing<Tier2DeformSnapshot, 4>,
    active_backend: AtomicU8,
    dx12_pipeline_ready: AtomicBool,
    vulkan_pipeline_ready: AtomicBool,
    hook_installed: AtomicBool,
    dispatches_completed: AtomicU64,
    last_consumed_tick: AtomicU64,
    last_active_actors: AtomicU32,
    last_vertices_deformed: AtomicU32,
    last_estimated_gpu_us: AtomicU32,
}

impl Default for Tier2DeformQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl Tier2DeformQueue {
    /// Construct a new lock-free [`Tier2DeformQueue`] with 4 pre-allocated SPMC snapshot slots.
    pub fn new() -> Self {
        Self {
            snapshots: SpmcSnapshotRing::new(Tier2DeformSnapshot::with_fixed_capacity),
            active_backend: AtomicU8::new(Tier2GraphicsBackend::None as u8),
            dx12_pipeline_ready: AtomicBool::new(false),
            vulkan_pipeline_ready: AtomicBool::new(false),
            hook_installed: AtomicBool::new(false),
            dispatches_completed: AtomicU64::new(0),
            last_consumed_tick: AtomicU64::new(0),
            last_active_actors: AtomicU32::new(0),
            last_vertices_deformed: AtomicU32::new(0),
            last_estimated_gpu_us: AtomicU32::new(0),
        }
    }

    /// Returns `true` once at least one deformation snapshot has been published.
    #[inline]
    pub fn has_published(&self) -> bool {
        self.snapshots.has_published()
    }

    /// Copy `src` into a free SPMC ring slot without heap allocation on steady-state frames.
    pub fn publish_snapshot(&self, src: &Tier2DeformSnapshot) -> bool {
        self.snapshots.publish_with(|dst| {
            dst.copy_from_reusing_capacity(src);
        })
    }

    /// Populate a free SPMC ring slot directly in place and publish atomically.
    pub fn publish_with(&self, f: impl FnOnce(&mut Tier2DeformSnapshot)) -> bool {
        self.snapshots.publish_with(f)
    }

    /// Acquire a wait-free RAII reader pin on the latest snapshot.
    ///
    /// Always acquire and drop this guard **outside** any `seh::try_seh` closure so an access
    /// violation inside raw graphics hook code can never skip `Drop` or leak a reader count.
    #[inline]
    pub fn acquire_snapshot(&self) -> SpmcReadGuard<'_, Tier2DeformSnapshot, 4> {
        self.snapshots.acquire_slot()
    }

    /// Read the latest published deformation snapshot on any render thread without blocking.
    pub fn consume_latest<R>(&self, f: impl FnOnce(&Tier2DeformSnapshot, bool) -> R) -> Option<R> {
        self.snapshots.consume_latest(|snap, fresh| {
            self.last_consumed_tick.store(snap.tick, Ordering::Release);
            self.last_active_actors
                .store(snap.actors.len() as u32, Ordering::Release);
            f(snap, fresh)
        })
    }

    /// Record completed GPU compute dispatch telemetry from the DX12 or Vulkan render hook.
    pub fn record_gpu_dispatch(
        &self,
        tick: TickId,
        active_actors: u32,
        vertices_deformed: u32,
        estimated_gpu_us: u32,
    ) {
        self.dispatches_completed.fetch_add(1, Ordering::Relaxed);
        self.last_consumed_tick.store(tick, Ordering::Release);
        self.last_active_actors
            .store(active_actors, Ordering::Release);
        self.last_vertices_deformed
            .store(vertices_deformed, Ordering::Release);
        self.last_estimated_gpu_us
            .store(estimated_gpu_us, Ordering::Release);
    }

    #[inline]
    pub fn active_readers_total(&self) -> u32 {
        self.snapshots.active_readers_total()
    }

    #[inline]
    pub fn set_active_backend(&self, backend: Tier2GraphicsBackend) {
        self.active_backend.store(backend as u8, Ordering::Release);
    }

    #[inline]
    pub fn active_backend(&self) -> Tier2GraphicsBackend {
        Tier2GraphicsBackend::from_u8(self.active_backend.load(Ordering::Acquire))
    }

    #[inline]
    pub fn set_dx12_pipeline_ready(&self, ready: bool) {
        self.dx12_pipeline_ready.store(ready, Ordering::Release);
    }

    #[inline]
    pub fn is_dx12_pipeline_ready(&self) -> bool {
        self.dx12_pipeline_ready.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_vulkan_pipeline_ready(&self, ready: bool) {
        self.vulkan_pipeline_ready.store(ready, Ordering::Release);
    }

    #[inline]
    pub fn is_vulkan_pipeline_ready(&self) -> bool {
        self.vulkan_pipeline_ready.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_hook_installed(&self, installed: bool) {
        self.hook_installed.store(installed, Ordering::Release);
    }

    #[inline]
    pub fn is_hook_installed(&self) -> bool {
        self.hook_installed.load(Ordering::Acquire)
    }

    #[inline]
    pub fn dispatches_completed(&self) -> u64 {
        self.dispatches_completed.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_consumed_tick(&self) -> u64 {
        self.last_consumed_tick.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_active_actors(&self) -> u32 {
        self.last_active_actors.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_vertices_deformed(&self) -> u32 {
        self.last_vertices_deformed.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_estimated_gpu_us(&self) -> u32 {
        self.last_estimated_gpu_us.load(Ordering::Acquire)
    }
}

static GLOBAL_DEFORM_QUEUE: OnceLock<Tier2DeformQueue> = OnceLock::new();

/// Process-wide wait-free Tier 2 deformation mailbox shared between the simulation thread and
/// DX12/Vulkan skinning compute hooks.
pub fn global_deform_queue() -> &'static Tier2DeformQueue {
    GLOBAL_DEFORM_QUEUE.get_or_init(Tier2DeformQueue::new)
}

/// Candidate skinned vertex buffer observed during RAGE `grcDevice` / skinning dispatch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinningBufferCandidate {
    pub actor_entity_ptr: u64,
    pub vertex_buffer_hash: u64,
    pub vertex_count: u32,
    pub region_mask_filter: u32,
}

/// Concrete compute dispatch entry for a single matched active scene actor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ActorDeformDispatchItem {
    pub actor: EntityHandle,
    pub actor_slot: u32,
    pub actor_entity_ptr: u64,
    pub vertex_buffer_hash: u64,
    pub vertex_count: u32,
    pub dispatch_groups_x: u32,
    pub params: NativeDeformDispatchParams,
}

/// Complete per-frame Tier 2 GPU compute dispatch plan bounded strictly to `<= 8` active actors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeformDispatchPlan {
    pub tick: TickId,
    pub backend: Tier2GraphicsBackend,
    pub items: Vec<ActorDeformDispatchItem>,
    pub total_vertices: u32,
    pub total_dispatch_groups: u32,
    pub estimated_gpu_us: u32,
    pub within_budget: bool,
    pub pipeline_ready: bool,
}

/// Engine-agnostic contract governing RAGE `grcDevice` / skinning vertex-buffer interception for
/// both DirectX 12 (`DXIL`) and Vulkan 1.3 (`SPIR-V`) backends with zero static graphics-API links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RageSkinningHookContract {
    pub target_backend: Tier2GraphicsBackend,
    pub dx12_shader_ready: bool,
    pub vulkan_shader_ready: bool,
    pub dx12_velocity_shader_ready: bool,
    pub vulkan_velocity_shader_ready: bool,
    pub max_active_actors: usize,
    pub max_primitives_per_actor: usize,
    pub threadgroup_size: u32,
    pub target_gpu_budget_us: u32,
    pub hook_stage_label: String,
}

impl Default for RageSkinningHookContract {
    fn default() -> Self {
        Self::for_backend(Tier2GraphicsBackend::DirectX12)
    }
}

impl RageSkinningHookContract {
    /// Build a contract for `target_backend` by validating the embedded DXIL and SPIR-V shader blobs.
    pub fn for_backend(target_backend: Tier2GraphicsBackend) -> Self {
        Self {
            target_backend,
            dx12_shader_ready: validate_dxil_blob(TIER2_DEFORM_DXIL_BYTES).is_ok(),
            vulkan_shader_ready: validate_spirv_blob(TIER2_DEFORM_SPIRV_BYTES).is_ok(),
            dx12_velocity_shader_ready: validate_dxil_blob(TIER2_DEFORM_VELOCITY_DXIL_BYTES)
                .is_ok(),
            vulkan_velocity_shader_ready: validate_spirv_blob(TIER2_DEFORM_VELOCITY_SPIRV_BYTES)
                .is_ok(),
            max_active_actors: MAX_TIER2_ACTORS,
            max_primitives_per_actor: MAX_TIER2_PRIMITIVES_PER_ACTOR,
            threadgroup_size: DEFORM_THREADGROUP_SIZE,
            target_gpu_budget_us: TARGET_GPU_BUDGET_US,
            hook_stage_label: "inline_cmdlist_gbuffer_and_shadow_pre_draw".to_string(),
        }
    }

    /// Returns `true` when the selected backend's pre-compiled shader blobs are validated and ready.
    #[inline]
    pub fn is_backend_ready(&self) -> bool {
        match self.target_backend {
            Tier2GraphicsBackend::DirectX12 => {
                self.dx12_shader_ready && self.dx12_velocity_shader_ready
            }
            Tier2GraphicsBackend::Vulkan => {
                self.vulkan_shader_ready && self.vulkan_velocity_shader_ready
            }
            Tier2GraphicsBackend::CpuReference => true,
            Tier2GraphicsBackend::None => false,
        }
    }

    /// Filter observed RAGE skinning vertex buffers strictly to the `<= 8` active scene actors in
    /// `snapshot` and build an exact per-actor compute dispatch plan with budget estimation.
    pub fn build_dispatch_plan(
        &self,
        snapshot: &Tier2DeformSnapshot,
        candidates: &[SkinningBufferCandidate],
    ) -> DeformDispatchPlan {
        let mut items = Vec::with_capacity(self.max_active_actors.min(MAX_TIER2_ACTORS));
        let mut dispatched_slot_mask = 0u32;
        let mut total_vertices = 0u32;
        let mut total_dispatch_groups = 0u32;
        let mut estimated_gpu_us = 0u32;

        let group_size = self.threadgroup_size.max(1);
        for cand in candidates {
            if items.len() >= self.max_active_actors.min(MAX_TIER2_ACTORS) {
                break;
            }
            if cand.vertex_count == 0 {
                continue;
            }
            let binding = snapshot.draw_owner(cand);
            let Some(actor_binding) = binding else {
                // Background pedestrian not participating in an active Backlot scene -> O(1) skip.
                continue;
            };
            if actor_binding.primitive_count == 0
                || actor_binding.actor_slot as usize >= MAX_TIER2_ACTORS
            {
                continue;
            }
            let slot_bit = 1u32 << actor_binding.actor_slot;
            if (dispatched_slot_mask & slot_bit) != 0 {
                continue;
            }
            dispatched_slot_mask |= slot_bit;

            let prim_count = actor_binding
                .primitive_count
                .min(self.max_primitives_per_actor as u32);
            let dispatch_groups_x = cand.vertex_count.div_ceil(group_size);
            let region_filter = if cand.region_mask_filter == 0 {
                0xFFFF_FFFF
            } else {
                cand.region_mask_filter
            };

            let params = NativeDeformDispatchParams {
                actor_slot: actor_binding.actor_slot,
                primitive_offset: actor_binding.primitive_offset,
                primitive_count: prim_count,
                vertex_count: cand.vertex_count,
                region_mask_filter: region_filter,
                max_displacement_m: DEFAULT_MAX_DISPLACEMENT_M,
                normal_eps_m: DEFAULT_NORMAL_EPS_M,
                flags: 0,
            };

            // Conservative GPU estimate: 2 us command/barrier overhead + work scaled by verts * prims.
            let work_us = ((u64::from(cand.vertex_count) * u64::from(prim_count)) / 65_536) as u32;
            estimated_gpu_us = estimated_gpu_us.saturating_add(2u32.saturating_add(work_us));
            total_vertices = total_vertices.saturating_add(cand.vertex_count);
            total_dispatch_groups = total_dispatch_groups.saturating_add(dispatch_groups_x);

            items.push(ActorDeformDispatchItem {
                actor: actor_binding.actor,
                actor_slot: actor_binding.actor_slot,
                actor_entity_ptr: cand.actor_entity_ptr,
                vertex_buffer_hash: cand.vertex_buffer_hash,
                vertex_count: cand.vertex_count,
                dispatch_groups_x,
                params,
            });
        }

        DeformDispatchPlan {
            tick: snapshot.tick,
            backend: self.target_backend,
            items,
            total_vertices,
            total_dispatch_groups,
            estimated_gpu_us,
            within_budget: estimated_gpu_us <= self.target_gpu_budget_us,
            pipeline_ready: self.is_backend_ready(),
        }
    }
}

/// Native RAGE rendering pass encountering a skinned ped draw call on its graphics command list.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum RageRenderPassKind {
    #[default]
    Unknown = 0,
    ShadowCascade = 1,
    GBufferOpaque = 2,
    GBufferAlpha = 3,
}

/// Per-actor ring-buffered transient UAV vertex buffer slot state so shared quantized RAGE
/// archetype `grmGeometry` vertex buffers are never mutated in place across NPC clones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransientVbSlotState {
    pub actor: EntityHandle,
    pub actor_slot: u32,
    pub actor_entity_ptr: u64,
    pub vertex_buffer_hash: u64,
    pub last_dispatched_tick: TickId,
    pub vertex_count: u32,
    pub transient_vb_slot: u32,
}

/// Concrete inline compute + transient-VB rebind item emitted on the first RAGE draw pass for
/// an active scene ped on a given tick.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ActorDeformVelocityDispatchItem {
    pub actor: EntityHandle,
    pub actor_slot: u32,
    pub transient_vb_slot: u32,
    pub actor_entity_ptr: u64,
    pub vertex_buffer_hash: u64,
    pub vertex_count: u32,
    pub dispatch_groups_x: u32,
    pub pass_kind: RageRenderPassKind,
    pub params: NativeDeformVelocityDispatchParams,
}

/// Per-draw decision produced on the RAGE graphics command-list hook (`IASetVertexBuffers` /
/// `DrawIndexedInstanced`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum GBufferDeformDecision {
    /// Background NPC not participating in an active Backlot scene: $O(1)$ skip with zero overhead.
    SkipBackgroundPed,
    /// First pass (e.g. `ShadowCascade` or `GBufferOpaque`) on `tick`: dispatch `CSMainVelocity`
    /// into this actor's transient UAV VB + velocity buffer, then rebind `IASetVertexBuffers`.
    DispatchComputeAndRebind(ActorDeformVelocityDispatchItem),
    /// Subsequent pass on the same `tick` (e.g. `GBufferOpaque` after `ShadowCascade`): reuse the
    /// already-deformed transient UAV VB with zero redundant compute dispatch.
    ReuseTransientVb {
        actor_slot: u32,
        transient_vb_slot: u32,
        vertex_buffer_hash: u64,
    },
}

/// Fixed-capacity (`8`-slot) render-thread cache coordinating shadow-cascade and G-buffer reuse of
/// transient deformed UAV vertex buffers per `CPed*`.
#[derive(Debug, Clone, Default)]
pub struct NativeGBufferDeformCache {
    slots: [Option<TransientVbSlotState>; MAX_TIER2_ACTORS],
}

impl NativeGBufferDeformCache {
    #[inline]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_TIER2_ACTORS],
        }
    }

    /// Clear all cached per-actor transient VB states (e.g. on device reset or swapchain resize).
    pub fn reset(&mut self) {
        self.slots = [None; MAX_TIER2_ACTORS];
    }

    /// Return the current transient slot state for `actor_slot` if populated.
    #[inline]
    pub fn slot_state(&self, actor_slot: u32) -> Option<TransientVbSlotState> {
        self.slots.get(actor_slot as usize).and_then(|s| *s)
    }

    /// Evaluate an intercepted RAGE ped draw (`candidate`) in `pass_kind` against `snapshot`.
    pub fn evaluate_draw(
        &mut self,
        pass_kind: RageRenderPassKind,
        candidate: &SkinningBufferCandidate,
        snapshot: &Tier2DeformSnapshot,
    ) -> GBufferDeformDecision {
        if candidate.vertex_count == 0 {
            return GBufferDeformDecision::SkipBackgroundPed;
        }
        let binding = snapshot.draw_owner(candidate);
        let Some(actor_binding) = binding else {
            return GBufferDeformDecision::SkipBackgroundPed;
        };
        let slot_idx = actor_binding.actor_slot as usize;
        if slot_idx >= MAX_TIER2_ACTORS {
            return GBufferDeformDecision::SkipBackgroundPed;
        }

        let prev_binding = snapshot
            .find_prev_actor_by_entity_ptr(actor_binding.actor_entity_ptr)
            .filter(|prev| prev.actor == actor_binding.actor)
            .copied()
            .unwrap_or_default();

        let curr_count = actor_binding
            .primitive_count
            .min(MAX_TIER2_PRIMITIVES_PER_ACTOR as u32);
        let prev_count = prev_binding
            .primitive_count
            .min(MAX_TIER2_PRIMITIVES_PER_ACTOR as u32);
        if curr_count == 0 && prev_count == 0 {
            return GBufferDeformDecision::SkipBackgroundPed;
        }

        if let Some(existing) = self.slots[slot_idx] {
            if existing.last_dispatched_tick == snapshot.tick
                && existing.actor == actor_binding.actor
                && existing.actor_entity_ptr == candidate.actor_entity_ptr
                && existing.vertex_buffer_hash == candidate.vertex_buffer_hash
                && existing.vertex_count == candidate.vertex_count
            {
                return GBufferDeformDecision::ReuseTransientVb {
                    actor_slot: actor_binding.actor_slot,
                    transient_vb_slot: existing.transient_vb_slot,
                    vertex_buffer_hash: candidate.vertex_buffer_hash,
                };
            }
        }

        let transient_vb_slot = actor_binding.actor_slot;
        let state = TransientVbSlotState {
            actor: actor_binding.actor,
            actor_slot: actor_binding.actor_slot,
            actor_entity_ptr: candidate.actor_entity_ptr,
            vertex_buffer_hash: candidate.vertex_buffer_hash,
            last_dispatched_tick: snapshot.tick,
            vertex_count: candidate.vertex_count,
            transient_vb_slot,
        };
        self.slots[slot_idx] = Some(state);

        let region_filter = if candidate.region_mask_filter == 0 {
            0xFFFF_FFFF
        } else {
            candidate.region_mask_filter
        };
        let params = NativeDeformVelocityDispatchParams {
            actor_slot: actor_binding.actor_slot,
            primitive_offset: actor_binding.primitive_offset,
            primitive_count: curr_count,
            prev_primitive_offset: prev_binding.primitive_offset,
            prev_primitive_count: prev_count,
            vertex_count: candidate.vertex_count,
            region_mask_filter: region_filter,
            max_displacement_m: DEFAULT_MAX_DISPLACEMENT_M,
            normal_eps_m: DEFAULT_NORMAL_EPS_M,
            flags: 0,
            _pad0: 0,
            _pad1: 0,
        };

        GBufferDeformDecision::DispatchComputeAndRebind(ActorDeformVelocityDispatchItem {
            actor: actor_binding.actor,
            actor_slot: actor_binding.actor_slot,
            transient_vb_slot,
            actor_entity_ptr: candidate.actor_entity_ptr,
            vertex_buffer_hash: candidate.vertex_buffer_hash,
            vertex_count: candidate.vertex_count,
            dispatch_groups_x: candidate.vertex_count.div_ceil(DEFORM_THREADGROUP_SIZE),
            pass_kind,
            params,
        })
    }
}

/// Exact byte size of [`CustomMeshActorDraw`] shared between Rust and C++ DX12 renderer.
pub const CUSTOM_MESH_ACTOR_DRAW_BYTES: usize = 40;

/// Bit 0 of [`CustomMeshActorDraw::flags`]: enable cross-section cutaway plane clipping.
pub const CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE: u32 = 1 << 0;

/// Deformation primitive kind discriminants matching `backlot_tier2_deform.hlsl`.
pub const DEFORM_KIND_INDENT: u32 = 0;
pub const DEFORM_KIND_CORRIDOR_BULGE: u32 = 1;
pub const DEFORM_KIND_SURFACE_DRAG: u32 = 2;
pub const DEFORM_KIND_SQUASH_VOLUME: u32 = 3;
pub const DEFORM_KIND_RADIAL_STRETCH: u32 = 4;

/// Primitive flag bits matching `backlot_tier2_deform.hlsl`.
pub const DEFORM_FLAG_VOLUME_PRESERVE: u32 = 1 << 0;
pub const DEFORM_FLAG_MICRO_SURFACE_ONLY: u32 = 1 << 1;
pub const DEFORM_FLAG_ANISOTROPIC_ELLIPSE: u32 = 1 << 2;

/// Minimum non-degenerate primitive falloff radius in meters matching HLSL `MIN_DEFORM_RADIUS_M`.
pub const MIN_DEFORM_RADIUS_M: f32 = 1e-4;

/// Per-actor custom mesh draw slice and cutaway plane configuration inside [`CustomMeshFramePacket`].
///
/// Indices for each actor in [`CustomMeshFramePacket::indices`] are 0-based relative to
/// `vertex_offset` (`DrawIndexedInstanced` uses `BaseVertexLocation = vertex_offset`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomMeshActorDraw {
    pub actor_slot: u32,
    pub vertex_offset: u32,
    pub vertex_count: u32,
    pub index_offset: u32,
    pub index_count: u32,
    pub cutaway_plane: [f32; 4],
    pub flags: u32,
}

const _: () = {
    assert!(core::mem::size_of::<CustomMeshActorDraw>() == CUSTOM_MESH_ACTOR_DRAW_BYTES);
    assert!(core::mem::size_of::<NativeDeformVertexPod>() == NATIVE_DEFORM_VERTEX_POD_BYTES);
    assert!(core::mem::size_of::<NativeDeformFieldPod>() == NATIVE_DEFORM_FIELD_POD_BYTES);
    assert!(core::mem::offset_of!(CustomMeshActorDraw, actor_slot) == 0);
    assert!(core::mem::offset_of!(CustomMeshActorDraw, vertex_offset) == 4);
    assert!(core::mem::offset_of!(CustomMeshActorDraw, vertex_count) == 8);
    assert!(core::mem::offset_of!(CustomMeshActorDraw, index_offset) == 12);
    assert!(core::mem::offset_of!(CustomMeshActorDraw, index_count) == 16);
    assert!(core::mem::offset_of!(CustomMeshActorDraw, cutaway_plane) == 20);
    assert!(core::mem::offset_of!(CustomMeshActorDraw, flags) == 36);
};

/// Tear-free per-frame 3D custom body mesh + Tier 2 GPU deformation packet published to DX12 `Present`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomMeshFramePacket {
    pub tick: u64,
    pub view_proj: [f32; 16],
    pub cam_pos: [f32; 3],
    pub vertices: Vec<NativeDeformVertexPod>,
    pub indices: Vec<u32>,
    pub actors: Vec<CustomMeshActorDraw>,
    pub deform_fields: Vec<NativeDeformFieldPod>,
}

impl Default for CustomMeshFramePacket {
    fn default() -> Self {
        Self::with_fixed_capacity()
    }
}

impl CustomMeshFramePacket {
    /// Construct a pre-sized custom mesh packet minimizing steady-state SPMC ring allocations.
    pub fn with_fixed_capacity() -> Self {
        Self {
            tick: 0,
            view_proj: [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                0.0, 0.0, 0.0, 1.0,
            ],
            cam_pos: [0.0, 0.0, 0.0],
            vertices: Vec::new(),
            indices: Vec::new(),
            actors: Vec::with_capacity(MAX_TIER2_ACTORS),
            deform_fields: Vec::with_capacity(MAX_TIER2_TOTAL_PRIMITIVES),
        }
    }

    /// Reset all buffers for `tick` while retaining backing `Vec` allocations.
    pub fn clear_for_tick(&mut self, tick: u64, view_proj: [f32; 16], cam_pos: [f32; 3]) {
        self.tick = tick;
        self.view_proj = view_proj;
        self.cam_pos = cam_pos;
        self.vertices.clear();
        self.indices.clear();
        self.actors.clear();
        self.deform_fields.clear();
    }

    /// Copy `src` into `self` reusing backing `Vec` allocations cleanly.
    pub fn copy_from_reusing_capacity(&mut self, src: &Self) {
        self.tick = src.tick;
        self.view_proj = src.view_proj;
        self.cam_pos = src.cam_pos;
        self.vertices.clear();
        self.vertices.extend_from_slice(&src.vertices);
        self.indices.clear();
        self.indices.extend_from_slice(&src.indices);
        self.actors.clear();
        self.actors.extend_from_slice(&src.actors);
        self.deform_fields.clear();
        self.deform_fields.extend_from_slice(&src.deform_fields);
    }
}

/// Policy controlling whether the post-`Present` 3D mesh pass renders only debug cutaway
/// inspections or all custom body packets (VS2 demotes post-Present meshes to debug-only).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PostPresentMeshPolicy {
    /// Shipping default (VS2): only draw post-Present 3D meshes carrying `CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE`.
    #[default]
    DebugCutawayOnly = 0,
    /// Explicit developer diagnostic mode allowing non-cutaway custom bodies in the post-Present pass.
    ForceAllCustomBodies = 1,
}

impl PostPresentMeshPolicy {
    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::ForceAllCustomBodies,
            _ => Self::DebugCutawayOnly,
        }
    }
}

/// Returns `true` when an actor entry with `actor_flags` is permitted in the post-`Present`
/// overlay pass under `policy`.
#[inline]
pub const fn should_draw_post_present_actor(
    policy: PostPresentMeshPolicy,
    actor_flags: u32,
) -> bool {
    match policy {
        PostPresentMeshPolicy::DebugCutawayOnly => {
            (actor_flags & CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE) != 0
        }
        PostPresentMeshPolicy::ForceAllCustomBodies => true,
    }
}

/// Wait-free, SEH-safe SPMC mailbox transferring [`CustomMeshFramePacket`] snapshots from the
/// simulation thread to the DX12 `Present` debug cutaway renderer without blocking or dropping frames.
#[derive(Debug)]
pub struct CustomMeshQueue {
    snapshots: SpmcSnapshotRing<CustomMeshFramePacket, 4>,
    gpu_compute_active: AtomicBool,
    post_present_policy: AtomicU8,
    custom_draws_completed: AtomicU64,
    last_consumed_tick: AtomicU64,
    last_actor_count: AtomicU32,
    last_vertex_count: AtomicU32,
    last_index_count: AtomicU32,
}

impl Default for CustomMeshQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl CustomMeshQueue {
    /// Construct a new lock-free [`CustomMeshQueue`] with 4 pre-allocated SPMC snapshot slots
    /// defaulting to [`PostPresentMeshPolicy::DebugCutawayOnly`].
    pub fn new() -> Self {
        Self {
            snapshots: SpmcSnapshotRing::new(CustomMeshFramePacket::with_fixed_capacity),
            gpu_compute_active: AtomicBool::new(false),
            post_present_policy: AtomicU8::new(PostPresentMeshPolicy::DebugCutawayOnly as u8),
            custom_draws_completed: AtomicU64::new(0),
            last_consumed_tick: AtomicU64::new(0),
            last_actor_count: AtomicU32::new(0),
            last_vertex_count: AtomicU32::new(0),
            last_index_count: AtomicU32::new(0),
        }
    }

    #[inline]
    pub fn post_present_mesh_policy(&self) -> PostPresentMeshPolicy {
        PostPresentMeshPolicy::from_u8(self.post_present_policy.load(Ordering::Acquire))
    }

    #[inline]
    pub fn set_post_present_mesh_policy(&self, policy: PostPresentMeshPolicy) {
        self.post_present_policy.store(policy as u8, Ordering::Release);
    }

    /// Returns `true` once at least one custom mesh packet has been published.
    #[inline]
    pub fn has_published(&self) -> bool {
        self.snapshots.has_published()
    }

    /// Copy `src` into a free SPMC ring slot without dropping frames.
    pub fn publish_packet(&self, src: &CustomMeshFramePacket) -> bool {
        self.snapshots.publish_with(|dst| {
            dst.copy_from_reusing_capacity(src);
        })
    }

    /// Populate a free SPMC ring slot directly in place and publish atomically.
    pub fn publish_with(&self, f: impl FnOnce(&mut CustomMeshFramePacket)) -> bool {
        self.snapshots.publish_with(f)
    }

    /// Acquire a wait-free RAII reader pin on the latest published packet.
    ///
    /// Always acquire and drop this guard **outside** any `seh::try_seh` block so an SEH fault
    /// inside raw DX12 code can never skip `Drop` or leak a reader count.
    #[inline]
    pub fn acquire_packet(&self) -> SpmcReadGuard<'_, CustomMeshFramePacket, 4> {
        self.snapshots.acquire_slot()
    }

    /// Read the latest published custom mesh packet without blocking.
    pub fn consume_latest<R>(&self, f: impl FnOnce(&CustomMeshFramePacket, bool) -> R) -> Option<R> {
        self.snapshots.consume_latest(|pkt, fresh| {
            self.last_consumed_tick.store(pkt.tick, Ordering::Release);
            self.last_actor_count
                .store(pkt.actors.len() as u32, Ordering::Release);
            f(pkt, fresh)
        })
    }

    /// Record completed DX12 custom mesh render telemetry from `Present`.
    pub fn record_gpu_draw(
        &self,
        tick: u64,
        actor_count: u32,
        vertex_count: u32,
        index_count: u32,
        gpu_compute_active: bool,
    ) {
        self.custom_draws_completed.fetch_add(1, Ordering::Relaxed);
        self.last_consumed_tick.store(tick, Ordering::Release);
        self.last_actor_count.store(actor_count, Ordering::Release);
        self.last_vertex_count
            .store(vertex_count, Ordering::Release);
        self.last_index_count.store(index_count, Ordering::Release);
        self.gpu_compute_active
            .store(gpu_compute_active, Ordering::Release);
    }

    #[inline]
    pub fn set_gpu_compute_active(&self, active: bool) {
        self.gpu_compute_active.store(active, Ordering::Release);
    }

    #[inline]
    pub fn is_gpu_compute_active(&self) -> bool {
        self.gpu_compute_active.load(Ordering::Acquire)
    }

    #[inline]
    pub fn active_readers_total(&self) -> u32 {
        self.snapshots.active_readers_total()
    }

    #[inline]
    pub fn custom_draws_completed(&self) -> u64 {
        self.custom_draws_completed.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_consumed_tick(&self) -> u64 {
        self.last_consumed_tick.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_actor_count(&self) -> u32 {
        self.last_actor_count.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_vertex_count(&self) -> u32 {
        self.last_vertex_count.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_index_count(&self) -> u32 {
        self.last_index_count.load(Ordering::Acquire)
    }
}

static GLOBAL_CUSTOM_MESH_QUEUE: OnceLock<CustomMeshQueue> = OnceLock::new();

/// Process-wide wait-free 3D custom body mesh + Tier 2 deform mailbox shared between the
/// simulation thread and DX12 `Present`.
pub fn global_custom_mesh_queue() -> &'static CustomMeshQueue {
    GLOBAL_CUSTOM_MESH_QUEUE.get_or_init(CustomMeshQueue::new)
}

#[inline]
fn cpu_safe_normalize_fallback(v: Vec3, fallback: Vec3) -> Vec3 {
    let len_sq = v.length_squared();
    if len_sq.is_finite() && len_sq > 1e-10 {
        v / len_sq.sqrt()
    } else {
        fallback
    }
}

#[inline]
fn cpu_deform_falloff_c2(dist_norm: f32, falloff_pow: f32) -> f32 {
    if !dist_norm.is_finite() || dist_norm >= 1.0 {
        return 0.0;
    }
    let t = dist_norm.max(0.0);
    let u = 1.0 - t;
    let p = if falloff_pow.is_finite() {
        falloff_pow.clamp(0.5, 8.0)
    } else {
        2.0
    };
    let k = p + 2.0;
    u.powf(k) * (1.0 + k * t)
}

#[inline]
fn cpu_compute_radial_dir(rel: Vec3, axis: Vec3, normal: Vec3) -> Vec3 {
    let axial = rel.dot(axis);
    let radial_vec = rel - axis * axial;
    let radial_len_sq = radial_vec.length_squared();
    if radial_len_sq > 1e-10 {
        return radial_vec / radial_len_sq.sqrt();
    }
    let n_perp = normal - axis * normal.dot(axis);
    let n_perp_sq = n_perp.length_squared();
    if n_perp_sq > 1e-10 {
        return n_perp / n_perp_sq.sqrt();
    }
    Vec3::ZERO
}

fn cpu_evaluate_single_primitive(
    prim: &NativeDeformFieldPod,
    pos: Vec3,
    normal: Vec3,
    max_disp_m: f32,
    range_pad: f32,
) -> (Vec3, bool) {
    let radius = if prim.radius_m.is_finite() {
        prim.radius_m.clamp(MIN_DEFORM_RADIUS_M, 2.0)
    } else {
        MIN_DEFORM_RADIUS_M
    };
    let strength = if prim.strength_m.is_finite() {
        prim.strength_m.clamp(-max_disp_m, max_disp_m)
    } else {
        0.0
    };
    if strength.abs() < 1e-7 {
        return (Vec3::ZERO, false);
    }

    let is_aniso_stretch = prim.kind == DEFORM_KIND_RADIAL_STRETCH
        && (prim.flags & DEFORM_FLAG_ANISOTROPIC_ELLIPSE) != 0;
    let rx_ratio = if is_aniso_stretch && prim.aux_vec[1] > 1e-4 {
        prim.aux_vec[1].clamp(0.25, 4.0)
    } else {
        1.0
    };
    let rz_ratio = if is_aniso_stretch && prim.aux_vec[2] > 1e-4 {
        prim.aux_vec[2].clamp(0.25, 4.0)
    } else {
        1.0
    };
    let bound_radius = if is_aniso_stretch {
        radius * rx_ratio.max(rz_ratio).max(1.0)
    } else {
        radius
    };

    let center = Vec3::from_array(prim.center_world);
    let rel = pos - center;
    let dist_sq = rel.length_squared();
    let padded_r = bound_radius + range_pad;
    if !dist_sq.is_finite() || dist_sq >= padded_r * padded_r {
        return (Vec3::ZERO, false);
    }

    let dist = dist_sq.sqrt();
    if !is_aniso_stretch && dist >= radius {
        return (Vec3::ZERO, true);
    }

    let t = dist / radius;
    let axis = cpu_safe_normalize_fallback(Vec3::from_array(prim.axis_world), Vec3::Y);
    let w = cpu_deform_falloff_c2(t, prim.falloff_pow);

    let disp = match prim.kind {
        DEFORM_KIND_INDENT => {
            let mut d = axis * (strength * w);
            if (prim.flags & DEFORM_FLAG_VOLUME_PRESERVE) != 0 {
                let ring_w = 4.0 * t * (1.0 - t) * w;
                let radial_dir = cpu_compute_radial_dir(rel, axis, normal);
                d += radial_dir * (strength.abs() * 0.35 * ring_w);
            }
            d
        }
        DEFORM_KIND_CORRIDOR_BULGE => {
            let radial_dir = cpu_compute_radial_dir(rel, axis, normal);
            radial_dir * (strength * w)
        }
        DEFORM_KIND_SURFACE_DRAG => {
            let drag_dir = cpu_safe_normalize_fallback(Vec3::from_array(prim.aux_vec), axis);
            drag_dir * (strength * w)
        }
        DEFORM_KIND_SQUASH_VOLUME => {
            let radial_dir = cpu_compute_radial_dir(rel, axis, normal);
            let axial_norm = (rel.dot(axis) / radius).clamp(-1.0, 1.0);
            let radial_disp = radial_dir * (strength * w);
            let axial_disp = axis * (-0.5 * strength * w * axial_norm);
            radial_disp + axial_disp
        }
        DEFORM_KIND_RADIAL_STRETCH => {
            let inner_r = prim.aux_vec[0].clamp(0.0, radius * 0.85);
            let radial_dir = cpu_compute_radial_dir(rel, axis, normal);
            if is_aniso_stretch {
                let up_hint = if axis.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
                let t1 = cpu_safe_normalize_fallback(axis.cross(up_hint), Vec3::X);
                let t2 = cpu_safe_normalize_fallback(t1.cross(axis), Vec3::Z);

                let axial = rel.dot(axis);
                let u_ell = rel.dot(t1) / rx_ratio;
                let v_ell = rel.dot(t2) / rz_ratio;
                let eff_dist = (u_ell * u_ell + v_ell * v_ell + axial * axial).sqrt();
                if !eff_dist.is_finite() || eff_dist >= radius {
                    return (Vec3::ZERO, true);
                }

                let w_stretch = if inner_r > 1e-5 {
                    if eff_dist <= inner_r {
                        1.0
                    } else {
                        let ring_t =
                            (eff_dist - inner_r) / (radius - inner_r).max(MIN_DEFORM_RADIUS_M);
                        cpu_deform_falloff_c2(ring_t, prim.falloff_pow)
                    }
                } else {
                    cpu_deform_falloff_c2(eff_dist / radius, prim.falloff_pow)
                };

                let ru = radial_dir.dot(t1);
                let rv = radial_dir.dot(t2);
                let aniso_dir = t1 * (ru * rx_ratio) + t2 * (rv * rz_ratio);
                aniso_dir * (strength * w_stretch)
            } else {
                let w_stretch = if inner_r > 1e-5 {
                    if dist <= inner_r {
                        1.0
                    } else {
                        let ring_t = (dist - inner_r) / (radius - inner_r).max(MIN_DEFORM_RADIUS_M);
                        cpu_deform_falloff_c2(ring_t, prim.falloff_pow)
                    }
                } else {
                    w
                };
                radial_dir * (strength * w_stretch)
            }
        }
        _ => Vec3::ZERO,
    };

    (if disp.is_finite() { disp } else { Vec3::ZERO }, true)
}

fn cpu_evaluate_total_displacement(
    pos: Vec3,
    unit_normal: Vec3,
    actor_fields: &[&NativeDeformFieldPod],
    max_disp_m: f32,
    range_pad: f32,
) -> (Vec3, bool) {
    let mut total_disp = Vec3::ZERO;
    let mut touched = false;

    for prim in actor_fields {
        let (d, hit) =
            cpu_evaluate_single_primitive(prim, pos, unit_normal, max_disp_m, range_pad);
        total_disp += d;
        if hit {
            touched = true;
        }
    }

    let disp_len_sq = total_disp.length_squared();
    let knee = 0.75 * max_disp_m;
    if disp_len_sq > knee * knee && disp_len_sq > 1e-12 {
        let disp_len = disp_len_sq.sqrt();
        let headroom = 0.25 * max_disp_m;
        if headroom > 1e-6 {
            let u = ((disp_len - knee) / headroom).min(10.0);
            let sat_len = knee + headroom * u.tanh();
            total_disp *= sat_len / disp_len;
        }
    }
    if !total_disp.is_finite() {
        return (Vec3::ZERO, touched);
    }
    (total_disp, touched)
}

/// CPU reference Tier 2 vertex deformation fallback matching `backlot_tier2_deform.hlsl` kernels
/// (`Indent`, `CorridorBulge`, `SurfaceDrag`, `SquashVolume`, `RadialStretch`) and tangent-frame
/// finite-difference normal recomputation.
///
/// Deforms `verts[actor_draw.vertex_offset .. actor_draw.vertex_offset + actor_draw.vertex_count]`
/// using up to [`MAX_TIER2_PRIMITIVES_PER_ACTOR`] (`24`) primitives from `fields` whose
/// `actor_slot` matches `actor_draw.actor_slot`, preserving `pad0` (`region_mask`) and `pad1`
/// (`material_id`) bit-for-bit.
pub fn apply_tier2_deform_cpu_fallback(
    verts: &mut [NativeDeformVertexPod],
    fields: &[NativeDeformFieldPod],
    actor_draw: &CustomMeshActorDraw,
) {
    if actor_draw.vertex_count == 0 || fields.is_empty() {
        return;
    }
    let start = actor_draw.vertex_offset as usize;
    let end = start.saturating_add(actor_draw.vertex_count as usize);
    let Some(actor_verts) = verts.get_mut(start..end) else {
        return;
    };

    let mut actor_fields: [&NativeDeformFieldPod; MAX_TIER2_PRIMITIVES_PER_ACTOR] =
        [&fields[0]; MAX_TIER2_PRIMITIVES_PER_ACTOR];
    let mut field_count = 0usize;
    for f in fields {
        if f.actor_slot == actor_draw.actor_slot {
            actor_fields[field_count] = f;
            field_count += 1;
            if field_count >= MAX_TIER2_PRIMITIVES_PER_ACTOR {
                break;
            }
        }
    }
    if field_count == 0 {
        return;
    }
    let active_fields = &actor_fields[..field_count];

    let max_disp_m = DEFAULT_MAX_DISPLACEMENT_M;
    let eps_m = DEFAULT_NORMAL_EPS_M;

    for v in actor_verts.iter_mut() {
        let pos = Vec3::from_array(v.pos);
        if !pos.is_finite() {
            continue;
        }
        let unit_n = cpu_safe_normalize_fallback(Vec3::from_array(v.normal), Vec3::Z);
        let (d0, touched) =
            cpu_evaluate_total_displacement(pos, unit_n, active_fields, max_disp_m, eps_m * 2.0);
        if !touched {
            continue;
        }

        let out_pos = pos + d0;
        let mut out_normal = unit_n;

        let up_hint = if unit_n.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        let t1 = cpu_safe_normalize_fallback(up_hint.cross(unit_n), Vec3::X);
        let t2 = unit_n.cross(t1);

        let (d1, _) = cpu_evaluate_total_displacement(
            pos + t1 * eps_m,
            unit_n,
            active_fields,
            max_disp_m,
            0.0,
        );
        let (d2, _) = cpu_evaluate_total_displacement(
            pos + t2 * eps_m,
            unit_n,
            active_fields,
            max_disp_m,
            0.0,
        );

        let e1 = t1 * eps_m + (d1 - d0);
        let e2 = t2 * eps_m + (d2 - d0);
        let raw_n = e1.cross(e2);
        let raw_n_sq = raw_n.length_squared();
        if raw_n.is_finite() && raw_n_sq > 1e-14 {
            out_normal = raw_n / raw_n_sq.sqrt();
        }

        v.pos = out_pos.to_array();
        v.normal = out_normal.to_array();
    }
}

#[inline]
fn write_f32_le(dst: &mut [u8], off: usize, val: f32) {
    dst[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

#[inline]
fn write_u32_le(dst: &mut [u8], off: usize, val: u32) {
    dst[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

#[inline]
fn read_f32_le_slice(src: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]])
}

#[inline]
fn read_u32_le_slice(src: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]])
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn embedded_dxil_and_spirv_blobs_have_valid_headers_and_metadata() {
        assert!(!TIER2_DEFORM_DXIL_BYTES.is_empty());
        assert_eq!(&TIER2_DEFORM_DXIL_BYTES[..4], b"DXBC");
        let dxil_info = validate_dxil_blob(TIER2_DEFORM_DXIL_BYTES).expect("valid DXIL blob");
        assert_eq!(dxil_info.byte_len, TIER2_DEFORM_DXIL_BYTES.len());
        assert!(dxil_info.has_dxil_part);
        assert!(dxil_info.part_count >= 1);

        assert!(!TIER2_DEFORM_SPIRV_BYTES.is_empty());
        assert_eq!(&TIER2_DEFORM_SPIRV_BYTES[..4], &SPIRV_MAGIC_LE);
        let spv_info = validate_spirv_blob(TIER2_DEFORM_SPIRV_BYTES).expect("valid SPIR-V blob");
        assert_eq!(spv_info.byte_len, TIER2_DEFORM_SPIRV_BYTES.len());
        assert_eq!(spv_info.word_count * 4, TIER2_DEFORM_SPIRV_BYTES.len());
        assert_eq!(spv_info.version_major, 1);
        assert!(spv_info.version_minor >= 3);
        assert!(spv_info.id_bound > 0);

        // Corrupt headers are rejected cleanly.
        assert!(matches!(
            validate_dxil_blob(b"NOPE012345678901234567890123456789"),
            Err(ShaderBlobError::InvalidDxilMagic { .. })
        ));
        assert!(matches!(
            validate_spirv_blob(&[0u8; 20]),
            Err(ShaderBlobError::InvalidSpirvMagic { .. })
        ));
    }

    #[test]
    fn native_pod_layouts_match_hlsl_and_stage_abi_exactly() {
        assert_eq!(core::mem::size_of::<NativeDeformFieldPod>(), 64);
        assert_eq!(core::mem::align_of::<NativeDeformFieldPod>(), 16);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, center_world), 0);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, radius_m), 12);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, axis_world), 16);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, strength_m), 28);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, aux_vec), 32);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, falloff_pow), 44);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, kind), 48);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, actor_slot), 52);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, region_mask), 56);
        assert_eq!(core::mem::offset_of!(NativeDeformFieldPod, flags), 60);

        assert_eq!(core::mem::size_of::<NativeDeformVertexPod>(), 32);
        assert_eq!(core::mem::size_of::<NativeDeformDispatchParams>(), 32);

        let pod = NativeDeformFieldPod {
            center_world: [0.5, -1.25, 1.6],
            radius_m: 0.09,
            axis_world: [0.0, 1.0, 0.0],
            strength_m: 0.014,
            aux_vec: [0.022, 0.0, 0.0],
            falloff_pow: 2.0,
            kind: 4,
            actor_slot: 2,
            region_mask: 1 << 0,
            flags: 3,
        };
        let bytes = pod.to_bytes();
        assert_eq!(NativeDeformFieldPod::from_bytes(&bytes), pod);

        let params = NativeDeformDispatchParams {
            actor_slot: 2,
            primitive_offset: 8,
            primitive_count: 4,
            vertex_count: 15_000,
            ..Default::default()
        };
        let pbytes = params.to_bytes();
        assert_eq!(u32::from_le_bytes(pbytes[0..4].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(pbytes[4..8].try_into().unwrap()), 8);
        assert_eq!(u32::from_le_bytes(pbytes[8..12].try_into().unwrap()), 4);
        assert_eq!(u32::from_le_bytes(pbytes[12..16].try_into().unwrap()), 15_000);
    }

    #[test]
    fn spmc_deform_queue_publishes_and_consumes_tear_free_without_allocating() {
        let queue = Arc::new(Tier2DeformQueue::new());
        assert!(!queue.has_published());

        let mut src = Tier2DeformSnapshot::with_fixed_capacity();
        let cap_actors = src.actors.capacity();
        let cap_prims = src.primitives.capacity();

        for tick in 1..=200u64 {
            src.clear_for_tick(tick, Tier2GraphicsBackend::DirectX12);
            let slot = src
                .push_actor_primitives(
                    Tier2ActorBinding {
                        actor: EntityHandle::new(10, 1),
                        actor_entity_ptr: 0x1000_0000 + tick,
                        vertex_buffer_hash: 0xABCD_0001,
                        ..Default::default()
                    },
                    &[NativeDeformFieldPod {
                        strength_m: 0.01 + (tick as f32) * 1e-5,
                        ..Default::default()
                    }],
                )
                .unwrap();
            assert_eq!(slot, 0);
            assert!(queue.publish_snapshot(&src));
        }

        assert_eq!(src.actors.capacity(), cap_actors);
        assert_eq!(src.primitives.capacity(), cap_prims);
        assert!(queue.has_published());

        let (seen_tick, seen_prims, fresh) = queue
            .consume_latest(|snap, is_fresh| (snap.tick, snap.primitives.len(), is_fresh))
            .expect("snapshot available");
        assert_eq!(seen_tick, 200);
        assert_eq!(seen_prims, 1);
        assert!(fresh);
        assert_eq!(queue.active_readers_total(), 0);

        // Concurrent readers see tear-free monotonic state.
        let q_reader = Arc::clone(&queue);
        let guard = q_reader.acquire_snapshot();
        assert_eq!(guard.tick, 200);
        assert_eq!(queue.active_readers_total(), 1);
        drop(guard);
        assert_eq!(queue.active_readers_total(), 0);

        // Process-wide singleton is reachable and shares state cleanly.
        let g = global_deform_queue();
        g.set_active_backend(Tier2GraphicsBackend::Vulkan);
        assert_eq!(g.active_backend(), Tier2GraphicsBackend::Vulkan);
    }

    #[test]
    fn active_actor_cap_and_dispatch_plan_sizing_and_budget() {
        let mut snap = Tier2DeformSnapshot::with_fixed_capacity();
        snap.clear_for_tick(77, Tier2GraphicsBackend::Vulkan);

        // Attempt to add 10 actors -> strictly capped at MAX_TIER2_ACTORS (8).
        let sample_prims = [NativeDeformFieldPod {
            strength_m: 0.015,
            ..Default::default()
        }; 6];
        for i in 0..10u32 {
            let res = snap.push_actor_primitives(
                Tier2ActorBinding {
                    actor: EntityHandle::new(i + 1, 1),
                    actor_entity_ptr: 0x2000_0000 + u64::from(i) * 0x100,
                    vertex_buffer_hash: 0xDEAD_0000 + u64::from(i),
                    ..Default::default()
                },
                &sample_prims,
            );
            if (i as usize) < MAX_TIER2_ACTORS {
                assert_eq!(res, Some(i));
            } else {
                assert_eq!(res, None);
            }
        }
        assert_eq!(snap.actors.len(), MAX_TIER2_ACTORS);
        assert_eq!(snap.primitives.len(), MAX_TIER2_ACTORS * 6);

        // Feed 12 RAGE skinning candidates: 8 active scene actors + 4 background pedestrians.
        let mut candidates = Vec::new();
        for i in 0..8u64 {
            candidates.push(SkinningBufferCandidate {
                actor_entity_ptr: 0x2000_0000 + i * 0x100,
                vertex_buffer_hash: 0xDEAD_0000 + i,
                vertex_count: 18_001, // 18001.div_ceil(64) == 282
                region_mask_filter: 0xFFFF_FFFF,
            });
        }
        for bg in 0..4u64 {
            candidates.push(SkinningBufferCandidate {
                actor_entity_ptr: 0x9999_0000 + bg * 0x100,
                vertex_buffer_hash: 0xBEEF_0000 + bg,
                vertex_count: 25_000,
                region_mask_filter: 0xFFFF_FFFF,
            });
        }

        let dx12_contract = RageSkinningHookContract::for_backend(Tier2GraphicsBackend::DirectX12);
        assert!(dx12_contract.dx12_shader_ready);
        assert!(dx12_contract.vulkan_shader_ready);
        assert!(dx12_contract.is_backend_ready());

        let vk_contract = RageSkinningHookContract::for_backend(Tier2GraphicsBackend::Vulkan);
        assert!(vk_contract.is_backend_ready());

        let plan = vk_contract.build_dispatch_plan(&snap, &candidates);
        assert_eq!(plan.items.len(), MAX_TIER2_ACTORS, "background peds must be skipped");
        assert!(plan.pipeline_ready);
        assert_eq!(plan.items[0].dispatch_groups_x, 18_001u32.div_ceil(64));
        assert_eq!(plan.items[0].dispatch_groups_x, 282);
        assert_eq!(plan.total_dispatch_groups, 282 * 8);
        assert_eq!(plan.total_vertices, 18_001 * 8);
        assert!(
            plan.within_budget && plan.estimated_gpu_us <= TARGET_GPU_BUDGET_US,
            "8-actor dispatch must remain within <100us budget, got {}us",
            plan.estimated_gpu_us
        );
    }

    #[test]
    fn custom_mesh_actor_draw_and_queue_publish_consume_tear_free() {
        assert_eq!(core::mem::size_of::<CustomMeshActorDraw>(), 40);
        assert_eq!(core::mem::size_of::<NativeDeformVertexPod>(), 32);
        assert_eq!(core::mem::size_of::<NativeDeformFieldPod>(), 64);

        let v = NativeDeformVertexPod::with_region_and_material(
            [1.0, 2.0, 3.0],
            [0.0, 0.0, 1.0],
            0x0000_0008,
            4,
        );
        assert_eq!(v.region_mask(), 0x0000_0008);
        assert_eq!(v.material_id(), 4);

        let queue = CustomMeshQueue::new();
        assert!(!queue.has_published());

        let mut pkt = CustomMeshFramePacket::with_fixed_capacity();
        pkt.clear_for_tick(
            55,
            [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
            [0.0, -2.0, 1.5],
        );
        pkt.vertices.push(v);
        pkt.vertices.push(NativeDeformVertexPod::with_region_and_material(
            [1.1, 2.0, 3.0],
            [0.0, 0.0, 1.0],
            0x0000_0008,
            3,
        ));
        pkt.vertices.push(NativeDeformVertexPod::with_region_and_material(
            [1.0, 2.1, 3.0],
            [0.0, 0.0, 1.0],
            0x0000_0008,
            0,
        ));
        pkt.indices.extend_from_slice(&[0, 1, 2]);
        pkt.actors.push(CustomMeshActorDraw {
            actor_slot: 0,
            vertex_offset: 0,
            vertex_count: 3,
            index_offset: 0,
            index_count: 3,
            cutaway_plane: [1.0, 0.0, 0.0, 1.05],
            flags: CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE,
        });
        pkt.deform_fields.push(NativeDeformFieldPod::default());

        assert!(queue.publish_packet(&pkt));
        assert!(queue.has_published());

        let guard = queue.acquire_packet();
        assert_eq!(guard.tick, 55);
        assert_eq!(guard.actors.len(), 1);
        assert_eq!(guard.vertices.len(), 3);
        assert_eq!(guard.indices.len(), 3);
        assert_eq!(queue.active_readers_total(), 1);
        drop(guard);
        assert_eq!(queue.active_readers_total(), 0);

        queue.record_gpu_draw(55, 1, 3, 3, true);
        assert!(queue.is_gpu_compute_active());
        assert_eq!(queue.custom_draws_completed(), 1);
        assert_eq!(queue.last_vertex_count(), 3);

        let g = global_custom_mesh_queue();
        let _ = g.has_published();
    }

    #[test]
    fn cpu_fallback_matches_hlsl_kernels_and_preserves_metadata() {
        let base_v0 = NativeDeformVertexPod::with_region_and_material(
            [0.02, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            0x0000_000A,
            4,
        );
        let base_v1 = NativeDeformVertexPod::with_region_and_material(
            [5.0, 5.0, 5.0],
            [0.0, 0.0, 1.0],
            0x0000_0001,
            1,
        );

        let draw0 = CustomMeshActorDraw {
            actor_slot: 1,
            vertex_offset: 1,
            vertex_count: 1,
            index_offset: 0,
            index_count: 0,
            cutaway_plane: [0.0; 4],
            flags: 0,
        };

        // Actor slot 0 field must not affect actor_slot 1; vertex 0 outside slice stays untouched.
        let mut verts = vec![base_v1, base_v0];
        let fields = vec![
            NativeDeformFieldPod {
                center_world: [0.0, 0.0, 0.0],
                radius_m: 0.10,
                axis_world: [0.0, 0.0, 1.0],
                strength_m: -0.020,
                aux_vec: [0.0; 3],
                falloff_pow: 2.0,
                kind: DEFORM_KIND_INDENT,
                actor_slot: 0,
                region_mask: 0xFFFF_FFFF,
                flags: 0,
            },
            NativeDeformFieldPod {
                center_world: [0.0, 0.0, 0.0],
                radius_m: 0.10,
                axis_world: [0.0, 0.0, 1.0],
                strength_m: -0.020,
                aux_vec: [0.0; 3],
                falloff_pow: 2.0,
                kind: DEFORM_KIND_INDENT,
                actor_slot: 1,
                region_mask: 0xFFFF_FFFF,
                flags: DEFORM_FLAG_VOLUME_PRESERVE,
            },
            NativeDeformFieldPod {
                center_world: [0.0, 0.0, 0.0],
                radius_m: 0.10,
                axis_world: [0.0, 0.0, 1.0],
                strength_m: 0.012,
                aux_vec: [0.0; 3],
                falloff_pow: 2.0,
                kind: DEFORM_KIND_CORRIDOR_BULGE,
                actor_slot: 1,
                region_mask: 0xFFFF_FFFF,
                flags: 0,
            },
            NativeDeformFieldPod {
                center_world: [0.0, 0.0, 0.0],
                radius_m: 0.10,
                axis_world: [0.0, 0.0, 1.0],
                strength_m: 0.008,
                aux_vec: [0.0, 1.0, 0.0],
                falloff_pow: 2.0,
                kind: DEFORM_KIND_SURFACE_DRAG,
                actor_slot: 1,
                region_mask: 0xFFFF_FFFF,
                flags: 0,
            },
            NativeDeformFieldPod {
                center_world: [0.0, 0.0, 0.0],
                radius_m: 0.10,
                axis_world: [0.0, 0.0, 1.0],
                strength_m: 0.006,
                aux_vec: [0.0; 3],
                falloff_pow: 2.0,
                kind: DEFORM_KIND_SQUASH_VOLUME,
                actor_slot: 1,
                region_mask: 0xFFFF_FFFF,
                flags: 0,
            },
            NativeDeformFieldPod {
                center_world: [0.0, 0.0, 0.0],
                radius_m: 0.10,
                axis_world: [0.0, 0.0, 1.0],
                strength_m: 0.010,
                aux_vec: [0.005, 1.2, 0.8],
                falloff_pow: 2.0,
                kind: DEFORM_KIND_RADIAL_STRETCH,
                actor_slot: 1,
                region_mask: 0xFFFF_FFFF,
                flags: DEFORM_FLAG_ANISOTROPIC_ELLIPSE,
            },
        ];

        apply_tier2_deform_cpu_fallback(&mut verts, &fields, &draw0);

        // Vertex 0 was outside `draw0` slice.
        assert_eq!(verts[0], base_v1);
        // Vertex 1 was deformed, clamped <= MAX_DISP, normal normalized, metadata preserved bit-for-bit.
        let disp = Vec3::from_array(verts[1].pos) - Vec3::from_array(base_v0.pos);
        assert!(disp.length() > 1e-4);
        assert!(disp.length() <= DEFAULT_MAX_DISPLACEMENT_M + 1e-5);
        assert!(verts[1].pos[0] > base_v0.pos[0], "radial bulge/stretch pushes +X");
        assert!(verts[1].pos[1] > base_v0.pos[1], "surface drag pushes +Y");
        assert!(verts[1].pos[2] < base_v0.pos[2], "indent pushes -Z");
        let n_len = Vec3::from_array(verts[1].normal).length();
        assert!((n_len - 1.0).abs() < 1e-4, "normal stays unit length, got {n_len}");
        assert_eq!(verts[1].region_mask(), 0x0000_000A);
        assert_eq!(verts[1].material_id(), 4);
    }

    #[test]
    fn compiled_tier2_material_feedback_dxil_and_spirv_blobs_validate_cleanly() {
        let dxil_info = validate_dxil_blob(TIER2_MATERIAL_FEEDBACK_DXIL_BYTES)
            .expect("material feedback DXIL blob must be a valid DXBC container");
        assert!(dxil_info.has_dxil_part);
        assert!(dxil_info.byte_len > 1024);

        let spv_info = validate_spirv_blob(TIER2_MATERIAL_FEEDBACK_SPIRV_BYTES)
            .expect("material feedback SPIR-V blob must be a valid Vulkan 1.3 SPIR-V module");
        assert_eq!(spv_info.version_major, 1);
        assert!(spv_info.id_bound > 10);

        let vel_dxil = validate_dxil_blob(TIER2_DEFORM_VELOCITY_DXIL_BYTES)
            .expect("temporal velocity DXIL blob must be a valid DXBC container");
        assert!(vel_dxil.has_dxil_part);
        assert!(vel_dxil.byte_len > 1024);

        let vel_spv = validate_spirv_blob(TIER2_DEFORM_VELOCITY_SPIRV_BYTES)
            .expect("temporal velocity SPIR-V blob must be a valid Vulkan 1.3 SPIR-V module");
        assert_eq!(vel_spv.version_major, 1);
        assert!(vel_spv.id_bound > 10);
    }

    #[test]
    fn vs2_shared_geometry_needs_unique_owner_and_matching_generation() {
        let mut snap = Tier2DeformSnapshot::with_fixed_capacity();
        snap.clear_for_tick(7, Tier2GraphicsBackend::DirectX12);
        let mut cache = NativeGBufferDeformCache::new();
        let contract = RageSkinningHookContract::for_backend(snap.backend);
        let candidate = |actor_entity_ptr, vertex_buffer_hash| SkinningBufferCandidate {
            actor_entity_ptr,
            vertex_buffer_hash,
            vertex_count: 128,
            region_mask_filter: 0,
        };
        let pass = RageRenderPassKind::GBufferOpaque;
        for id in [1, 2] {
            let binding = Tier2ActorBinding {
                actor: EntityHandle::new(id, 1),
                actor_entity_ptr: u64::from(id),
                vertex_buffer_hash: 42,
                ..Default::default()
            };
            snap.push_actor_primitives(binding, &[NativeDeformFieldPod::default()])
                .unwrap();
        }
        assert!(snap.find_actor_by_vertex_buffer_hash(42).is_none());
        for bad in [
            candidate(3, 42),
            candidate(0, 42),
            candidate(1, 43),
            candidate(1, 0),
        ] {
            assert!(contract.build_dispatch_plan(&snap, &[bad]).items.is_empty());
            assert_eq!(
                cache.evaluate_draw(pass, &bad, &snap),
                GBufferDeformDecision::SkipBackgroundPed
            );
        }
        // An entity match alone cannot identify a body among head and clothing buffers.
        snap.actors[0].vertex_buffer_hash = 0;
        for draw in [candidate(1, 0), candidate(1, 42), candidate(1, 43)] {
            assert!(contract.build_dispatch_plan(&snap, &[draw]).items.is_empty());
            assert_eq!(
                cache.evaluate_draw(pass, &draw, &snap),
                GBufferDeformDecision::SkipBackgroundPed
            );
        }
        snap.actors[0].vertex_buffer_hash = 42;
        for (slot, draw) in [candidate(1, 42), candidate(2, 42)].iter().enumerate() {
            let GBufferDeformDecision::DispatchComputeAndRebind(item) =
                cache.evaluate_draw(pass, draw, &snap)
            else {
                panic!("expected a private slot");
            };
            assert_eq!(item.transient_vb_slot as usize, slot);
        }
        snap.set_previous_frame(6, &[snap.actors[0]], &[NativeDeformFieldPod::default()]);
        snap.actors[0].actor = EntityHandle::new(1, 2);
        let draw = candidate(1, 42);
        let GBufferDeformDecision::DispatchComputeAndRebind(item) =
            cache.evaluate_draw(pass, &draw, &snap)
        else {
            panic!("recycled slot must dispatch again");
        };
        assert_eq!(item.params.prev_primitive_count, 0);
        snap.actors[1].actor_entity_ptr = 1;
        assert!(contract
            .build_dispatch_plan(&snap, &[draw])
            .items
            .is_empty());
        assert_eq!(
            cache.evaluate_draw(pass, &draw, &snap),
            GBufferDeformDecision::SkipBackgroundPed
        );
    }

    #[test]
    fn vs2_gbuffer_cache_temporal_velocity_and_post_present_debug_policy() {
        let mut snap = Tier2DeformSnapshot::with_fixed_capacity();
        snap.clear_for_tick(10, Tier2GraphicsBackend::DirectX12);

        let ped_a = EntityHandle::new(501, 1);
        let prev_prims = [NativeDeformFieldPod {
            strength_m: 0.012,
            ..Default::default()
        }];
        let prev_actor = Tier2ActorBinding {
            actor: ped_a,
            actor_slot: 0,
            actor_entity_ptr: 0xDEAD_BEEF_0010,
            vertex_buffer_hash: 0xABCD_1111,
            primitive_offset: 0,
            primitive_count: 1,
            tier1_region_mask: 0,
        };
        snap.set_previous_frame(9, &[prev_actor], &prev_prims);

        let slot = snap
            .push_actor_primitives(
                Tier2ActorBinding {
                    actor: ped_a,
                    actor_entity_ptr: 0xDEAD_BEEF_0010,
                    vertex_buffer_hash: 0xABCD_1111,
                    ..Default::default()
                },
                &[
                    NativeDeformFieldPod {
                        strength_m: 0.022,
                        ..Default::default()
                    },
                    NativeDeformFieldPod {
                        strength_m: 0.014,
                        ..Default::default()
                    },
                ],
            )
            .unwrap();
        assert_eq!(slot, 0);

        let mut cache = NativeGBufferDeformCache::new();
        // Background ped not in snapshot -> O(1) skip.
        let bg_cand = SkinningBufferCandidate {
            actor_entity_ptr: 0xDEAD_BEEF_9999,
            vertex_buffer_hash: 0x9999,
            vertex_count: 14_000,
            region_mask_filter: 0xFFFF_FFFF,
        };
        assert_eq!(
            cache.evaluate_draw(RageRenderPassKind::ShadowCascade, &bg_cand, &snap),
            GBufferDeformDecision::SkipBackgroundPed
        );

        // Active scene ped in ShadowCascade -> dispatches CSMainVelocity with both curr & prev slices.
        let cand_a = SkinningBufferCandidate {
            actor_entity_ptr: 0xDEAD_BEEF_0010,
            vertex_buffer_hash: 0xABCD_1111,
            vertex_count: 14_000,
            region_mask_filter: 0xFFFF_FFFF,
        };
        match cache.evaluate_draw(RageRenderPassKind::ShadowCascade, &cand_a, &snap) {
            GBufferDeformDecision::DispatchComputeAndRebind(item) => {
                assert_eq!(item.actor_slot, 0);
                assert_eq!(item.transient_vb_slot, 0);
                assert_eq!(item.params.primitive_count, 2);
                assert_eq!(item.params.prev_primitive_count, 1);
                assert_eq!(item.params.vertex_count, 14_000);
            }
            other => panic!("expected ShadowCascade compute dispatch, got {other:?}"),
        }

        // Same tick in GBufferOpaque -> reuses the already-deformed transient UAV VB!
        assert_eq!(
            cache.evaluate_draw(RageRenderPassKind::GBufferOpaque, &cand_a, &snap),
            GBufferDeformDecision::ReuseTransientVb {
                actor_slot: 0,
                transient_vb_slot: 0,
                vertex_buffer_hash: 0xABCD_1111,
            }
        );

        // VS2 post-Present policy defaults strictly to DebugCutawayOnly.
        let cmq = CustomMeshQueue::new();
        assert_eq!(
            cmq.post_present_mesh_policy(),
            PostPresentMeshPolicy::DebugCutawayOnly
        );
        assert!(!should_draw_post_present_actor(
            PostPresentMeshPolicy::DebugCutawayOnly,
            0
        ));
        assert!(should_draw_post_present_actor(
            PostPresentMeshPolicy::DebugCutawayOnly,
            CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE
        ));
        assert!(should_draw_post_present_actor(
            PostPresentMeshPolicy::ForceAllCustomBodies,
            0
        ));
    }
}
