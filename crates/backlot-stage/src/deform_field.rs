//! API-agnostic Tier 2 soft-tissue and surface deformation field engine.
//!
//! Translates live corridor solves ([`CorridorGeometry`], [`CorridorExtendedOutput`]) and
//! external body-proxy contacts ([`VolumePairContact`]) into fixed-layout 64-byte
//! [`DeformFieldPod`] GPU primitives strictly bounded to the `<= 8` active scene actors
//! (`<= 24` primitives per actor, `<= 192` total), plus a bit-matched CPU reference evaluator
//! ([`evaluate_deform_vertex_cpu`]) for deterministic headless testing, Blender QA, and
//! software verification against `crates/backlot-native/shaders/backlot_tier2_deform.hlsl`.

use backlot_bridge::{EntityHandle, TickId, TransformPod};
use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::{
    body_proxy::VolumePairContact,
    corridor::{
        sample_corridor_hermite_spline_at_depth, CorridorExtendedOutput, CorridorGeometry,
        DepthWaypoint,
    },
    runner::CorridorBodyRegion,
};

/// Hard cap on simultaneously deformed scene actors to keep GPU compute cost `< 0.1 ms`.
pub const MAX_DEFORM_ACTORS: usize = 8;

/// Maximum deformation primitives evaluated per active actor slot.
pub const MAX_DEFORM_PRIMITIVES_PER_ACTOR: usize = 24;

/// Maximum total deformation primitives across all active scene actors (`8 * 24`).
pub const MAX_TOTAL_DEFORM_PRIMITIVES: usize = MAX_DEFORM_ACTORS * MAX_DEFORM_PRIMITIVES_PER_ACTOR;

/// Exact ABI byte size of [`DeformFieldPod`] shared between Rust, DX12 HLSL, and Vulkan SPIR-V.
pub const DEFORM_FIELD_POD_BYTES: usize = 64;

/// Maximum total vertex displacement magnitude in meters (`65 mm`) preventing mesh inversion.
pub const MAX_VERTEX_DISPLACEMENT_M: f32 = 0.065;

/// Maximum facial soft-tissue Tier 2 vertex displacement in meters (`18 mm`).
pub const MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M: f32 = 0.018;

/// Finite-difference tangent step in meters (`2 mm`) matching HLSL `DEFAULT_NORMAL_EPS_M`.
pub const DEFORM_NORMAL_EPS_M: f32 = 0.002;

/// Minimum non-degenerate primitive falloff radius in meters.
pub const MIN_DEFORM_RADIUS_M: f32 = 1e-4;

/// Default Tier 2 micro-surface attenuation applied to regions already covered by Tier 1 helper bones.
pub const TIER1_COVERED_MICRO_SURFACE_GAIN: f32 = 0.25;

/// Region bitmask: head, jaw, cheeks, lips, and neck.
pub const DEFORM_REGION_HEAD_FACE: u32 = 1 << 0;
/// Region bitmask: upper torso, chest, and shoulders.
pub const DEFORM_REGION_TORSO_CHEST: u32 = 1 << 1;
/// Region bitmask: mid/lower abdomen and waist.
pub const DEFORM_REGION_BELLY: u32 = 1 << 2;
/// Region bitmask: pelvis, glutes, hips, and upper thighs.
pub const DEFORM_REGION_PELVIS_LOWER: u32 = 1 << 3;
/// Region bitmask: arms, hands, calves, and feet.
pub const DEFORM_REGION_LIMB: u32 = 1 << 4;
/// Union of all named anatomical deformation region bits.
pub const DEFORM_REGION_KNOWN_MASK: u32 = DEFORM_REGION_HEAD_FACE
    | DEFORM_REGION_TORSO_CHEST
    | DEFORM_REGION_BELLY
    | DEFORM_REGION_PELVIS_LOWER
    | DEFORM_REGION_LIMB;
/// Region bitmask matching every anatomical region.
pub const DEFORM_REGION_ALL: u32 = 0xFFFF_FFFF;

/// Primitive flag bit 0: enable volume-preserving lateral rim bulge around compression sites.
pub const DEFORM_FLAG_VOLUME_PRESERVE: u32 = 1 << 0;
/// Primitive flag bit 1: primitive was attenuated to micro-surface detail because Tier 1 bones cover this region.
pub const DEFORM_FLAG_MICRO_SURFACE_ONLY: u32 = 1 << 1;
/// Primitive flag bit 2: `RadialStretch` uses anisotropic `(rx_ratio, rz_ratio)` in `aux_vec[1..=2]`.
pub const DEFORM_FLAG_ANISOTROPIC_ELLIPSE: u32 = 1 << 2;

/// Deformation kernel kind encoded in [`DeformFieldPod::kind`].
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DeformPrimitiveKind {
    /// External contact / hand / finger / prop compression along `axis_world` with C2 falloff.
    #[default]
    Indent = 0,
    /// Radial outward expansion perpendicular to corridor `axis_world` along internal wall / deep bulge.
    CorridorBulge = 1,
    /// Tangential skin traction along `aux_vec` proportional to sliding/grip drag.
    SurfaceDrag = 2,
    /// Volume-preserving radial bulge perpendicular to compression `axis_world` at impact/compression sites.
    SquashVolume = 3,
    /// Orifice/aperture dilation pushing vertices radially outward from `center_world` around `axis_world`.
    RadialStretch = 4,
}

impl DeformPrimitiveKind {
    /// Convert to its `u32` GPU ABI discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    /// Decode a `u32` GPU ABI discriminant into a [`DeformPrimitiveKind`].
    #[inline]
    pub const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::Indent),
            1 => Some(Self::CorridorBulge),
            2 => Some(Self::SurfaceDrag),
            3 => Some(Self::SquashVolume),
            4 => Some(Self::RadialStretch),
            _ => None,
        }
    }
}

/// 64-byte GPU-ready deformation primitive matching `DeformFieldPod` in
/// `backlot_tier2_deform.hlsl` and `NativeDeformFieldPod` in `backlot-native`.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DeformFieldPod {
    pub center_world: [f32; 3], // offset 0..12
    pub radius_m: f32,          // offset 12..16
    pub axis_world: [f32; 3],   // offset 16..28 (unit vector)
    pub strength_m: f32,        // offset 28..32 (signed displacement meters)
    pub aux_vec: [f32; 3],      // offset 32..44 (tangential drag / secondary axis / inner radius in .x for RadialStretch)
    pub falloff_pow: f32,       // offset 44..48 (smoothness exponent, default 2.0)
    pub kind: u32,              // offset 48..52 (DeformPrimitiveKind as u32)
    pub actor_slot: u32,        // offset 52..56
    pub region_mask: u32,       // offset 56..60
    pub flags: u32,             // offset 60..64 (bit 0 = volume_preserve, bit 1 = micro_surface_only)
}

const _: () = {
    assert!(core::mem::size_of::<DeformFieldPod>() == DEFORM_FIELD_POD_BYTES);
    assert!(core::mem::align_of::<DeformFieldPod>() == 16);
    assert!(core::mem::offset_of!(DeformFieldPod, center_world) == 0);
    assert!(core::mem::offset_of!(DeformFieldPod, radius_m) == 12);
    assert!(core::mem::offset_of!(DeformFieldPod, axis_world) == 16);
    assert!(core::mem::offset_of!(DeformFieldPod, strength_m) == 28);
    assert!(core::mem::offset_of!(DeformFieldPod, aux_vec) == 32);
    assert!(core::mem::offset_of!(DeformFieldPod, falloff_pow) == 44);
    assert!(core::mem::offset_of!(DeformFieldPod, kind) == 48);
    assert!(core::mem::offset_of!(DeformFieldPod, actor_slot) == 52);
    assert!(core::mem::offset_of!(DeformFieldPod, region_mask) == 56);
    assert!(core::mem::offset_of!(DeformFieldPod, flags) == 60);
};

impl Default for DeformFieldPod {
    fn default() -> Self {
        Self {
            center_world: [0.0, 0.0, 0.0],
            radius_m: 0.05,
            axis_world: [0.0, 1.0, 0.0],
            strength_m: 0.0,
            aux_vec: [0.0, 0.0, 0.0],
            falloff_pow: 2.0,
            kind: DeformPrimitiveKind::Indent.as_u32(),
            actor_slot: 0,
            region_mask: DEFORM_REGION_ALL,
            flags: 0,
        }
    }
}

impl DeformFieldPod {
    /// Construct a sanitized [`DeformFieldPod`] from explicit typed parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: DeformPrimitiveKind,
        center_world: [f32; 3],
        radius_m: f32,
        axis_world: [f32; 3],
        strength_m: f32,
        aux_vec: [f32; 3],
        falloff_pow: f32,
        actor_slot: u32,
        region_mask: u32,
        flags: u32,
    ) -> Self {
        Self {
            center_world,
            radius_m,
            axis_world,
            strength_m,
            aux_vec,
            falloff_pow,
            kind: kind.as_u32(),
            actor_slot,
            region_mask,
            flags,
        }
        .sanitized()
    }

    /// Return the decoded [`DeformPrimitiveKind`], defaulting to [`DeformPrimitiveKind::Indent`].
    #[inline]
    pub const fn primitive_kind(&self) -> DeformPrimitiveKind {
        match DeformPrimitiveKind::from_u32(self.kind) {
            Some(k) => k,
            None => DeformPrimitiveKind::Indent,
        }
    }

    /// Sanitize all numeric fields against NaN/Inf, degenerate zero axes, and unsafe displacement magnitudes.
    pub fn sanitized(self) -> Self {
        let center = sanitize_vec3_clamped(Vec3::from_array(self.center_world), Vec3::ZERO, 1_000_000.0);
        let radius_m = if self.radius_m.is_finite() {
            self.radius_m.clamp(MIN_DEFORM_RADIUS_M, 2.0)
        } else {
            0.05
        };
        let axis = safe_normalize_vec3(Vec3::from_array(self.axis_world), Vec3::Y);
        let strength_m = if self.strength_m.is_finite() {
            self.strength_m
                .clamp(-MAX_VERTEX_DISPLACEMENT_M, MAX_VERTEX_DISPLACEMENT_M)
        } else {
            0.0
        };
        let falloff_pow = if self.falloff_pow.is_finite() {
            self.falloff_pow.clamp(0.5, 8.0)
        } else {
            2.0
        };
        let kind_enum = DeformPrimitiveKind::from_u32(self.kind).unwrap_or(DeformPrimitiveKind::Indent);
        let aux_raw = sanitize_vec3_clamped(Vec3::from_array(self.aux_vec), Vec3::ZERO, 100.0);
        let aux_vec = match kind_enum {
            DeformPrimitiveKind::RadialStretch => [
                aux_raw.x.clamp(0.0, radius_m * 0.85),
                if (self.flags & DEFORM_FLAG_ANISOTROPIC_ELLIPSE) != 0 {
                    if aux_raw.y > 1e-4 {
                        aux_raw.y.clamp(0.25, 4.0)
                    } else {
                        1.0
                    }
                } else {
                    aux_raw.y
                },
                if (self.flags & DEFORM_FLAG_ANISOTROPIC_ELLIPSE) != 0 {
                    if aux_raw.z > 1e-4 {
                        aux_raw.z.clamp(0.25, 4.0)
                    } else {
                        1.0
                    }
                } else {
                    aux_raw.z
                },
            ],
            DeformPrimitiveKind::SurfaceDrag => {
                if aux_raw.length_squared() > 1e-10 {
                    aux_raw.normalize().to_array()
                } else {
                    axis.to_array()
                }
            }
            _ => aux_raw.to_array(),
        };
        let region_mask = if self.region_mask == 0 {
            DEFORM_REGION_ALL
        } else {
            self.region_mask
        };

        Self {
            center_world: center.to_array(),
            radius_m,
            axis_world: axis.to_array(),
            strength_m,
            aux_vec,
            falloff_pow,
            kind: kind_enum.as_u32(),
            actor_slot: self.actor_slot,
            region_mask,
            flags: self.flags,
        }
    }

    /// Pure-Rust little-endian serialization into the exact 64-byte GPU structured buffer layout.
    pub fn to_bytes(&self) -> [u8; DEFORM_FIELD_POD_BYTES] {
        let mut out = [0u8; DEFORM_FIELD_POD_BYTES];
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

    /// Pure-Rust little-endian deserialization from the exact 64-byte GPU layout.
    pub fn from_bytes(bytes: &[u8; DEFORM_FIELD_POD_BYTES]) -> Self {
        Self {
            center_world: [
                read_f32_le(bytes, 0),
                read_f32_le(bytes, 4),
                read_f32_le(bytes, 8),
            ],
            radius_m: read_f32_le(bytes, 12),
            axis_world: [
                read_f32_le(bytes, 16),
                read_f32_le(bytes, 20),
                read_f32_le(bytes, 24),
            ],
            strength_m: read_f32_le(bytes, 28),
            aux_vec: [
                read_f32_le(bytes, 32),
                read_f32_le(bytes, 36),
                read_f32_le(bytes, 40),
            ],
            falloff_pow: read_f32_le(bytes, 44),
            kind: read_u32_le(bytes, 48),
            actor_slot: read_u32_le(bytes, 52),
            region_mask: read_u32_le(bytes, 56),
            flags: read_u32_le(bytes, 60),
        }
    }

    /// Deserialize from a byte slice when its length is at least [`DEFORM_FIELD_POD_BYTES`].
    pub fn from_bytes_slice(bytes: &[u8]) -> Option<Self> {
        let arr: &[u8; DEFORM_FIELD_POD_BYTES] = bytes.get(..DEFORM_FIELD_POD_BYTES)?.try_into().ok()?;
        Some(Self::from_bytes(arr))
    }
}

