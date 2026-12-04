//! Cross-API Tier 2 GPU mesh deformation shader blobs, 64-byte POD ABI, lock-free
//! [`Tier2DeformQueue`], and RAGE skinning buffer interception contract (DirectX 12 DXIL +
//! Vulkan 1.3 SPIR-V, zero static links to `d3d12.lib`, `dxgi.lib`, or `vulkan-1.lib`).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;

use backlot_bridge::{EntityHandle, TickId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::triple_buffer::{SpmcReadGuard, SpmcSnapshotRing};

/// Pre-compiled DirectX 12 SM 6.0 DXIL compute shader blob (`CSMain`, `numthreads(64,1,1)`).
pub const TIER2_DEFORM_DXIL_BYTES: &[u8] =
    include_bytes!("../shaders/compiled/backlot_tier2_deform.dxil");

/// Pre-compiled Vulkan 1.3 SPIR-V compute shader blob (`CSMain`, `numthreads(64,1,1)`).
pub const TIER2_DEFORM_SPIRV_BYTES: &[u8] =
    include_bytes!("../shaders/compiled/backlot_tier2_deform.spv");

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

/// Reusable, fixed-capacity per-frame deformation snapshot published tear-free across threads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tier2DeformSnapshot {
    pub tick: TickId,
    pub backend: Tier2GraphicsBackend,
    pub actors: Vec<Tier2ActorBinding>,
    pub primitives: Vec<NativeDeformFieldPod>,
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
            telemetry: Tier2BudgetTelemetry {
                within_budget: true,
                ..Default::default()
            },
        }
    }

    /// Clear actors and primitives for `tick` while preserving pre-allocated vector capacity.
    pub fn clear_for_tick(&mut self, tick: TickId, backend: Tier2GraphicsBackend) {
        self.tick = tick;
        self.backend = backend;
        self.actors.clear();
        self.primitives.clear();
        self.telemetry = Tier2BudgetTelemetry {
            within_budget: true,
            ..Default::default()
        };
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
        self.actors
            .iter()
            .find(|a| a.actor_entity_ptr == actor_entity_ptr)
    }

    /// Look up an active scene actor binding by RAGE vertex-buffer hash (`vertex_buffer_hash != 0`).
    pub fn find_actor_by_vertex_buffer_hash(
        &self,
        vertex_buffer_hash: u64,
    ) -> Option<&Tier2ActorBinding> {
        if vertex_buffer_hash == 0 {
            return None;
        }
        self.actors
            .iter()
            .find(|a| a.vertex_buffer_hash == vertex_buffer_hash)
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
            max_active_actors: MAX_TIER2_ACTORS,
            max_primitives_per_actor: MAX_TIER2_PRIMITIVES_PER_ACTOR,
            threadgroup_size: DEFORM_THREADGROUP_SIZE,
            target_gpu_budget_us: TARGET_GPU_BUDGET_US,
            hook_stage_label: "post_rage_skinning_pre_draw".to_string(),
        }
    }

    /// Returns `true` when the selected backend's pre-compiled shader blob is validated and ready.
    #[inline]
    pub fn is_backend_ready(&self) -> bool {
        match self.target_backend {
            Tier2GraphicsBackend::DirectX12 => self.dx12_shader_ready,
            Tier2GraphicsBackend::Vulkan => self.vulkan_shader_ready,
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
            let binding = snapshot
                .find_actor_by_entity_ptr(cand.actor_entity_ptr)
                .or_else(|| snapshot.find_actor_by_vertex_buffer_hash(cand.vertex_buffer_hash));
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
}