/// Per-actor Tier 1 helper-bone coverage descriptor used to attenuate Tier 2 GPU mesh
/// deformation cleanly so Tier 1 bones and Tier 2 vertex deformation never double-stack.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DeformTierCoverage {
    /// Bitmask of `DEFORM_REGION_*` regions that already have active Tier 1 helper/physics bones.
    pub tier1_region_mask: u32,
    /// Strength multiplier applied to Tier 2 primitives on Tier 1-covered regions (default `0.25`).
    pub micro_surface_gain: f32,
}

impl Default for DeformTierCoverage {
    fn default() -> Self {
        Self::vanilla()
    }
}

impl DeformTierCoverage {
    /// Coverage descriptor for a vanilla/unrigged actor with zero Tier 1 helper bones (full `1.0` Tier 2).
    #[inline]
    pub const fn vanilla() -> Self {
        Self {
            tier1_region_mask: 0,
            micro_surface_gain: TIER1_COVERED_MICRO_SURFACE_GAIN,
        }
    }

    /// Coverage descriptor from a `DEFORM_REGION_*` bitmask with default `0.25` micro-surface gain.
    #[inline]
    pub const fn from_region_mask(tier1_region_mask: u32) -> Self {
        Self {
            tier1_region_mask,
            micro_surface_gain: TIER1_COVERED_MICRO_SURFACE_GAIN,
        }
    }

    /// Coverage descriptor with a custom sanitized `micro_surface_gain` in `[0.0, 1.0]`.
    pub fn with_micro_gain(tier1_region_mask: u32, micro_surface_gain: f32) -> Self {
        let gain = if micro_surface_gain.is_finite() {
            micro_surface_gain.clamp(0.0, 1.0)
        } else {
            TIER1_COVERED_MICRO_SURFACE_GAIN
        };
        Self {
            tier1_region_mask,
            micro_surface_gain: gain,
        }
    }

    /// Returns `true` when every known anatomical region bit in `region_mask` is covered by Tier 1 bones.
    #[inline]
    pub const fn is_tier1_covered(&self, region_mask: u32) -> bool {
        let target = region_mask & DEFORM_REGION_KNOWN_MASK;
        target != 0 && (self.tier1_region_mask & target) == target
    }

    /// Compute `(strength_gain, resolved_flags)` for a primitive targeting `region_mask`.
    ///
    /// - If covered by Tier 1 helper bones: scales strength by `micro_surface_gain` (`0.25`) and sets
    ///   [`DEFORM_FLAG_MICRO_SURFACE_ONLY`].
    /// - If vanilla / uncovered: preserves full `1.0` strength and clears [`DEFORM_FLAG_MICRO_SURFACE_ONLY`].
    #[inline]
    pub fn gain_and_flags_for_region(&self, region_mask: u32, base_flags: u32) -> (f32, u32) {
        if self.is_tier1_covered(region_mask) {
            let gain = if self.micro_surface_gain.is_finite() {
                self.micro_surface_gain.clamp(0.0, 1.0)
            } else {
                TIER1_COVERED_MICRO_SURFACE_GAIN
            };
            (gain, base_flags | DEFORM_FLAG_MICRO_SURFACE_ONLY)
        } else {
            (1.0, base_flags & !DEFORM_FLAG_MICRO_SURFACE_ONLY)
        }
    }
}

/// Map a [`CorridorBodyRegion`] classification to its corresponding `DEFORM_REGION_*` bitmask.
#[inline]
pub const fn deform_region_mask_for_corridor_region(region: CorridorBodyRegion) -> u32 {
    match region {
        CorridorBodyRegion::HeadFace => DEFORM_REGION_HEAD_FACE,
        CorridorBodyRegion::TorsoChest => DEFORM_REGION_TORSO_CHEST | DEFORM_REGION_BELLY,
        CorridorBodyRegion::PelvisLower => DEFORM_REGION_PELVIS_LOWER,
        CorridorBodyRegion::Limb => DEFORM_REGION_LIMB,
        CorridorBodyRegion::Generic => DEFORM_REGION_ALL,
    }
}

/// Map a canonical body-proxy part name (e.g., `"head"`, `"chest"`, `"belly"`, `"pelvis"`, `"l_hand"`)
/// to its corresponding `DEFORM_REGION_*` bitmask.
pub fn deform_region_mask_for_part(part: &str) -> u32 {
    match part.trim().to_ascii_lowercase().as_str() {
        "head" | "neck" | "face" | "mouth" => DEFORM_REGION_HEAD_FACE,
        "chest" | "torso" | "l_breast" | "r_breast" => DEFORM_REGION_TORSO_CHEST,
        "belly" | "abdomen" | "waist" => DEFORM_REGION_BELLY,
        "pelvis" | "groin" | "hip" | "glute" | "l_glute" | "r_glute" | "l_thigh" | "r_thigh" => {
            DEFORM_REGION_PELVIS_LOWER
        }
        "l_upper_arm" | "l_forearm" | "l_hand" | "r_upper_arm" | "r_forearm" | "r_hand"
        | "l_calf" | "l_foot" | "r_calf" | "r_foot" => DEFORM_REGION_LIMB,
        _ => DEFORM_REGION_ALL,
    }
}

/// 16-byte GPU-ready per-actor table header indexing a contiguous slice in the packed primitive buffer.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorDeformHeader {
    pub actor_slot: u32,
    pub primitive_offset: u32,
    pub primitive_count: u32,
    pub tier1_region_mask: u32,
}

const _: () = {
    assert!(core::mem::size_of::<ActorDeformHeader>() == 16);
};

/// Active scene actor registration inside [`ActorDeformBuffer`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ActorDeformEntry {
    pub actor_id: EntityHandle,
    pub actor_slot: u32,
    pub tier1_coverage: DeformTierCoverage,
    pub primitive_count: u32,
}

/// Reusable, zero-allocation-per-frame Tier 2 deformation frame buffer holding up to
/// [`MAX_DEFORM_ACTORS`] active scene actors and [`MAX_TOTAL_DEFORM_PRIMITIVES`] primitives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorDeformBuffer {
    pub tick: TickId,
    pub actors: Vec<ActorDeformEntry>,
    pub primitives: Vec<DeformFieldPod>,
    pub dropped_actor_count: u32,
    pub dropped_primitive_count: u32,
}

impl Default for ActorDeformBuffer {
    fn default() -> Self {
        Self::with_default_capacity()
    }
}

impl ActorDeformBuffer {
    /// Construct a new buffer pre-allocated to full Tier 2 capacity (`8` actors, `192` primitives)
    /// so subsequent ticks execute with zero heap allocations.
    pub fn with_default_capacity() -> Self {
        Self {
            tick: 0,
            actors: Vec::with_capacity(MAX_DEFORM_ACTORS),
            primitives: Vec::with_capacity(MAX_TOTAL_DEFORM_PRIMITIVES),
            dropped_actor_count: 0,
            dropped_primitive_count: 0,
        }
    }

    /// Reset all active actor entries and primitives for `tick` while retaining backing allocations.
    pub fn clear_for_tick(&mut self, tick: TickId) {
        self.tick = tick;
        self.actors.clear();
        self.primitives.clear();
        self.dropped_actor_count = 0;
        self.dropped_primitive_count = 0;
    }

    /// Register an active scene actor (or return its existing slot if already registered this tick).
    ///
    /// Strictly enforces `<= MAX_DEFORM_ACTORS` (`8`) so background pedestrians are never deformed.
    pub fn register_actor(
        &mut self,
        actor_id: EntityHandle,
        tier1_region_mask: u32,
    ) -> Option<u32> {
        if let Some(existing) = self.actors.iter_mut().find(|a| a.actor_id == actor_id) {
            existing.tier1_coverage = DeformTierCoverage::from_region_mask(tier1_region_mask);
            return Some(existing.actor_slot);
        }
        if self.actors.len() >= MAX_DEFORM_ACTORS {
            self.dropped_actor_count = self.dropped_actor_count.saturating_add(1);
            return None;
        }
        let slot = self.actors.len() as u32;
        self.actors.push(ActorDeformEntry {
            actor_id,
            actor_slot: slot,
            tier1_coverage: DeformTierCoverage::from_region_mask(tier1_region_mask),
            primitive_count: 0,
        });
        Some(slot)
    }

    /// Look up the assigned actor slot for `actor_id` in the current tick.
    pub fn actor_slot(&self, actor_id: EntityHandle) -> Option<u32> {
        self.actors
            .iter()
            .find_map(|a| (a.actor_id == actor_id).then_some(a.actor_slot))
    }

    /// Look up [`DeformTierCoverage`] for `actor_slot`, defaulting to [`DeformTierCoverage::vanilla`].
    pub fn actor_coverage(&self, actor_slot: u32) -> DeformTierCoverage {
        self.actors
            .get(actor_slot as usize)
            .map_or_else(DeformTierCoverage::vanilla, |a| a.tier1_coverage)
    }

    /// Push a sanitized [`DeformFieldPod`] for its registered `actor_slot`.
    ///
    /// Enforces `<= MAX_DEFORM_PRIMITIVES_PER_ACTOR` (`24`) per actor and
    /// `<= MAX_TOTAL_DEFORM_PRIMITIVES` (`192`) globally. Zero-strength no-op primitives are
    /// silently skipped without incrementing `dropped_primitive_count`.
    pub fn push_primitive(&mut self, pod: DeformFieldPod) -> bool {
        let sanitized = pod.sanitized();
        if sanitized.strength_m.abs() < 1e-6 {
            return false;
        }
        let Some(entry) = self.actors.get_mut(sanitized.actor_slot as usize) else {
            self.dropped_primitive_count = self.dropped_primitive_count.saturating_add(1);
            return false;
        };
        if entry.primitive_count as usize >= MAX_DEFORM_PRIMITIVES_PER_ACTOR
            || self.primitives.len() >= MAX_TOTAL_DEFORM_PRIMITIVES
        {
            self.dropped_primitive_count = self.dropped_primitive_count.saturating_add(1);
            return false;
        }
        entry.primitive_count += 1;
        self.primitives.push(sanitized);
        true
    }

    /// Collect all primitives assigned to `actor_id` in this tick.
    pub fn primitives_for_actor(&self, actor_id: EntityHandle) -> Vec<DeformFieldPod> {
        let mut out = Vec::new();
        self.write_primitives_for_actor_into(actor_id, &mut out);
        out
    }

    /// Zero-allocation variant copying all primitives for `actor_id` into caller-owned scratch `out`.
    pub fn write_primitives_for_actor_into(
        &self,
        actor_id: EntityHandle,
        out: &mut Vec<DeformFieldPod>,
    ) {
        out.clear();
        let Some(slot) = self.actor_slot(actor_id) else {
            return;
        };
        for pod in &self.primitives {
            if pod.actor_slot == slot {
                out.push(*pod);
            }
        }
    }

    /// Iterate over all primitives assigned to `actor_slot`.
    pub fn iter_primitives_for_slot(
        &self,
        actor_slot: u32,
    ) -> impl Iterator<Item = &DeformFieldPod> {
        self.primitives
            .iter()
            .filter(move |p| p.actor_slot == actor_slot)
    }

    /// Pack primitives contiguously by `actor_slot` into `out_headers` and `out_primitives` so
    /// GPU compute passes index `[primitive_offset .. primitive_offset + primitive_count]` in O(1).
    pub fn pack_contiguous_into(
        &self,
        out_headers: &mut [ActorDeformHeader; MAX_DEFORM_ACTORS],
        out_primitives: &mut Vec<DeformFieldPod>,
    ) {
        out_primitives.clear();
        for (slot_idx, header) in out_headers.iter_mut().enumerate() {
            let offset = out_primitives.len() as u32;
            let mut count = 0u32;
            let tier1_mask = self
                .actors
                .get(slot_idx)
                .map_or(0, |a| a.tier1_coverage.tier1_region_mask);
            if slot_idx < self.actors.len() {
                for pod in &self.primitives {
                    if pod.actor_slot == slot_idx as u32
                        && (count as usize) < MAX_DEFORM_PRIMITIVES_PER_ACTOR
                        && out_primitives.len() < MAX_TOTAL_DEFORM_PRIMITIVES
                    {
                        out_primitives.push(*pod);
                        count += 1;
                    }
                }
            }
            *header = ActorDeformHeader {
                actor_slot: slot_idx as u32,
                primitive_offset: offset,
                primitive_count: count,
                tier1_region_mask: tier1_mask,
            };
        }
    }

    /// Convenience helper building contiguous packed GPU headers and primitive array.
    pub fn build_packed_gpu_tables(&self) -> ([ActorDeformHeader; MAX_DEFORM_ACTORS], Vec<DeformFieldPod>) {
        let mut headers = [ActorDeformHeader::default(); MAX_DEFORM_ACTORS];
        let mut packed = Vec::with_capacity(self.primitives.len());
        self.pack_contiguous_into(&mut headers, &mut packed);
        (headers, packed)
    }

    /// Convert a live corridor contact solve into physically grounded [`DeformFieldPod`]s:
    /// 1. Orifice [`DeformPrimitiveKind::RadialStretch`] at corridor entry (`entry_world`, `inward_axis`).
    /// 2. Traveling internal wall [`DeformPrimitiveKind::CorridorBulge`] at probe tip / Hermite spline depth.
    /// 3. Tangential [`DeformPrimitiveKind::SurfaceDrag`] from `stroke_drag_m + follow_through_m`.
    /// 4. Impact [`DeformPrimitiveKind::SquashVolume`] ring when `impact_impulse > 0.05`.
    ///
    /// Returns the number of primitives pushed into `self`.
    #[allow(clippy::too_many_arguments)]
    pub fn emit_corridor_deform_fields(
        &mut self,
        corridor_world: TransformPod,
        geometry: &CorridorGeometry,
        waypoints: &[DepthWaypoint],
        solve: &CorridorExtendedOutput,
        probe_radius_m: f32,
        region_mask: u32,
        actor_slot: u32,
        tier1_coverage: DeformTierCoverage,
    ) -> usize {
        emit_corridor_deform_fields(
            self,
            corridor_world,
            geometry,
            waypoints,
            solve,
            probe_radius_m,
            region_mask,
            actor_slot,
            tier1_coverage,
        )
    }

    /// Convert an external hand/limb/prop [`VolumePairContact`] into an inward
    /// [`DeformPrimitiveKind::Indent`] primitive plus a complementary volume-preserving
    /// [`DeformPrimitiveKind::SquashVolume`] rim primitive.
    ///
    /// Set `target_is_volume_a` to `true` when the deformed actor owns volume A (`witness_a`,
    /// inward indent axis `+normal`), or `false` when the deformed actor owns volume B
    /// (`witness_b`, inward indent axis `-normal`).
    ///
    /// Returns the number of primitives pushed into `self`.
    #[allow(clippy::too_many_arguments)]
    pub fn emit_surface_contact_deform_field(
        &mut self,
        contact: &VolumePairContact,
        contact_radius_m: f32,
        target_is_volume_a: bool,
        region_mask: u32,
        actor_slot: u32,
        tier1_coverage: DeformTierCoverage,
    ) -> usize {
        emit_surface_contact_deform_field(
            self,
            contact,
            contact_radius_m,
            target_is_volume_a,
            region_mask,
            actor_slot,
            tier1_coverage,
        )
    }

    /// Emit facial soft-tissue Tier 2 [`DeformFieldPod`] primitives (perioral
    /// [`DeformPrimitiveKind::RadialStretch`] + bilateral cheek [`DeformPrimitiveKind::CorridorBulge`])
    /// strictly masked to [`DEFORM_REGION_HEAD_FACE`] with [`DEFORM_FLAG_VOLUME_PRESERVE`] and
    /// `<= 18 mm` max displacement.
    #[allow(clippy::too_many_arguments)]
    pub fn emit_facial_soft_tissue_deform_fields(
        &mut self,
        mouth_corridor_world: TransformPod,
        solve: &CorridorExtendedOutput,
        probe_radius_m: f32,
        actor_slot: u32,
        tier1_coverage: DeformTierCoverage,
    ) -> usize {
        emit_facial_soft_tissue_deform_fields(
            self,
            mouth_corridor_world,
            solve,
            probe_radius_m,
            actor_slot,
            tier1_coverage,
        )
    }

    /// Emit universal orifice soft-tissue Tier 2 [`DeformFieldPod`] primitives:
    /// 1. Anisotropic elliptical [`DeformPrimitiveKind::RadialStretch`] at the opening plane
    ///    (`DEFORM_FLAG_ANISOTROPIC_ELLIPSE` whenever `entry_radii_m[0] != entry_radii_m[1]`).
    /// 2. Internal wall [`DeformPrimitiveKind::CorridorBulge`] along the Hermite corridor centerline.
    /// 3. Tangential [`DeformPrimitiveKind::SurfaceDrag`] from stroke drag + follow-through.
    ///
    /// Strictly capped within [`MAX_DEFORM_PRIMITIVES_PER_ACTOR`].
    #[allow(clippy::too_many_arguments)]
    pub fn emit_orifice_soft_tissue_deform_fields(
        &mut self,
        orifice_world: TransformPod,
        entry_radii_m: [f32; 2],
        waypoints: &[DepthWaypoint],
        curve_bend_deg: [f32; 2],
        max_depth_m: f32,
        solve: &CorridorExtendedOutput,
        probe_radius_m: f32,
        bulge_gain: f32,
        region_mask: u32,
        actor_slot: u32,
        tier1_coverage: DeformTierCoverage,
    ) -> usize {
        emit_orifice_soft_tissue_deform_fields(
            self,
            orifice_world,
            entry_radii_m,
            waypoints,
            curve_bend_deg,
            max_depth_m,
            solve,
            probe_radius_m,
            bulge_gain,
            region_mask,
            actor_slot,
            tier1_coverage,
        )
    }
}

/// Emit corridor deformation fields into `out` from a live corridor solve.
///
/// See [`ActorDeformBuffer::emit_corridor_deform_fields`] for the 4 physically grounded kernels.
#[allow(clippy::too_many_arguments)]
pub fn emit_corridor_deform_fields(
    out: &mut ActorDeformBuffer,
    corridor_world: TransformPod,
    geometry: &CorridorGeometry,
    waypoints: &[DepthWaypoint],
    solve: &CorridorExtendedOutput,
    probe_radius_m: f32,
    region_mask: u32,
    actor_slot: u32,
    tier1_coverage: DeformTierCoverage,
) -> usize {
    let tel = &solve.base.telemetry;
    let entry_pos = sanitize_vec3_clamped(corridor_world.position_vec3(), Vec3::ZERO, 1_000_000.0);
    let corridor_rot = corridor_world.rotation_quat();
    let inward_axis = safe_normalize_vec3(corridor_rot * Vec3::Y, Vec3::Y);

    let entry_r = sanitize_positive(geometry.entry_radius_m, 0.014).max(0.004);
    let fallback_probe_r = sanitize_positive(probe_radius_m, 0.020);
    let eff_probe_r = if tel.effective_probe_radius_m.is_finite() && tel.effective_probe_radius_m > 1e-4
    {
        tel.effective_probe_radius_m
    } else {
        fallback_probe_r
    };
    let max_depth = sanitize_positive(geometry.max_depth_m, 0.15).max(0.02);
    let raw_depth = if tel.depth_m.is_finite() && solve.base.clamped_depth_m.is_finite() {
        tel.depth_m.max(solve.base.clamped_depth_m)
    } else if tel.depth_m.is_finite() {
        tel.depth_m
    } else if solve.base.clamped_depth_m.is_finite() {
        solve.base.clamped_depth_m
    } else {
        0.0
    };
    let depth_m = raw_depth.clamp(0.0, max_depth);
    let depth_frac = if tel.normalized_depth.is_finite() && tel.normalized_depth > 0.0 {
        tel.normalized_depth.clamp(0.0, 1.0)
    } else {
        (depth_m / max_depth).clamp(0.0, 1.0)
    };
    let approach_w = sanitize_unit(solve.approach_weight);
    let radial_strain = sanitize_non_neg(tel.radial_strain, 0.0).clamp(0.0, 3.0);
    let anticipated_strain = sanitize_non_neg(tel.anticipated_radial_strain, 0.0).clamp(0.0, 2.0);
    let contact_active = tel.entry_contact || depth_frac > 0.01 || anticipated_strain > 0.05;

    if !contact_active && sanitize_non_neg(tel.impact_impulse, 0.0) <= 0.05 {
        return 0;
    }

    let (tier_gain, tier_flags) = tier1_coverage.gain_and_flags_for_region(region_mask, 0);
    let mut emitted = 0usize;

    // 1. Orifice RadialStretch at corridor entry (opens lips/pelvic rim smoothly around probe radius).
    let opening_factor = if tel.entry_contact {
        (0.35 + 0.65 * depth_frac).clamp(0.0, 1.0)
    } else {
        (approach_w * anticipated_strain.clamp(0.0, 1.0) * 0.45).clamp(0.0, 0.5)
    };
    let excess_r = (eff_probe_r - entry_r).max(0.0);
    let strain_compliance = eff_probe_r * 0.25 * (radial_strain - 0.6).clamp(0.0, 1.0);
    let dilation_m = ((excess_r + strain_compliance) * opening_factor * tier_gain)
        .clamp(0.0, MAX_VERTEX_DISPLACEMENT_M);
    if dilation_m > 1e-4 && contact_active {
        let stretch_radius = (eff_probe_r * 3.2 + 0.035).clamp(0.045, 0.16);
        let inner_radius = (eff_probe_r * 0.95).clamp(0.004, stretch_radius * 0.65);
        if out.push_primitive(DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            entry_pos.to_array(),
            stretch_radius,
            inward_axis.to_array(),
            dilation_m,
            [inner_radius, 0.0, 0.0],
            2.0,
            actor_slot,
            region_mask,
            tier_flags,
        )) {
            emitted += 1;
        }
    }

    // 2. Traveling internal wall CorridorBulge at probe tip / Hermite corridor waypoint.
    let deep_driver = sanitize_non_neg(tel.deep_bulge_factor, 0.0).clamp(0.0, 1.5);
    if contact_active && (depth_m > 0.005 || deep_driver > 0.01) {
        let (local_tip, local_tan) = sample_corridor_hermite_spline_at_depth(
            waypoints,
            geometry.curve_bend_deg,
            max_depth,
            depth_m,
        );
        let tip_world = entry_pos + corridor_rot * local_tip;
        let tip_axis = safe_normalize_vec3(corridor_rot * local_tan, inward_axis);
        let wall_factor = (0.25 * depth_frac + 0.65 * deep_driver).clamp(0.0, 1.25);
        let bulge_m = (eff_probe_r * 0.65 * wall_factor * tier_gain)
            .clamp(0.0, MAX_VERTEX_DISPLACEMENT_M);
        if bulge_m > 1e-4 {
            let bulge_radius = (eff_probe_r * 3.6 + 0.040).clamp(0.055, 0.20);
            if out.push_primitive(DeformFieldPod::new(
                DeformPrimitiveKind::CorridorBulge,
                tip_world.to_array(),
                bulge_radius,
                tip_axis.to_array(),
                bulge_m,
                [0.0, 0.0, 0.0],
                2.0,
                actor_slot,
                region_mask,
                tier_flags | DEFORM_FLAG_VOLUME_PRESERVE,
            )) {
                emitted += 1;
            }
        }
    }

    // 3. Tangential SurfaceDrag at entry/canal from stroke_drag_m + follow_through_m.
    let drag_total =
        sanitize_finite(tel.stroke_drag_m, 0.0) + sanitize_finite(tel.follow_through_m, 0.0);
    let drag_strength =
        (drag_total * tier_gain).clamp(-MAX_VERTEX_DISPLACEMENT_M, MAX_VERTEX_DISPLACEMENT_M);
    if contact_active && drag_strength.abs() > 1e-4 {
        let drag_center = entry_pos + inward_axis * (depth_m * 0.25).min(0.03);
        let drag_radius = (eff_probe_r * 3.0 + 0.035).clamp(0.05, 0.16);
        if out.push_primitive(DeformFieldPod::new(
            DeformPrimitiveKind::SurfaceDrag,
            drag_center.to_array(),
            drag_radius,
            inward_axis.to_array(),
            drag_strength,
            inward_axis.to_array(),
            2.0,
            actor_slot,
            region_mask,
            tier_flags,
        )) {
            emitted += 1;
        }
    }

    // 4. Impact SquashVolume ring when impact_impulse > 0.05.
    let impulse = sanitize_non_neg(tel.impact_impulse, 0.0).clamp(0.0, 1.0);
    if impulse > 0.05 {
        let squash_m = (0.018 * impulse * tier_gain).clamp(0.0, MAX_VERTEX_DISPLACEMENT_M);
        if squash_m > 1e-4 {
            let squash_radius = (eff_probe_r * 4.5 + 0.065).clamp(0.08, 0.24);
            if out.push_primitive(DeformFieldPod::new(
                DeformPrimitiveKind::SquashVolume,
                entry_pos.to_array(),
                squash_radius,
                inward_axis.to_array(),
                squash_m,
                [0.0, 0.0, 0.0],
                1.8,
                actor_slot,
                region_mask,
                tier_flags | DEFORM_FLAG_VOLUME_PRESERVE,
            )) {
                emitted += 1;
            }
        }
    }

    emitted
}

/// Emit external surface contact deformation primitives ([`DeformPrimitiveKind::Indent`] +
/// complementary [`DeformPrimitiveKind::SquashVolume`]) from a [`VolumePairContact`].
#[allow(clippy::too_many_arguments)]
pub fn emit_surface_contact_deform_field(
    out: &mut ActorDeformBuffer,
    contact: &VolumePairContact,
    contact_radius_m: f32,
    target_is_volume_a: bool,
    region_mask: u32,
    actor_slot: u32,
    tier1_coverage: DeformTierCoverage,
) -> usize {
    let depth_m = if contact.penetration_mm.is_finite() && contact.penetration_mm > 0.0 {
        contact.penetration_mm * 0.001
    } else if contact.signed_distance_m.is_finite() && contact.signed_distance_m < 0.0 {
        -contact.signed_distance_m
    } else {
        0.0
    };
    if depth_m <= 1e-4 {
        return 0;
    }

    // `VolumePairContact::normal` points from volume B toward volume A:
    // - Pushing into volume A moves along `+normal` at `witness_a`.
    // - Pushing into volume B moves along `-normal` at `witness_b`.
    let raw_normal = safe_normalize_vec3(Vec3::from_array(contact.normal), Vec3::Y);
    let (center, inward_axis) = if target_is_volume_a {
        (
            sanitize_vec3_clamped(Vec3::from_array(contact.witness_a), Vec3::ZERO, 1_000_000.0),
            raw_normal,
        )
    } else {
        (
            sanitize_vec3_clamped(Vec3::from_array(contact.witness_b), Vec3::ZERO, 1_000_000.0),
            -raw_normal,
        )
    };

    let base_radius = sanitize_positive(contact_radius_m, 0.045).clamp(0.015, 0.25);
    let (tier_gain, tier_flags) =
        tier1_coverage.gain_and_flags_for_region(region_mask, DEFORM_FLAG_VOLUME_PRESERVE);
    let mut emitted = 0usize;

    let indent_strength = (depth_m * tier_gain).clamp(0.0, MAX_VERTEX_DISPLACEMENT_M);
    if indent_strength > 1e-4
        && out.push_primitive(DeformFieldPod::new(
            DeformPrimitiveKind::Indent,
            center.to_array(),
            base_radius,
            inward_axis.to_array(),
            indent_strength,
            [0.0, 0.0, 0.0],
            2.0,
            actor_slot,
            region_mask,
            tier_flags,
        ))
    {
        emitted += 1;
    }

    let squash_strength = (depth_m * 0.35 * tier_gain).clamp(0.0, MAX_VERTEX_DISPLACEMENT_M * 0.5);
    if depth_m > 0.002
        && squash_strength > 1e-4
        && out.push_primitive(DeformFieldPod::new(
            DeformPrimitiveKind::SquashVolume,
            center.to_array(),
            (base_radius * 1.45).clamp(0.025, 0.30),
            inward_axis.to_array(),
            squash_strength,
            [0.0, 0.0, 0.0],
            2.0,
            actor_slot,
            region_mask,
            tier_flags,
        ))
    {
        emitted += 1;
    }

    emitted
}

/// Emit facial soft-tissue Tier 2 deformation primitives into `out`:
/// 1. Perioral [`DeformPrimitiveKind::RadialStretch`] at the mouth entry plane.
/// 2. Bilateral cheek [`DeformPrimitiveKind::CorridorBulge`] (left and right buccal pouches,
///    asymmetrically modulated by `radial_offset_m[0]`).
///
/// Every emitted primitive is masked strictly to [`DEFORM_REGION_HEAD_FACE`], sets
/// [`DEFORM_FLAG_VOLUME_PRESERVE`], and clamps `strength_m` to
/// `<= MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M` (`18 mm`).
#[allow(clippy::too_many_arguments)]
pub fn emit_facial_soft_tissue_deform_fields(
    out: &mut ActorDeformBuffer,
    mouth_corridor_world: TransformPod,
    solve: &CorridorExtendedOutput,
    probe_radius_m: f32,
    actor_slot: u32,
    tier1_coverage: DeformTierCoverage,
) -> usize {
    let tel = &solve.base.telemetry;
    let entry_pos =
        sanitize_vec3_clamped(mouth_corridor_world.position_vec3(), Vec3::ZERO, 1_000_000.0);
    let corridor_rot = mouth_corridor_world.rotation_quat();
    let inward_axis = safe_normalize_vec3(corridor_rot * Vec3::Y, Vec3::Y);
    let left_axis = safe_normalize_vec3(corridor_rot * Vec3::X, Vec3::X);

    let fallback_probe_r = sanitize_positive(probe_radius_m, 0.020);
    let eff_probe_r = if tel.effective_probe_radius_m.is_finite()
        && tel.effective_probe_radius_m > 1e-4
    {
        tel.effective_probe_radius_m
    } else {
        fallback_probe_r
    };
    let depth_frac = sanitize_non_neg(tel.normalized_depth, 0.0).clamp(0.0, 1.0);
    let approach_w = sanitize_unit(solve.approach_weight);
    let radial_strain = sanitize_non_neg(tel.radial_strain, 0.0).clamp(0.0, 3.0);
    let anticipated_strain = sanitize_non_neg(tel.anticipated_radial_strain, 0.0).clamp(0.0, 2.0);
    let deep_bulge = sanitize_non_neg(tel.deep_bulge_factor, 0.0).clamp(0.0, 1.5);
    let radial_x = sanitize_finite(tel.radial_offset_m[0], 0.0).clamp(-0.08, 0.08);

    let contact_active = tel.entry_contact || depth_frac > 0.01 || anticipated_strain > 0.05;
    if !contact_active {
        return 0;
    }

    let (tier_gain, tier_flags) = tier1_coverage
        .gain_and_flags_for_region(DEFORM_REGION_HEAD_FACE, DEFORM_FLAG_VOLUME_PRESERVE);
    let flags = tier_flags | DEFORM_FLAG_VOLUME_PRESERVE;
    let mut emitted = 0usize;

    // 1. Perioral RadialStretch around the lips / oral ring.
    let opening_factor = if tel.entry_contact {
        (0.40 + 0.60 * depth_frac).clamp(0.0, 1.0)
    } else {
        (approach_w * anticipated_strain.clamp(0.0, 1.0) * 0.50).clamp(0.0, 0.55)
    };
    let perioral_strength = ((eff_probe_r * 0.55 + 0.004 * radial_strain.clamp(0.0, 1.5))
        * opening_factor
        * tier_gain)
        .clamp(0.0, MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M);
    if perioral_strength > 1e-4 {
        let stretch_radius = (eff_probe_r * 2.8 + 0.032).clamp(0.045, 0.12);
        let inner_radius = (eff_probe_r * 0.85).clamp(0.004, stretch_radius * 0.65);
        if out.push_primitive(DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            entry_pos.to_array(),
            stretch_radius,
            inward_axis.to_array(),
            perioral_strength,
            [inner_radius, 0.0, 0.0],
            2.0,
            actor_slot,
            DEFORM_REGION_HEAD_FACE,
            flags,
        )) {
            emitted += 1;
        }
    }

    // 2. Bilateral cheek CorridorBulge (left +X and right -X buccal regions) with asymmetric offset.
    if tel.entry_contact || depth_frac > 0.01 || deep_bulge > 0.01 {
        let cheek_drive = (0.35 * depth_frac + 0.45 * deep_bulge.clamp(0.0, 1.0)
            + 0.20 * radial_strain.clamp(0.0, 1.5) / 1.5)
            .clamp(0.0, 1.0);
        let base_cheek_m = (eff_probe_r * 0.45 * cheek_drive * tier_gain)
            .clamp(0.0, MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M);
        let asym_l_m = ((radial_x.max(0.0) / 0.025).clamp(0.0, 1.0) * 0.008 * cheek_drive * tier_gain)
            .clamp(0.0, MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M);
        let asym_r_m = (((-radial_x).max(0.0) / 0.025).clamp(0.0, 1.0)
            * 0.008
            * cheek_drive
            * tier_gain)
            .clamp(0.0, MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M);

        let strength_l = (base_cheek_m + asym_l_m).clamp(0.0, MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M);
        let strength_r = (base_cheek_m + asym_r_m).clamp(0.0, MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M);
        let cheek_radius = (eff_probe_r * 2.6 + 0.036).clamp(0.048, 0.12);
        let inward_offset = inward_axis * (0.028 + 0.022 * depth_frac);
        let lateral_offset = 0.036;

        if strength_l > 1e-4 {
            let center_l = entry_pos + inward_offset + left_axis * lateral_offset;
            if out.push_primitive(DeformFieldPod::new(
                DeformPrimitiveKind::CorridorBulge,
                center_l.to_array(),
                cheek_radius,
                inward_axis.to_array(),
                strength_l,
                [0.0, 0.0, 0.0],
                2.0,
                actor_slot,
                DEFORM_REGION_HEAD_FACE,
                flags,
            )) {
                emitted += 1;
            }
        }

        if strength_r > 1e-4 {
            let center_r = entry_pos + inward_offset - left_axis * lateral_offset;
            if out.push_primitive(DeformFieldPod::new(
                DeformPrimitiveKind::CorridorBulge,
                center_r.to_array(),
                cheek_radius,
                inward_axis.to_array(),
                strength_r,
                [0.0, 0.0, 0.0],
                2.0,
                actor_slot,
                DEFORM_REGION_HEAD_FACE,
                flags,
            )) {
                emitted += 1;
            }
        }
    }

    emitted
}

/// Emit universal orifice soft-tissue Tier 2 deformation primitives into `out`:
/// 1. Anisotropic elliptical [`DeformPrimitiveKind::RadialStretch`] at the opening plane
///    (sets [`DEFORM_FLAG_ANISOTROPIC_ELLIPSE`] with `(rx_ratio, rz_ratio)` in `aux_vec[1..=2]`
///    whenever `entry_radii_m` is non-circular).
/// 2. Traveling internal wall [`DeformPrimitiveKind::CorridorBulge`] along the Hermite corridor.
/// 3. Tangential [`DeformPrimitiveKind::SurfaceDrag`] driven by `stroke_drag_m + follow_through_m`.
///
/// Automatically respects [`MAX_DEFORM_PRIMITIVES_PER_ACTOR`], facial `<= 18 mm` limits when
/// targeting [`DEFORM_REGION_HEAD_FACE`], and [`DeformTierCoverage`] attenuation.
#[allow(clippy::too_many_arguments)]
pub fn emit_orifice_soft_tissue_deform_fields(
    out: &mut ActorDeformBuffer,
    orifice_world: TransformPod,
    entry_radii_m: [f32; 2],
    waypoints: &[DepthWaypoint],
    curve_bend_deg: [f32; 2],
    max_depth_m: f32,
    solve: &CorridorExtendedOutput,
    probe_radius_m: f32,
    bulge_gain: f32,
    region_mask: u32,
    actor_slot: u32,
    tier1_coverage: DeformTierCoverage,
) -> usize {
    let tel = &solve.base.telemetry;
    let entry_pos =
        sanitize_vec3_clamped(orifice_world.position_vec3(), Vec3::ZERO, 1_000_000.0);
    let corridor_rot = orifice_world.rotation_quat();
    let inward_axis = safe_normalize_vec3(corridor_rot * Vec3::Y, Vec3::Y);

    let rx = sanitize_positive(entry_radii_m[0], 0.015).max(0.004);
    let rz = sanitize_positive(entry_radii_m[1], 0.015).max(0.004);
    let r_mean = (rx * rz).sqrt().max(0.004);
    let rx_ratio = (rx / r_mean).clamp(0.25, 4.0);
    let rz_ratio = (rz / r_mean).clamp(0.25, 4.0);
    let is_anisotropic = (rx_ratio - 1.0).abs() > 1e-3 || (rz_ratio - 1.0).abs() > 1e-3;

    let fallback_probe_r = sanitize_positive(probe_radius_m, 0.020);
    let eff_probe_r = if tel.effective_probe_radius_m.is_finite()
        && tel.effective_probe_radius_m > 1e-4
    {
        tel.effective_probe_radius_m
    } else {
        fallback_probe_r
    };
    let safe_max_depth = sanitize_positive(max_depth_m, 0.15).max(0.02);
    let raw_depth = if tel.depth_m.is_finite() && solve.base.clamped_depth_m.is_finite() {
        tel.depth_m.max(solve.base.clamped_depth_m)
    } else if tel.depth_m.is_finite() {
        tel.depth_m
    } else if solve.base.clamped_depth_m.is_finite() {
        solve.base.clamped_depth_m
    } else {
        0.0
    };
    let depth_m = raw_depth.clamp(0.0, safe_max_depth);
    let depth_frac = if tel.normalized_depth.is_finite() && tel.normalized_depth > 0.0 {
        tel.normalized_depth.clamp(0.0, 1.0)
    } else {
        (depth_m / safe_max_depth).clamp(0.0, 1.0)
    };
    let approach_w = sanitize_unit(solve.approach_weight);
    let radial_strain = sanitize_non_neg(tel.radial_strain, 0.0).clamp(0.0, 3.0);
    let anticipated_strain = sanitize_non_neg(tel.anticipated_radial_strain, 0.0).clamp(0.0, 2.0);
    let safe_bulge_gain = if bulge_gain.is_finite() {
        bulge_gain.clamp(0.0, 2.5)
    } else {
        1.0
    };

    let contact_active = tel.entry_contact || depth_frac > 0.01 || anticipated_strain > 0.05;
    if !contact_active {
        return 0;
    }

    let max_disp = if region_mask == DEFORM_REGION_HEAD_FACE {
        MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M
    } else {
        MAX_VERTEX_DISPLACEMENT_M
    };
    let (tier_gain, tier_flags) =
        tier1_coverage.gain_and_flags_for_region(region_mask, DEFORM_FLAG_VOLUME_PRESERVE);
    let mut emitted = 0usize;

    // 1. Anisotropic elliptical RadialStretch at the orifice opening plane.
    let opening_factor = if tel.entry_contact {
        (0.35 + 0.65 * depth_frac).clamp(0.0, 1.0)
    } else {
        (approach_w * anticipated_strain.clamp(0.0, 1.0) * 0.45).clamp(0.0, 0.5)
    };
    let excess_r = (eff_probe_r - r_mean).max(0.0);
    let compliance_r = eff_probe_r * 0.30 * (radial_strain.max(anticipated_strain)).clamp(0.0, 1.5);
    let stretch_strength = ((excess_r + compliance_r) * opening_factor * tier_gain * safe_bulge_gain)
        .clamp(0.0, max_disp);
    if stretch_strength > 1e-4 {
        let stretch_radius = (eff_probe_r * 3.0 + r_mean * 1.4 + 0.025).clamp(0.045, 0.18);
        let inner_radius = (eff_probe_r.max(r_mean) * 0.90).clamp(0.004, stretch_radius * 0.65);
        let (aux_vec, stretch_flags) = if is_anisotropic {
            (
                [inner_radius, rx_ratio, rz_ratio],
                tier_flags | DEFORM_FLAG_ANISOTROPIC_ELLIPSE,
            )
        } else {
            ([inner_radius, 0.0, 0.0], tier_flags)
        };
        if out.push_primitive(DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            entry_pos.to_array(),
            stretch_radius,
            inward_axis.to_array(),
            stretch_strength,
            aux_vec,
            2.0,
            actor_slot,
            region_mask,
            stretch_flags,
        )) {
            emitted += 1;
        }
    }

    // 2. Traveling internal wall CorridorBulge along the Hermite corridor centerline.
    let deep_driver = sanitize_non_neg(tel.deep_bulge_factor, 0.0).clamp(0.0, 1.5);
    if (depth_m > 0.005 || deep_driver > 0.01) && safe_bulge_gain > 1e-4 {
        let (local_tip, local_tan) = sample_corridor_hermite_spline_at_depth(
            waypoints,
            curve_bend_deg,
            safe_max_depth,
            depth_m,
        );
        let tip_world = entry_pos + corridor_rot * local_tip;
        let tip_axis = safe_normalize_vec3(corridor_rot * local_tan, inward_axis);
        let wall_factor = (0.25 * depth_frac + 0.65 * deep_driver).clamp(0.0, 1.25);
        let bulge_m = (eff_probe_r * 0.60 * wall_factor * tier_gain * safe_bulge_gain)
            .clamp(0.0, max_disp);
        if bulge_m > 1e-4 {
            let bulge_radius = (eff_probe_r * 3.5 + 0.038).clamp(0.050, 0.20);
            if out.push_primitive(DeformFieldPod::new(
                DeformPrimitiveKind::CorridorBulge,
                tip_world.to_array(),
                bulge_radius,
                tip_axis.to_array(),
                bulge_m,
                [0.0, 0.0, 0.0],
                2.0,
                actor_slot,
                region_mask,
                tier_flags | DEFORM_FLAG_VOLUME_PRESERVE,
            )) {
                emitted += 1;
            }
        }
    }

    // 3. Tangential SurfaceDrag along the orifice axis from stroke drag + reversal follow-through.
    let drag_total =
        sanitize_finite(tel.stroke_drag_m, 0.0) + sanitize_finite(tel.follow_through_m, 0.0);
    let drag_strength = (drag_total * tier_gain).clamp(-max_disp, max_disp);
    if drag_strength.abs() > 1e-4 {
        let drag_center = entry_pos + inward_axis * (depth_m * 0.25).min(0.03);
        let drag_radius = (eff_probe_r * 2.8 + r_mean + 0.030).clamp(0.045, 0.16);
        if out.push_primitive(DeformFieldPod::new(
            DeformPrimitiveKind::SurfaceDrag,
            drag_center.to_array(),
            drag_radius,
            inward_axis.to_array(),
            drag_strength,
            inward_axis.to_array(),
            2.0,
            actor_slot,
            region_mask,
            tier_flags,
        )) {
            emitted += 1;
        }
    }

    emitted
}

/// Smooth compactly supported C2 radial falloff matching HLSL `deform_falloff_c2` identically:
///
/// `w(t) = (1 - t)^k * (1 + k * t)` where `k = clamp(falloff_pow, 0.5, 8.0) + 2.0`.
/// At default `falloff_pow = 2.0`, `k = 4.0` yields the exact Wendland C2 kernel `(1 - t)^4 * (1 + 4t)`.
#[inline]
pub fn deform_falloff_c2(dist_norm: f32, falloff_pow: f32) -> f32 {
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
fn compute_radial_dir(rel: Vec3, axis: Vec3, normal: Vec3) -> Vec3 {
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

/// Evaluate a single [`DeformFieldPod`] primitive at `(pos, normal)`, bit-matched to HLSL
/// `evaluate_single_primitive` in `crates/backlot-native/shaders/backlot_tier2_deform.hlsl`.
pub fn evaluate_single_primitive(
    raw_prim: &DeformFieldPod,
    pos: Vec3,
    normal: Vec3,
    range_pad: f32,
) -> (Vec3, bool) {
    let prim = raw_prim.sanitized();
    let radius = prim.radius_m.max(MIN_DEFORM_RADIUS_M);
    let strength = prim.strength_m;
    if strength.abs() < 1e-7 {
        return (Vec3::ZERO, false);
    }

    let kind = prim.primitive_kind();
    let is_aniso_stretch = kind == DeformPrimitiveKind::RadialStretch
        && (prim.flags & DEFORM_FLAG_ANISOTROPIC_ELLIPSE) != 0;
    let rx_ratio = if is_aniso_stretch {
        if prim.aux_vec[1] > 1e-4 {
            prim.aux_vec[1].clamp(0.25, 4.0)
        } else {
            1.0
        }
    } else {
        1.0
    };
    let rz_ratio = if is_aniso_stretch {
        if prim.aux_vec[2] > 1e-4 {
            prim.aux_vec[2].clamp(0.25, 4.0)
        } else {
            1.0
        }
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
    let axis = safe_normalize_vec3(Vec3::from_array(prim.axis_world), Vec3::Y);
    let w = deform_falloff_c2(t, prim.falloff_pow);

    let disp = match kind {
        DeformPrimitiveKind::Indent => {
            let mut d = axis * (strength * w);
            if (prim.flags & DEFORM_FLAG_VOLUME_PRESERVE) != 0 {
                let ring_w = 4.0 * t * (1.0 - t) * w;
                let radial_dir = compute_radial_dir(rel, axis, normal);
                d += radial_dir * (strength.abs() * 0.35 * ring_w);
            }
            d
        }
        DeformPrimitiveKind::CorridorBulge => {
            let radial_dir = compute_radial_dir(rel, axis, normal);
            radial_dir * (strength * w)
        }
        DeformPrimitiveKind::SurfaceDrag => {
            let drag_dir = safe_normalize_vec3(Vec3::from_array(prim.aux_vec), axis);
            drag_dir * (strength * w)
        }
        DeformPrimitiveKind::SquashVolume => {
            let radial_dir = compute_radial_dir(rel, axis, normal);
            let axial_norm = (rel.dot(axis) / radius).clamp(-1.0, 1.0);
            let radial_disp = radial_dir * (strength * w);
            let axial_disp = axis * (-0.5 * strength * w * axial_norm);
            radial_disp + axial_disp
        }
        DeformPrimitiveKind::RadialStretch => {
            let inner_r = prim.aux_vec[0].clamp(0.0, radius * 0.85);
            let radial_dir = compute_radial_dir(rel, axis, normal);
            if is_aniso_stretch {
                // Deterministic right-handed orthonormal tangent frame (t1, t2) perpendicular to `axis`.
                // Matches HLSL `evaluate_single_primitive` identically.
                let up_hint = if axis.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
                let t1 = safe_normalize_vec3(axis.cross(up_hint), Vec3::X);
                let t2 = safe_normalize_vec3(t1.cross(axis), Vec3::Z);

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
                        let ring_t = (eff_dist - inner_r) / (radius - inner_r).max(MIN_DEFORM_RADIUS_M);
                        deform_falloff_c2(ring_t, prim.falloff_pow)
                    }
                } else {
                    deform_falloff_c2(eff_dist / radius, prim.falloff_pow)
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
                        deform_falloff_c2(ring_t, prim.falloff_pow)
                    }
                } else {
                    w
                };
                radial_dir * (strength * w_stretch)
            }
        }
    };

    (if disp.is_finite() { disp } else { Vec3::ZERO }, true)
}

fn evaluate_single_primitive_cpu(
    raw_prim: &DeformFieldPod,
    pos: Vec3,
    normal: Vec3,
    range_pad: f32,
) -> (Vec3, bool) {
    evaluate_single_primitive(raw_prim, pos, normal, range_pad)
}

/// Smooth $C^2$ radial displacement saturation above 75% of `max_disp_m`, avoiding any
/// $C^0$ kink ring where tangent finite-difference normals would collapse to zero.
#[inline]
pub fn smooth_saturate_displacement(total_disp: Vec3, max_disp_m: f32) -> Vec3 {
    let disp_len_sq = total_disp.length_squared();
    let knee = 0.75 * max_disp_m;
    if disp_len_sq > knee * knee && disp_len_sq > 1e-12 {
        let disp_len = disp_len_sq.sqrt();
        let headroom = 0.25 * max_disp_m;
        if headroom > 1e-6 {
            let u = ((disp_len - knee) / headroom).min(10.0);
            let sat_len = knee + headroom * u.tanh();
            return total_disp * (sat_len / disp_len);
        }
    }
    total_disp
}

pub(crate) fn evaluate_total_displacement_cpu(
    pos: Vec3,
    unit_normal: Vec3,
    primitives: &[DeformFieldPod],
    actor_slot_filter: Option<u32>,
    region_mask_filter: u32,
    range_pad: f32,
) -> (Vec3, bool) {
    let mut total_disp = Vec3::ZERO;
    let mut touched = false;

    for prim in primitives.iter().take(MAX_TOTAL_DEFORM_PRIMITIVES) {
        if let Some(slot) = actor_slot_filter {
            if prim.actor_slot != slot {
                continue;
            }
        }
        if region_mask_filter != 0 && (prim.region_mask & region_mask_filter) == 0 {
            continue;
        }
        let (d, hit) = evaluate_single_primitive_cpu(prim, pos, unit_normal, range_pad);
        total_disp += d;
        if hit {
            touched = true;
        }
    }

    total_disp = smooth_saturate_displacement(total_disp, MAX_VERTEX_DISPLACEMENT_M);
    if !total_disp.is_finite() {
        return (Vec3::ZERO, touched);
    }
    (total_disp, touched)
}

/// Exact CPU reference vertex evaluator bit-matched to HLSL `CSMain` in
/// `crates/backlot-native/shaders/backlot_tier2_deform.hlsl`.
///
/// Evaluates all primitives in `primitives` (ignoring `actor_slot` so caller-filtered per-actor
/// slices evaluate directly), clamps total displacement to [`MAX_VERTEX_DISPLACEMENT_M`], and
/// recomputes smooth perturbed normals via deterministic right-handed tangent-frame finite differences.
pub fn evaluate_deform_vertex_cpu(
    pos: Vec3,
    normal: Vec3,
    primitives: &[DeformFieldPod],
) -> (Vec3, Vec3) {
    evaluate_deform_vertex_cpu_filtered(pos, normal, primitives, None, 0)
}

/// Filtered variant of [`evaluate_deform_vertex_cpu`] matching HLSL `g_actor_slot` and
/// `g_region_mask_filter` filtering (`region_mask_filter == 0` disables region filtering).
pub fn evaluate_deform_vertex_cpu_filtered(
    pos: Vec3,
    normal: Vec3,
    primitives: &[DeformFieldPod],
    actor_slot_filter: Option<u32>,
    region_mask_filter: u32,
) -> (Vec3, Vec3) {
    let safe_pos = sanitize_vec3_clamped(pos, Vec3::ZERO, 1_000_000.0);
    let unit_n = safe_normalize_vec3(normal, Vec3::Z);
    if primitives.is_empty() {
        return (safe_pos, unit_n);
    }

    let (d0, touched) = evaluate_total_displacement_cpu(
        safe_pos,
        unit_n,
        primitives,
        actor_slot_filter,
        region_mask_filter,
        DEFORM_NORMAL_EPS_M * 2.0,
    );
    if !touched {
        return (safe_pos, unit_n);
    }

    let out_pos = safe_pos + d0;
    let mut out_normal = unit_n;

    // Deterministic right-handed orthonormal tangent frame (t1, t2, unit_n) with cross(t1, t2) == unit_n.
    let up_hint = if unit_n.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
    let t1 = safe_normalize_vec3(up_hint.cross(unit_n), Vec3::X);
    let t2 = unit_n.cross(t1);

    let (d1, _) = evaluate_total_displacement_cpu(
        safe_pos + t1 * DEFORM_NORMAL_EPS_M,
        unit_n,
        primitives,
        actor_slot_filter,
        region_mask_filter,
        0.0,
    );
    let (d2, _) = evaluate_total_displacement_cpu(
        safe_pos + t2 * DEFORM_NORMAL_EPS_M,
        unit_n,
        primitives,
        actor_slot_filter,
        region_mask_filter,
        0.0,
    );

    let e1 = t1 * DEFORM_NORMAL_EPS_M + (d1 - d0);
    let e2 = t2 * DEFORM_NORMAL_EPS_M + (d2 - d0);
    let raw_n = e1.cross(e2);
    let raw_n_sq = raw_n.length_squared();
    if raw_n.is_finite() && raw_n_sq > 1e-14 {
        out_normal = raw_n / raw_n_sq.sqrt();
    }

    (out_pos, out_normal)
}

/// Evaluate current deformed `(pos, normal)` plus temporal soft-tissue velocity delta
/// `d_curr - d_prev` (meters/frame) matching HLSL `CSMainVelocity` for RAGE G-buffer TAA/DLSS
/// motion-vector compensation.
pub fn evaluate_deform_vertex_velocity_cpu(
    pos: Vec3,
    normal: Vec3,
    curr_primitives: &[DeformFieldPod],
    prev_primitives: &[DeformFieldPod],
    actor_slot_filter: Option<u32>,
    region_mask_filter: u32,
) -> (Vec3, Vec3, Vec3) {
    let safe_pos = sanitize_vec3_clamped(pos, Vec3::ZERO, 1_000_000.0);
    let unit_n = safe_normalize_vec3(normal, Vec3::Z);
    let (out_pos, out_normal) = evaluate_deform_vertex_cpu_filtered(
        safe_pos,
        unit_n,
        curr_primitives,
        actor_slot_filter,
        region_mask_filter,
    );
    let d_curr = out_pos - safe_pos;
    let d_prev = if prev_primitives.is_empty() {
        Vec3::ZERO
    } else {
        evaluate_total_displacement_cpu(
            safe_pos,
            unit_n,
            prev_primitives,
            actor_slot_filter,
            region_mask_filter,
            DEFORM_NORMAL_EPS_M * 2.0,
        )
        .0
    };
    (out_pos, out_normal, d_curr - d_prev)
}

/// Evaluate Tier 2 CPU mesh deformation across a paired `(positions, normals)` vertex buffer.
pub fn deform_mesh_vertices_cpu(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    primitives: &[DeformFieldPod],
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let n = positions.len().min(normals.len());
    let mut out_pos = Vec::with_capacity(n);
    let mut out_nrm = Vec::with_capacity(n);
    deform_mesh_vertices_cpu_into(positions, normals, primitives, &mut out_pos, &mut out_nrm);
    (out_pos, out_nrm)
}

/// Zero-allocation variant of [`deform_mesh_vertices_cpu`] writing into caller-owned output vectors.
pub fn deform_mesh_vertices_cpu_into(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    primitives: &[DeformFieldPod],
    out_positions: &mut Vec<[f32; 3]>,
    out_normals: &mut Vec<[f32; 3]>,
) {
    out_positions.clear();
    out_normals.clear();
    let count = positions.len().min(normals.len());
    out_positions.reserve(count.saturating_sub(out_positions.capacity()));
    out_normals.reserve(count.saturating_sub(out_normals.capacity()));
    for i in 0..count {
        let (p, n) = evaluate_deform_vertex_cpu(
            Vec3::from_array(positions[i]),
            Vec3::from_array(normals[i]),
            primitives,
        );
        out_positions.push(p.to_array());
        out_normals.push(n.to_array());
    }
}

#[inline]
fn sanitize_finite(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

#[inline]
fn sanitize_non_neg(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { fallback }
}

#[inline]
fn sanitize_positive(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 1e-6 { v } else { fallback }
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

#[inline]
pub(crate) fn sanitize_vec3_clamped(v: Vec3, fallback: Vec3, max_abs: f32) -> Vec3 {
    Vec3::new(
        if v.x.is_finite() { v.x.clamp(-max_abs, max_abs) } else { fallback.x },
        if v.y.is_finite() { v.y.clamp(-max_abs, max_abs) } else { fallback.y },
        if v.z.is_finite() { v.z.clamp(-max_abs, max_abs) } else { fallback.z },
    )
}

#[inline]
pub(crate) fn safe_normalize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() {
        let len_sq = v.length_squared();
        if len_sq > 1e-10 {
            return v / len_sq.sqrt();
        }
    }
    fallback
}

#[inline]
fn write_f32_le(dst: &mut [u8; DEFORM_FIELD_POD_BYTES], off: usize, val: f32) {
    dst[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

#[inline]
fn write_u32_le(dst: &mut [u8; DEFORM_FIELD_POD_BYTES], off: usize, val: u32) {
    dst[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

#[inline]
fn read_f32_le(src: &[u8; DEFORM_FIELD_POD_BYTES], off: usize) -> f32 {
    f32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]])
}

#[inline]
fn read_u32_le(src: &[u8; DEFORM_FIELD_POD_BYTES], off: usize) -> u32 {
    u32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]])
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use crate::corridor::{
        solve_corridor_contact_extended, CorridorExtendedOptions, CorridorHysteresisState,
        CorridorSolveInput,
    };

    use super::*;

    #[test]
    fn deform_field_pod_64_byte_abi_layout_and_byte_roundtrip() {
        assert_eq!(core::mem::size_of::<DeformFieldPod>(), 64);
        assert_eq!(core::mem::align_of::<DeformFieldPod>(), 16);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, center_world), 0);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, radius_m), 12);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, axis_world), 16);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, strength_m), 28);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, aux_vec), 32);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, falloff_pow), 44);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, kind), 48);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, actor_slot), 52);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, region_mask), 56);
        assert_eq!(core::mem::offset_of!(DeformFieldPod, flags), 60);

        let pod = DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            [1.25, -2.5, 0.75],
            0.12,
            [0.0, 1.0, 0.0],
            0.018,
            [0.025, 0.0, 0.0],
            2.5,
            3,
            DEFORM_REGION_HEAD_FACE,
            DEFORM_FLAG_VOLUME_PRESERVE | DEFORM_FLAG_MICRO_SURFACE_ONLY,
        );
        let bytes = pod.to_bytes();
        assert_eq!(bytes.len(), 64);
        assert_eq!(DeformFieldPod::from_bytes(&bytes), pod);
        assert_eq!(DeformFieldPod::from_bytes_slice(&bytes), Some(pod));
        assert_eq!(DeformFieldPod::from_bytes_slice(&bytes[..63]), None);
    }

    #[test]
    fn falloff_c2_wendland_properties_and_compact_support() {
        assert!((deform_falloff_c2(0.0, 2.0) - 1.0).abs() < 1e-6);
        // At default falloff_pow = 2.0 -> (1 - 0.5)^4 * (1 + 4*0.5) = 0.0625 * 3 = 0.1875
        assert!((deform_falloff_c2(0.5, 2.0) - 0.1875).abs() < 1e-6);
        assert_eq!(deform_falloff_c2(1.0, 2.0), 0.0);
        assert_eq!(deform_falloff_c2(1.5, 2.0), 0.0);
        assert_eq!(deform_falloff_c2(f32::NAN, 2.0), 0.0);

        // Smoothness at center (w'(0) == 0) and boundary (w'(1) == 0).
        let eps = 1e-3;
        let slope_center = (deform_falloff_c2(eps, 2.0) - deform_falloff_c2(0.0, 2.0)) / eps;
        let slope_edge = (deform_falloff_c2(1.0, 2.0) - deform_falloff_c2(1.0 - eps, 2.0)) / eps;
        assert!(slope_center.abs() < 0.02, "slope at center should vanish, got {slope_center}");
        assert!(slope_edge.abs() < 1e-4, "slope at edge should vanish, got {slope_edge}");
    }

    #[test]
    fn all_five_primitive_kinds_behave_physically_with_normal_perturbation() {
        // 1. Indent along -Z on Z=0 plane (+Z normal), with volume-preserving rim.
        let indent = DeformFieldPod::new(
            DeformPrimitiveKind::Indent,
            [0.0, 0.0, 0.0],
            0.10,
            [0.0, 0.0, -1.0],
            0.020,
            [0.0, 0.0, 0.0],
            2.0,
            0,
            DEFORM_REGION_TORSO_CHEST,
            DEFORM_FLAG_VOLUME_PRESERVE,
        );
        let (p_center, n_center) = evaluate_deform_vertex_cpu(Vec3::ZERO, Vec3::Z, &[indent]);
        assert!((p_center.z + 0.020).abs() < 1e-5, "center should indent -20mm: {p_center:?}");
        assert!(n_center.z > 0.99, "center normal stays upward: {n_center:?}");

        // Off-center vertex on dent wall tilts inward toward origin (-X) and gets rim push (+X).
        let (p_slope, n_slope) =
            evaluate_deform_vertex_cpu(Vec3::new(0.03, 0.0, 0.0), Vec3::Z, &[indent]);
        assert!(p_slope.z < 0.0, "slope should still indent: {p_slope:?}");
        assert!(p_slope.x > 0.03, "volume-preserve rim pushes slightly outward: {p_slope:?}");
        assert!(n_slope.x < -0.02 && n_slope.z > 0.0, "concave dent normal tilts inward: {n_slope:?}");

        // Outside support radius: completely untouched.
        let (p_far, n_far) =
            evaluate_deform_vertex_cpu(Vec3::new(0.20, 0.0, 0.0), Vec3::Z, &[indent]);
        assert_eq!(p_far, Vec3::new(0.20, 0.0, 0.0));
        assert_eq!(n_far, Vec3::Z);

        // 2. CorridorBulge around +Y corridor axis pushes radial wall (+X) outward and tilts convex normal.
        let bulge = DeformFieldPod::new(
            DeformPrimitiveKind::CorridorBulge,
            [0.0, 0.0, 0.0],
            0.12,
            [0.0, 1.0, 0.0],
            0.022,
            [0.0, 0.0, 0.0],
            2.0,
            0,
            DEFORM_REGION_HEAD_FACE,
            0,
        );
        let (p_bulge, n_bulge) =
            evaluate_deform_vertex_cpu(Vec3::new(0.04, 0.02, 0.0), Vec3::X, &[bulge]);
        assert!(p_bulge.x > 0.045, "corridor bulge must push cheek/wall outward: {p_bulge:?}");
        assert!(n_bulge.x > 0.0 && n_bulge.y > 0.01, "convex bulge slope tilts outward: {n_bulge:?}");

        // 3. SurfaceDrag pulls skin along aux_vec (+Y).
        let drag = DeformFieldPod::new(
            DeformPrimitiveKind::SurfaceDrag,
            [0.0, 0.0, 0.0],
            0.10,
            [0.0, 1.0, 0.0],
            0.015,
            [0.0, 1.0, 0.0],
            2.0,
            0,
            DEFORM_REGION_PELVIS_LOWER,
            0,
        );
        let (p_drag, _) = evaluate_deform_vertex_cpu(Vec3::new(0.02, 0.0, 0.0), Vec3::X, &[drag]);
        assert!(p_drag.y > 0.008, "surface drag must shift vertex along aux_vec: {p_drag:?}");
        assert!((p_drag.x - 0.02).abs() < 1e-6);

        // 4. SquashVolume compresses axially toward contact plane while bulging radially outward.
        let squash = DeformFieldPod::new(
            DeformPrimitiveKind::SquashVolume,
            [0.0, 0.0, 0.0],
            0.12,
            [0.0, 1.0, 0.0],
            0.020,
            [0.0, 0.0, 0.0],
            2.0,
            0,
            DEFORM_REGION_PELVIS_LOWER,
            DEFORM_FLAG_VOLUME_PRESERVE,
        );
        let (p_sq, _) =
            evaluate_deform_vertex_cpu(Vec3::new(0.03, 0.04, 0.0), Vec3::X, &[squash]);
        assert!(p_sq.x > 0.03, "squash volume must bulge radially outward: {p_sq:?}");
        assert!(p_sq.y < 0.04, "squash volume must compress axially toward plane: {p_sq:?}");

        // 5. RadialStretch dilates orifice radially outward with full plateau inside inner_radius (aux_vec.x).
        let stretch = DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            [0.0, 0.0, 0.0],
            0.10,
            [0.0, 1.0, 0.0],
            0.016,
            [0.025, 0.0, 0.0],
            2.0,
            0,
            DEFORM_REGION_HEAD_FACE,
            0,
        );
        let (p_lip_inner, _) =
            evaluate_deform_vertex_cpu(Vec3::new(0.010, 0.0, 0.0), Vec3::X, &[stretch]);
        assert!(
            ((p_lip_inner.x - 0.010) - 0.016).abs() < 1e-5,
            "inner orifice lip within inner_radius should get full dilation: {p_lip_inner:?}"
        );
        let (p_cheek_outer, _) =
            evaluate_deform_vertex_cpu(Vec3::new(0.060, 0.0, 0.0), Vec3::X, &[stretch]);
        assert!(
            p_cheek_outer.x > 0.060 && (p_cheek_outer.x - 0.060) < 0.016,
            "outer cheek ring should smoothly taper off: {p_cheek_outer:?}"
        );
    }

    #[test]
    fn displacement_clamp_and_nan_inf_resilience() {
        // Stacking 6 maximal indents must clamp cleanly to MAX_VERTEX_DISPLACEMENT_M (0.065m).
        let mut stack = Vec::new();
        for _ in 0..6 {
            stack.push(DeformFieldPod::new(
                DeformPrimitiveKind::Indent,
                [0.0, 0.0, 0.0],
                0.20,
                [0.0, 0.0, -1.0],
                0.060,
                [0.0, 0.0, 0.0],
                2.0,
                0,
                DEFORM_REGION_ALL,
                0,
            ));
        }
        let (p_clamped, n_clamped) = evaluate_deform_vertex_cpu(Vec3::ZERO, Vec3::Z, &stack);
        assert!(
            (p_clamped.length() - MAX_VERTEX_DISPLACEMENT_M).abs() < 1e-4,
            "stacked displacement must clamp to 65mm, got {}",
            p_clamped.length()
        );
        assert!(n_clamped.is_finite() && (n_clamped.length() - 1.0).abs() < 1e-4);

        // Hostile NaN/Inf primitive + NaN/Inf vertex must produce finite outputs with zero panics.
        let hostile = DeformFieldPod {
            center_world: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY],
            radius_m: f32::NAN,
            axis_world: [0.0, 0.0, 0.0],
            strength_m: f32::INFINITY,
            aux_vec: [f32::NAN, f32::INFINITY, -f32::INFINITY],
            falloff_pow: f32::NAN,
            kind: 999,
            actor_slot: 0,
            region_mask: 0,
            flags: 0,
        };
        let sanitized = hostile.sanitized();
        assert!(sanitized.center_world.iter().all(|v| v.is_finite()));
        assert!(sanitized.radius_m >= MIN_DEFORM_RADIUS_M);
        assert!((Vec3::from_array(sanitized.axis_world).length() - 1.0).abs() < 1e-5);
        assert_eq!(sanitized.strength_m, 0.0);
        assert_eq!(sanitized.kind, DeformPrimitiveKind::Indent.as_u32());

        let (p_safe, n_safe) = evaluate_deform_vertex_cpu(
            Vec3::new(f32::NAN, 1.0, f32::INFINITY),
            Vec3::new(f32::NAN, 0.0, 0.0),
            &[hostile],
        );
        assert!(p_safe.is_finite() && n_safe.is_finite());
        assert!((n_safe.length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn active_actor_cap_and_tier1_vs_tier2_coverage_attenuation() {
        let mut buf = ActorDeformBuffer::with_default_capacity();
        buf.clear_for_tick(42);

        // Register 10 actors -> strictly capped at MAX_DEFORM_ACTORS (8).
        for i in 1..=10u32 {
            let h = EntityHandle::new(i, 1);
            let slot = buf.register_actor(h, 0);
            if i <= MAX_DEFORM_ACTORS as u32 {
                assert_eq!(slot, Some(i - 1));
            } else {
                assert_eq!(slot, None);
            }
        }
        assert_eq!(buf.actors.len(), MAX_DEFORM_ACTORS);
        assert_eq!(buf.dropped_actor_count, 2);

        // Per-actor cap of 24 primitives enforced cleanly.
        for j in 0..30u32 {
            let ok = buf.push_primitive(DeformFieldPod::new(
                DeformPrimitiveKind::Indent,
                [j as f32 * 0.01, 0.0, 0.0],
                0.08,
                [0.0, 1.0, 0.0],
                0.01,
                [0.0; 3],
                2.0,
                0,
                DEFORM_REGION_TORSO_CHEST,
                0,
            ));
            assert_eq!(ok, (j as usize) < MAX_DEFORM_PRIMITIVES_PER_ACTOR);
        }
        assert_eq!(buf.primitives_for_actor(EntityHandle::new(1, 1)).len(), 24);
        assert_eq!(buf.dropped_primitive_count, 6);

        // Tier 1 coverage: covered region gets 0.25 gain + MICRO_SURFACE_ONLY flag; vanilla gets 1.0.
        let head_covered = DeformTierCoverage::from_region_mask(DEFORM_REGION_HEAD_FACE);
        let (g_head, f_head) = head_covered.gain_and_flags_for_region(DEFORM_REGION_HEAD_FACE, 0);
        assert!((g_head - 0.25).abs() < 1e-6);
        assert_ne!(f_head & DEFORM_FLAG_MICRO_SURFACE_ONLY, 0);

        let (g_pelvis, f_pelvis) =
            head_covered.gain_and_flags_for_region(DEFORM_REGION_PELVIS_LOWER, 0);
        assert!((g_pelvis - 1.0).abs() < 1e-6);
        assert_eq!(f_pelvis & DEFORM_FLAG_MICRO_SURFACE_ONLY, 0);

        let vanilla = DeformTierCoverage::vanilla();
        assert!(!vanilla.is_tier1_covered(DEFORM_REGION_HEAD_FACE));
        assert_eq!(vanilla.gain_and_flags_for_region(DEFORM_REGION_HEAD_FACE, 0), (1.0, 0));

        // Zero-reallocation reuse across ticks.
        let actors_cap = buf.actors.capacity();
        let prims_cap = buf.primitives.capacity();
        buf.clear_for_tick(43);
        assert_eq!(buf.actors.capacity(), actors_cap);
        assert_eq!(buf.primitives.capacity(), prims_cap);
        assert_eq!(buf.tick, 43);
    }

    #[test]
    fn mouth_and_pelvis_corridor_and_surface_contact_emission() {
        let mouth_geo = CorridorGeometry {
            entry_radius_m: 0.012,
            min_depth_m: 0.0,
            max_depth_m: 0.14,
            curve_bend_deg: [0.0, 0.0],
            max_cone_deg: 25.0,
        };
        let pelvis_geo = CorridorGeometry {
            entry_radius_m: 0.014,
            min_depth_m: 0.0,
            max_depth_m: 0.16,
            curve_bend_deg: [12.0, 0.0],
            max_cone_deg: 28.0,
        };
        let pelvis_waypoints = [
            DepthWaypoint {
                depth_m: 0.0,
                offset_local: [0.0, 0.0, 0.0],
                ..Default::default()
            },
            DepthWaypoint {
                depth_m: 0.14,
                offset_local: [0.0, 0.0, 0.025],
                ..Default::default()
            },
        ];

        // Solve mouth corridor with an inward thrust stroke.
        let mouth_world = TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.55), Quat::IDENTITY);
        let mut mouth_hyst = CorridorHysteresisState::default();
        let mut mouth_out = solve_corridor_contact_extended(
            &CorridorSolveInput {
                corridor_world: mouth_world,
                corridor: mouth_geo.clone(),
                probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.05, 1.55), Quat::IDENTITY),
                probe_tip_world: Vec3::new(0.0, 0.10, 1.55),
                probe_radius_m: 0.024,
                chain: None,
                prev_depth_m: Some(0.04),
                dt: 1.0 / 60.0,
                probe_yield: 0.5,
                corridor_yield: 0.5,
            },
            &CorridorExtendedOptions::default(),
            Some(&mut mouth_hyst),
        );
        // Simulate peak reversal impact so all 4 corridor primitives fire cleanly.
        mouth_out.base.telemetry.impact_impulse = 0.65;
        mouth_out.base.telemetry.stroke_drag_m = 0.008;

        // Solve pelvis corridor on a second actor with Tier 1 pelvic helper coverage vs vanilla mouth.
        let pelvis_world = TransformPod::from_glam(Vec3::new(0.5, 0.0, 0.95), Quat::IDENTITY);
        let mut pelvis_hyst = CorridorHysteresisState::default();
        let mut pelvis_out = solve_corridor_contact_extended(
            &CorridorSolveInput {
                corridor_world: pelvis_world,
                corridor: pelvis_geo.clone(),
                probe_base_world: TransformPod::from_glam(Vec3::new(0.5, -0.04, 0.95), Quat::IDENTITY),
                probe_tip_world: Vec3::new(0.5, 0.12, 0.95),
                probe_radius_m: 0.026,
                chain: None,
                prev_depth_m: Some(0.07),
                dt: 1.0 / 60.0,
                probe_yield: 0.5,
                corridor_yield: 0.5,
            },
            &CorridorExtendedOptions {
                waypoints: &pelvis_waypoints,
                ..Default::default()
            },
            Some(&mut pelvis_hyst),
        );
        pelvis_out.base.telemetry.impact_impulse = 0.50;
        pelvis_out.base.telemetry.stroke_drag_m = 0.006;

        let mut buf = ActorDeformBuffer::with_default_capacity();
        buf.clear_for_tick(10);
        let actor_a = EntityHandle::new(100, 1);
        let actor_b = EntityHandle::new(200, 1);
        let slot_a = buf.register_actor(actor_a, 0).unwrap();
        let slot_b = buf.register_actor(actor_b, DEFORM_REGION_PELVIS_LOWER).unwrap();

        let mouth_n = buf.emit_corridor_deform_fields(
            mouth_world,
            &mouth_geo,
            &[],
            &mouth_out,
            0.024,
            DEFORM_REGION_HEAD_FACE,
            slot_a,
            buf.actor_coverage(slot_a),
        );
        assert_eq!(mouth_n, 4, "mouth corridor should emit Stretch + Bulge + Drag + Squash");

        let pelvis_n = buf.emit_corridor_deform_fields(
            pelvis_world,
            &pelvis_geo,
            &pelvis_waypoints,
            &pelvis_out,
            0.026,
            DEFORM_REGION_PELVIS_LOWER,
            slot_b,
            buf.actor_coverage(slot_b),
        );
        assert_eq!(pelvis_n, 4, "pelvis corridor should emit Stretch + Bulge + Drag + Squash");

        let mouth_prims = buf.primitives_for_actor(actor_a);
        let pelvis_prims = buf.primitives_for_actor(actor_b);
        assert!(mouth_prims.iter().any(|p| p.primitive_kind() == DeformPrimitiveKind::RadialStretch));
        assert!(mouth_prims.iter().any(|p| p.primitive_kind() == DeformPrimitiveKind::CorridorBulge));
        assert!(mouth_prims.iter().any(|p| p.primitive_kind() == DeformPrimitiveKind::SurfaceDrag));
        assert!(mouth_prims.iter().any(|p| p.primitive_kind() == DeformPrimitiveKind::SquashVolume));
        // Vanilla actor A has no MICRO_SURFACE_ONLY flag; Tier 1-covered actor B does and is attenuated.
        assert!(mouth_prims.iter().all(|p| (p.flags & DEFORM_FLAG_MICRO_SURFACE_ONLY) == 0));
        assert!(pelvis_prims.iter().all(|p| (p.flags & DEFORM_FLAG_MICRO_SURFACE_ONLY) != 0));
        assert!(
            pelvis_prims[0].strength_m < mouth_prims[0].strength_m,
            "Tier 1-covered pelvis should be attenuated relative to vanilla mouth"
        );

        // External hand-on-chest VolumePairContact emits Indent + SquashVolume on volume B (chest).
        let hand_contact = VolumePairContact {
            signed_distance_m: -0.012,
            penetration_mm: 12.0,
            witness_a: [0.0, -0.15, 1.30],
            witness_b: [0.0, -0.14, 1.30],
            normal: [0.0, -1.0, 0.0], // points from torso B toward hand A -> indent B along +Y
        };
        let contact_n = buf.emit_surface_contact_deform_field(
            &hand_contact,
            0.05,
            false,
            DEFORM_REGION_TORSO_CHEST,
            slot_a,
            buf.actor_coverage(slot_a),
        );
        assert_eq!(contact_n, 2);

        // Verify packed contiguous GPU tables index each actor cleanly and CPU mesh deform runs smoothly.
        let (headers, packed) = buf.build_packed_gpu_tables();
        assert_eq!(headers[0].primitive_offset, 0);
        assert_eq!(headers[0].primitive_count, 6);
        assert_eq!(headers[1].primitive_offset, 6);
        assert_eq!(headers[1].primitive_count, 4);
        assert_eq!(packed.len(), 10);

        let verts = [[0.012, 0.0, 1.55], [0.0, -0.14, 1.30]];
        let norms = [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0]];
        let (out_p, out_n) = deform_mesh_vertices_cpu(&verts, &norms, &packed[0..6]);
        assert!(out_p[0][0] > 0.012, "mouth lip vertex must open outward");
        assert!(out_p[1][1] > -0.14, "chest surface vertex must indent inward (+Y)");
        assert!(out_n.iter().all(|n| n.iter().all(|v| v.is_finite())));
    }

    #[test]
    fn facial_soft_tissue_deform_fields_emits_perioral_stretch_and_bilateral_cheek_bulges_clamped_18mm()
    {
        let mut buf = ActorDeformBuffer::with_default_capacity();
        buf.clear_for_tick(42);
        let actor = EntityHandle::new(77, 1);
        let slot = buf.register_actor(actor, 0).unwrap();

        let mouth_world = TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.55), glam::Quat::IDENTITY);
        let solve = CorridorExtendedOutput {
            base: crate::corridor::CorridorSolveOutput {
                probe_position_correction_world: Vec3::ZERO,
                corridor_position_correction_world: Vec3::ZERO,
                probe_target_rot_world: glam::Quat::IDENTITY,
                corridor_target_rot_world: glam::Quat::IDENTITY,
                clamped_depth_m: 0.08,
                chain_bone_overrides: Vec::new(),
                telemetry: crate::corridor::CorridorContactTelemetry {
                    depth_m: 0.08,
                    normalized_depth: 0.85,
                    radial_offset_m: [0.022, 0.0], // shifted toward left cheek (+X)
                    radial_strain: 2.5,
                    anticipated_radial_strain: 2.0,
                    effective_probe_radius_m: 0.055, // deliberately large to test 18 mm clamp
                    entry_contact: true,
                    deep_bulge_factor: 1.4,
                    ..crate::corridor::CorridorContactTelemetry::default()
                },
                kinematics_target: crate::corridor::KinematicsTarget::default(),
            },
            approach_weight: 1.0,
            cone_locked: true,
            effective_cone_limit_deg: 28.0,
            hand_grip: Default::default(),
            sdf_sampled: false,
            sdf_clearance_m: None,
            sdf_lumen_radius_m: None,
        };

        let n = buf.emit_facial_soft_tissue_deform_fields(
            mouth_world,
            &solve,
            0.055,
            slot,
            DeformTierCoverage::vanilla(),
        );
        assert_eq!(n, 3, "expected 1 perioral RadialStretch + 2 bilateral cheek CorridorBulges");

        let prims = buf.primitives_for_actor(actor);
        assert_eq!(prims.len(), 3);
        assert_eq!(prims[0].primitive_kind(), DeformPrimitiveKind::RadialStretch);
        assert_eq!(prims[1].primitive_kind(), DeformPrimitiveKind::CorridorBulge);
        assert_eq!(prims[2].primitive_kind(), DeformPrimitiveKind::CorridorBulge);

        for p in &prims {
            assert_eq!(p.region_mask, DEFORM_REGION_HEAD_FACE);
            assert_ne!(p.flags & DEFORM_FLAG_VOLUME_PRESERVE, 0);
            assert!(
                p.strength_m <= MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M + 1e-6,
                "facial soft-tissue strength exceeded 18 mm: {}",
                p.strength_m
            );
        }
        // Left cheek (+X) has larger offset center x > 0, right cheek has x < 0.
        assert!(prims[1].center_world[0] > 0.0);
        assert!(prims[2].center_world[0] < 0.0);
    }

    #[test]
    fn anisotropic_elliptical_radial_stretch_circular_fallback_parity_and_asymmetry() {
        // 1. Circular fallback bit-parity: DEFORM_FLAG_ANISOTROPIC_ELLIPSE with (1.0, 1.0) or (0.0, 0.0)
        //    must match legacy circular RadialStretch across canonical and arbitrarily tilted axes.
        let axes = [
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::new(0.35, 0.82, -0.45).normalize(),
        ];
        let sample_offsets = [
            Vec3::new(0.015, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.015),
            Vec3::new(0.042, 0.018, -0.029),
            Vec3::new(-0.055, -0.010, 0.031),
            Vec3::new(0.095, 0.0, 0.0),
        ];

        for axis in axes {
            let circular = DeformFieldPod::new(
                DeformPrimitiveKind::RadialStretch,
                [0.1, -0.2, 1.1],
                0.10,
                axis.to_array(),
                0.018,
                [0.024, 0.0, 0.0],
                2.0,
                0,
                DEFORM_REGION_PELVIS_LOWER,
                0,
            );
            let aniso_unit = DeformFieldPod::new(
                DeformPrimitiveKind::RadialStretch,
                [0.1, -0.2, 1.1],
                0.10,
                axis.to_array(),
                0.018,
                [0.024, 1.0, 1.0],
                2.0,
                0,
                DEFORM_REGION_PELVIS_LOWER,
                DEFORM_FLAG_ANISOTROPIC_ELLIPSE,
            );
            let aniso_zero_fallback = DeformFieldPod::new(
                DeformPrimitiveKind::RadialStretch,
                [0.1, -0.2, 1.1],
                0.10,
                axis.to_array(),
                0.018,
                [0.024, 0.0, 0.0],
                2.0,
                0,
                DEFORM_REGION_PELVIS_LOWER,
                DEFORM_FLAG_ANISOTROPIC_ELLIPSE,
            );
            assert_eq!(aniso_unit.aux_vec[1], 1.0);
            assert_eq!(aniso_unit.aux_vec[2], 1.0);
            assert_eq!(aniso_zero_fallback.aux_vec[1], 1.0);
            assert_eq!(aniso_zero_fallback.aux_vec[2], 1.0);

            let center = Vec3::from_array(circular.center_world);
            for off in sample_offsets {
                let p = center + off;
                let n = off.normalize_or(Vec3::X);
                let (d_circ, h_circ) = evaluate_single_primitive(&circular, p, n, 0.004);
                let (d_unit, h_unit) = evaluate_single_primitive(&aniso_unit, p, n, 0.004);
                let (d_zero, h_zero) = evaluate_single_primitive(&aniso_zero_fallback, p, n, 0.004);
                assert_eq!(h_circ, h_unit);
                assert_eq!(h_circ, h_zero);
                assert!(
                    (d_circ - d_unit).length() < 1e-6,
                    "circular vs unit-ellipse mismatch on axis {axis:?} at {off:?}: circ={d_circ:?}, unit={d_unit:?}"
                );
                assert!(
                    (d_circ - d_zero).length() < 1e-6,
                    "circular vs zero-ratio fallback mismatch: circ={d_circ:?}, zero={d_zero:?}"
                );

                let (vp_c, vn_c) = evaluate_deform_vertex_cpu(p, n, &[circular]);
                let (vp_u, vn_u) = evaluate_deform_vertex_cpu(p, n, &[aniso_unit]);
                assert!((vp_c - vp_u).length() < 1e-6);
                assert!((vn_c - vn_u).length() < 1e-5);
            }
        }

        // 2. Elliptical asymmetry along canonical +Y corridor axis:
        //    Horizontal oval (rx_ratio = 1.6, rz_ratio = 0.65): +X stretches farther and wider than +Z.
        let horiz_oval = DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            [0.0, 0.0, 0.0],
            0.08,
            [0.0, 1.0, 0.0],
            0.015,
            [0.020, 1.6, 0.65],
            2.0,
            0,
            DEFORM_REGION_HEAD_FACE,
            DEFORM_FLAG_ANISOTROPIC_ELLIPSE,
        );
        let (dx_near, _) =
            evaluate_single_primitive(&horiz_oval, Vec3::new(0.030, 0.0, 0.0), Vec3::X, 0.0);
        let (dz_near, _) =
            evaluate_single_primitive(&horiz_oval, Vec3::new(0.0, 0.0, 0.030), Vec3::Z, 0.0);
        assert!(
            dx_near.x > dz_near.z * 3.0 && dz_near.z > 1e-4,
            "horizontal oval must stretch strongly more along +X than +Z: dx={dx_near:?}, dz={dz_near:?}"
        );

        // Beyond circular radius (0.10 > 0.08) along major +X axis (eff_dist = 0.0625 < 0.08): still active!
        let (dx_far, hit_far) =
            evaluate_single_primitive(&horiz_oval, Vec3::new(0.10, 0.0, 0.0), Vec3::X, 0.0);
        assert!(hit_far && dx_far.x > 1e-5, "major axis beyond radius_m must stay active: {dx_far:?}");

        // Inside circular radius (0.06 < 0.08) along minor +Z axis (eff_dist = 0.0923 >= 0.08): cleanly zero!
        let (dz_cut, _) =
            evaluate_single_primitive(&horiz_oval, Vec3::new(0.0, 0.0, 0.06), Vec3::Z, 0.0);
        assert_eq!(dz_cut, Vec3::ZERO, "minor axis outside ellipse boundary must vanish: {dz_cut:?}");

        // Vertical slit (rx_ratio = 0.65, rz_ratio = 1.6): flips asymmetry so +Z > +X.
        let vert_slit = DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            [0.0, 0.0, 0.0],
            0.08,
            [0.0, 1.0, 0.0],
            0.015,
            [0.020, 0.65, 1.6],
            2.0,
            0,
            DEFORM_REGION_PELVIS_LOWER,
            DEFORM_FLAG_ANISOTROPIC_ELLIPSE,
        );
        let (vx, _) =
            evaluate_single_primitive(&vert_slit, Vec3::new(0.030, 0.0, 0.0), Vec3::X, 0.0);
        let (vz, _) =
            evaluate_single_primitive(&vert_slit, Vec3::new(0.0, 0.0, 0.030), Vec3::Z, 0.0);
        assert!(
            vz.z > vx.x * 3.0 && vx.x > 1e-4,
            "vertical slit must stretch strongly more along +Z than +X: vx={vx:?}, vz={vz:?}"
        );
        assert!((dx_near.x - vz.z).abs() < 1e-6 && (dz_near.z - vx.x).abs() < 1e-6);
    }

    #[test]
    fn emit_orifice_soft_tissue_deform_fields_emits_anisotropic_primitives_and_respects_cap() {
        let mut buf = ActorDeformBuffer::with_default_capacity();
        buf.clear_for_tick(99);
        let actor = EntityHandle::new(501, 1);
        let slot = buf.register_actor(actor, 0).unwrap();

        let orifice_world = TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.92), Quat::IDENTITY);
        let solve = CorridorExtendedOutput {
            base: crate::corridor::CorridorSolveOutput {
                probe_position_correction_world: Vec3::ZERO,
                corridor_position_correction_world: Vec3::ZERO,
                probe_target_rot_world: Quat::IDENTITY,
                corridor_target_rot_world: Quat::IDENTITY,
                clamped_depth_m: 0.09,
                chain_bone_overrides: Vec::new(),
                telemetry: crate::corridor::CorridorContactTelemetry {
                    depth_m: 0.09,
                    normalized_depth: 0.60,
                    radial_strain: 1.25,
                    anticipated_radial_strain: 1.10,
                    effective_probe_radius_m: 0.026,
                    entry_contact: true,
                    stroke_drag_m: 0.007,
                    follow_through_m: 0.002,
                    deep_bulge_factor: 0.85,
                    ..Default::default()
                },
                kinematics_target: crate::corridor::KinematicsTarget::default(),
            },
            approach_weight: 1.0,
            cone_locked: true,
            effective_cone_limit_deg: 25.0,
            hand_grip: Default::default(),
            sdf_sampled: false,
            sdf_clearance_m: None,
            sdf_lumen_radius_m: None,
        };

        // Elliptical pelvic opening (narrow X = 12 mm, taller Z = 26 mm).
        let n = buf.emit_orifice_soft_tissue_deform_fields(
            orifice_world,
            [0.012, 0.026],
            &[],
            [10.0, 0.0],
            0.15,
            &solve,
            0.026,
            1.15,
            DEFORM_REGION_PELVIS_LOWER,
            slot,
            DeformTierCoverage::vanilla(),
        );
        assert_eq!(n, 3, "expected RadialStretch + CorridorBulge + SurfaceDrag");

        let prims = buf.primitives_for_actor(actor);
        assert_eq!(prims.len(), 3);
        assert_eq!(prims[0].primitive_kind(), DeformPrimitiveKind::RadialStretch);
        assert_ne!(prims[0].flags & DEFORM_FLAG_ANISOTROPIC_ELLIPSE, 0);
        assert!(
            prims[0].aux_vec[2] > prims[0].aux_vec[1],
            "vertical slit should encode rz_ratio > rx_ratio, got {:?}",
            prims[0].aux_vec
        );
        assert_eq!(prims[1].primitive_kind(), DeformPrimitiveKind::CorridorBulge);
        assert_eq!(prims[2].primitive_kind(), DeformPrimitiveKind::SurfaceDrag);

        // Repeated calls must never exceed MAX_DEFORM_PRIMITIVES_PER_ACTOR (24).
        for _ in 0..12 {
            buf.emit_orifice_soft_tissue_deform_fields(
                orifice_world,
                [0.012, 0.026],
                &[],
                [10.0, 0.0],
                0.15,
                &solve,
                0.026,
                1.15,
                DEFORM_REGION_PELVIS_LOWER,
                slot,
                DeformTierCoverage::vanilla(),
            );
        }
        assert_eq!(
            buf.primitives_for_actor(actor).len(),
            MAX_DEFORM_PRIMITIVES_PER_ACTOR
        );
        assert!(buf.dropped_primitive_count > 0);
    }

    #[test]
    fn vs2_c2_saturation_rolled_normals_and_temporal_velocity_delta() {
        // 1. C2 saturation: stacking 2 indents (~0.072m raw) exceeds 75% knee (0.04875m) cleanly
        // and stays strictly monotonic below MAX_VERTEX_DISPLACEMENT_M (0.065m).
        let prim_a = DeformFieldPod::new(
            DeformPrimitiveKind::Indent,
            [0.0, 0.0, 0.0],
            0.20,
            [0.0, 0.0, 1.0],
            0.036,
            [0.0; 3],
            2.0,
            0,
            DEFORM_REGION_ALL,
            0,
        );
        let prim_b = DeformFieldPod::new(
            DeformPrimitiveKind::Indent,
            [0.0, 0.0, 0.0],
            0.20,
            [0.0, 0.0, 1.0],
            0.036,
            [0.0; 3],
            2.0,
            0,
            DEFORM_REGION_ALL,
            0,
        );
        let (p_sat, _) = evaluate_deform_vertex_cpu(Vec3::ZERO, Vec3::Z, &[prim_a, prim_b]);
        assert!(
            p_sat.z > 0.75 * MAX_VERTEX_DISPLACEMENT_M && p_sat.z < MAX_VERTEX_DISPLACEMENT_M,
            "raw 72mm must smoothly saturate between 48.75mm knee and 65mm asymptote, got {}",
            p_sat.z
        );

        // 2. Rolled-rim normal continuity beyond 90 degrees (dot(raw_n, unit_n) < 0).
        let rim = DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            [0.0, 0.0, 0.0],
            0.030,
            [0.0, 0.0, 1.0],
            0.045,
            [0.005, 0.0, 0.0],
            2.0,
            0,
            DEFORM_REGION_ALL,
            0,
        );
        let (_, n_roll) = evaluate_deform_vertex_cpu(
            Vec3::new(0.014, 0.0, 0.0),
            Vec3::new(0.95, 0.0, 0.312).normalize(),
            &[rim],
        );
        assert!(n_roll.is_finite() && (n_roll.length() - 1.0).abs() < 1e-4);

        // 3. Temporal velocity delta (d_curr - d_prev) for TAA/DLSS motion vectors.
        let prev = DeformFieldPod::new(
            DeformPrimitiveKind::Indent,
            [0.0, 0.0, 0.0],
            0.12,
            [0.0, 1.0, 0.0],
            0.015,
            [0.0; 3],
            2.0,
            0,
            DEFORM_REGION_ALL,
            0,
        );
        let curr = DeformFieldPod::new(
            DeformPrimitiveKind::Indent,
            [0.0, 0.0, 0.0],
            0.12,
            [0.0, 1.0, 0.0],
            0.025,
            [0.0; 3],
            2.0,
            0,
            DEFORM_REGION_ALL,
            0,
        );
        let (_, _, vel_grow) =
            evaluate_deform_vertex_velocity_cpu(Vec3::ZERO, Vec3::Y, &[curr], &[prev], None, 0);
        assert!(
            (vel_grow.y - 0.010).abs() < 1e-4,
            "growing indent must yield +10mm Y velocity delta, got {:?}",
            vel_grow
        );
        let (_, _, vel_release) =
            evaluate_deform_vertex_velocity_cpu(Vec3::ZERO, Vec3::Y, &[], &[curr], None, 0);
        assert!(
            (vel_release.y + 0.025).abs() < 1e-4,
            "releasing back to rest must yield -25mm Y velocity delta, got {:?}",
            vel_release
        );
    }
}
