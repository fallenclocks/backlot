//! Generalized profile-driven anatomical soft-tissue solver.
//!
//! Unifies oral/facial, pelvic (vaginal/anal), glute cleft, chest cleavage, and arbitrary
//! body-mod `[soft_tissue_profiles.<name>]` regions under a single deterministic viscoelastic
//! creep/rebound engine with graceful Tier 1 (`@role:aux.*` / `@role:face.*` bone overrides) ->
//! Tier 2 (anisotropic elliptical `DeformFieldPod` GPU intents) degradation.
//!
//! **Hard Invariants:**
//! - Every emitted [`BonePoseOverride`] strictly enforces `local_scale: None` (never scales bones).
//! - Oral/facial bindings strictly exclude `*Eye*`, `*Brow*`, `*Lid*`, and `*Skin` bones.
//! - Zero RDR2-specific bone indices, hashes, or model names.

use std::collections::BTreeMap;

use backlot_bridge::{resolve_bone_id, BonePoseOverride, EntityHandle, TransformPod};
use glam::{Quat, Vec3};

use crate::{
    body_profile::{
        ResolvedBodyProfile, SoftTissueClusterBinding, SoftTissueProfileSpec,
        SoftTissueRegionPreset, AUX_ROLE_CHEST_L, AUX_ROLE_CHEST_R, AUX_ROLE_GLUTE_L,
        AUX_ROLE_GLUTE_R, AUX_ROLE_LABIA_L, AUX_ROLE_LABIA_R, AUX_ROLE_PELVIS_RING_BOT,
        AUX_ROLE_PELVIS_RING_L, AUX_ROLE_PELVIS_RING_R, AUX_ROLE_PELVIS_RING_TOP,
        AUX_ROLE_PERINEUM, AUX_ROLE_SPHINCTER_RING,
    },
    corridor::CorridorContactTelemetry,
    deform_field::{
        ActorDeformBuffer, DeformFieldPod, DeformPrimitiveKind, DeformTierCoverage,
        DEFORM_FLAG_ANISOTROPIC_ELLIPSE, DEFORM_FLAG_VOLUME_PRESERVE, DEFORM_REGION_ALL,
        DEFORM_REGION_BELLY, DEFORM_REGION_HEAD_FACE, DEFORM_REGION_PELVIS_LOWER,
        DEFORM_REGION_TORSO_CHEST, MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M,
        MAX_VERTEX_DISPLACEMENT_M,
    },
    facial::{is_facial_bone_name, AnatomicalFacialInput, AnatomicalFacialSolver},
};

/// Fast elastic tissue response time constant (60 ms).
pub const SOFT_TISSUE_ELASTIC_TAU_SEC: f32 = 0.060;

/// Maximum per-bone soft-tissue translation magnitude in meters (`40 mm`) preventing mesh tearing.
pub const MAX_SOFT_TISSUE_BONE_DISP_M: f32 = 0.040;

/// Maximum per-bone soft-tissue rotation magnitude in degrees (`38 deg`).
pub const MAX_SOFT_TISSUE_BONE_ROT_DEG: f32 = 38.0;

/// Returns `true` if `bone_name` matches a forbidden ocular/brow/lid/skin facial bone pattern
/// (`*Eye*`, `*Brow*`, `*Lid*`, `*Skin`) that must NEVER be driven by oral/facial soft-tissue
/// bindings.
#[inline]
pub fn is_excluded_oral_facial_bone(bone_name: &str) -> bool {
    let lower = bone_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    lower.contains("eye")
        || lower.contains("brow")
        || lower.contains("lid")
        || lower.contains("skin")
}

/// Per-actor, per-region viscoelastic creep, rebound, and phase-delay memory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoftTissueRegionState {
    /// Fast elastic opening component (`0.0..=1.5`).
    pub elastic_opening: f32,
    /// Slow sustained viscoelastic creep component (`0.0..=1.5`).
    pub creep_opening: f32,
    /// Damped viscoelastic rebound velocity (`1/s`).
    pub rebound_vel: f32,
    /// Exponentially smoothed signed axial skin drag (meters).
    pub smoothed_drag_m: f32,
    /// Exponentially smoothed deep-wall bulge factor (`0.0..=1.5`).
    pub smoothed_bulge: f32,
    /// Per-cluster phase-delayed opening envelopes keyed by cluster `role_token`.
    pub cluster_envelopes: BTreeMap<String, f32>,
    /// Dedicated facial synergy solver used when resolving [`SoftTissueRegionPreset::Oral`].
    pub facial_solver: AnatomicalFacialSolver,
}

impl SoftTissueRegionState {
    /// Combined elastic + viscoelastic creep opening magnitude (`0.0..=1.5`).
    #[inline]
    pub fn total_opening(&self) -> f32 {
        let sum = sanitize_finite(self.elastic_opening) + sanitize_finite(self.creep_opening);
        sum.clamp(0.0, 1.5)
    }

    /// Reset viscoelastic memory and nested facial solver back to resting zero.
    pub fn reset(&mut self) {
        self.elastic_opening = 0.0;
        self.creep_opening = 0.0;
        self.rebound_vel = 0.0;
        self.smoothed_drag_m = 0.0;
        self.smoothed_bulge = 0.0;
        self.cluster_envelopes.clear();
        self.facial_solver.reset();
    }
}

/// Persistent per-actor + region viscoelastic memory container for [`solve_anatomical_soft_tissue`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnatomicalSoftTissueState {
    regions: BTreeMap<(EntityHandle, String), SoftTissueRegionState>,
}

impl AnatomicalSoftTissueState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear viscoelastic state for all actors and regions.
    pub fn reset(&mut self) {
        self.regions.clear();
    }

    /// Clear viscoelastic state for a specific actor (e.g. on scene exit or teleport).
    pub fn reset_actor(&mut self, actor: EntityHandle) {
        self.regions.retain(|(h, _), _| *h != actor);
    }

    /// Inspect viscoelastic state for `(actor, region_key)`, if initialized.
    pub fn region_state(&self, actor: EntityHandle, region_key: &str) -> Option<&SoftTissueRegionState> {
        self.regions.get(&(actor, region_key.to_string()))
    }

    /// Mutable access to viscoelastic state for `(actor, region_key)`, initializing on first use.
    pub fn region_state_mut(
        &mut self,
        actor: EntityHandle,
        region_key: &str,
    ) -> &mut SoftTissueRegionState {
        self.regions
            .entry((actor, region_key.to_string()))
            .or_default()
    }

    /// Number of tracked `(actor, region)` memory entries.
    pub fn tracked_region_count(&self) -> usize {
        self.regions.len()
    }
}

/// Stateful wrapper around [`AnatomicalSoftTissueState`] providing an ergonomic solver entry point.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnatomicalSoftTissueSolver {
    pub state: AnatomicalSoftTissueState,
}

impl AnatomicalSoftTissueSolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.state.reset();
    }

    pub fn reset_actor(&mut self, actor: EntityHandle) {
        self.state.reset_actor(actor);
    }

    /// Solve one tick of generalized anatomical soft-tissue compliance and emit Tier 1 bone
    /// overrides (`local_scale: None`) plus Tier 2 [`DeformFieldPod`] intents.
    pub fn solve(&mut self, input: &AnatomicalSoftTissueInput<'_>) -> AnatomicalSoftTissueOutput {
        solve_anatomical_soft_tissue(&mut self.state, input)
    }
}

/// Frame-level inputs to [`solve_anatomical_soft_tissue`].
#[derive(Debug, Clone)]
pub struct AnatomicalSoftTissueInput<'a> {
    /// Target actor owning the soft-tissue region.
    pub actor: EntityHandle,
    /// Actor slot index inside [`ActorDeformBuffer`] (`0..MAX_DEFORM_ACTORS`).
    pub actor_slot: u32,
    /// Stable per-region state key (e.g. socket name or `"pelvic_vaginal"`).
    pub region_key: &'a str,
    /// Fallback anatomical preset used when `profile_name` is absent from `body_profile`.
    pub preset: SoftTissueRegionPreset,
    /// Optional explicit `[soft_tissue_profiles.<name>]` key inside `body_profile`.
    pub profile_name: Option<&'a str>,
    /// Optional resolved actor [`ResolvedBodyProfile`] supplying custom profiles and `@role:aux.*` mappings.
    pub body_profile: Option<&'a ResolvedBodyProfile>,
    /// Optional slice of live skeleton bone IDs present on this actor. When `Some`, Tier 1 overrides
    /// are emitted strictly for bones present in the live rig; absent bones fall back to Tier 2.
    pub available_bone_ids: Option<&'a [u16]>,
    /// World-space orifice/region frame (`+Y` inward, `-Y` outward, `+X` left, `+Z` up).
    pub corridor_world: TransformPod,
    /// Live corridor contact telemetry driving opening strain, drag, and deep bulge.
    pub telemetry: &'a CorridorContactTelemetry,
    /// Smooth pre-entry approach weight (`0.0..=1.0`).
    pub approach_weight: f32,
    /// Effective probe cross-sectional radius in meters.
    pub probe_radius_m: f32,
    /// Frame timestep in seconds.
    pub dt: f32,
}

/// A Tier 2 GPU deformation primitive intent emitted alongside Tier 1 bone overrides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoftTissueDeformIntent {
    /// Ready-to-upload 64-byte [`DeformFieldPod`].
    pub pod: DeformFieldPod,
    /// `true` when Tier 1 helper bones were absent and Tier 2 carries full `1.0x` deformation.
    pub is_tier1_fallback: bool,
}

/// Combined Tier 1 skeletal overrides and Tier 2 GPU deformation intents returned by
/// [`solve_anatomical_soft_tissue`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnatomicalSoftTissueOutput {
    /// Tier 1 `@role:aux.*` / `@role:face.*` / custom bone overrides (ALWAYS `local_scale: None`).
    pub bone_overrides: Vec<BonePoseOverride>,
    /// Tier 2 GPU deformation intents (anisotropic elliptical `RadialStretch`, `CorridorBulge`, `SurfaceDrag`).
    pub deform_intents: Vec<SoftTissueDeformIntent>,
    /// Effective preset resolved for this tick.
    pub resolved_preset: SoftTissueRegionPreset,
    /// Number of active Tier 1 soft-tissue bones driven this tick (`0` = pure Tier 2 fallback).
    pub active_tier1_bone_count: usize,
    /// Current viscoelastic opening magnitude (`elastic + creep`, `0.0..=1.5`).
    pub effective_opening: f32,
    /// Smooth yield-threshold activation gate (`0.0..=1.0`).
    pub yield_gate: f32,
    /// Effective elliptical opening half-axes `[rx, rz]` in meters.
    pub entry_radii_m: [f32; 2],
}

impl AnatomicalSoftTissueOutput {
    /// Push all emitted Tier 2 [`SoftTissueDeformIntent`] primitives into `buffer`,
    /// returning how many primitives were accepted within [`crate::deform_field::MAX_DEFORM_PRIMITIVES_PER_ACTOR`].
    pub fn push_deform_intents_to(&self, buffer: &mut ActorDeformBuffer) -> usize {
        let mut pushed = 0usize;
        for intent in &self.deform_intents {
            if buffer.push_primitive(intent.pod) {
                pushed += 1;
            }
        }
        pushed
    }
}

/// Build canonical engine-agnostic default profile parameters and Tier 1 cluster bindings for a
/// [`SoftTissueRegionPreset`].
pub fn default_profile_for_preset(preset: SoftTissueRegionPreset) -> SoftTissueProfileSpec {
    match preset {
        SoftTissueRegionPreset::Oral => SoftTissueProfileSpec {
            preset: SoftTissueRegionPreset::Oral,
            entry_radii_m: Some([0.024, 0.014]),
            yield_threshold: 0.12,
            compliance: 0.65,
            viscoelastic_creep_sec: 0.18,
            viscoelastic_rebound_sec: 0.25,
            tier2_bulge_gain: 1.0,
            clusters: Vec::new(),
        },
        SoftTissueRegionPreset::PelvicVaginal => SoftTissueProfileSpec {
            preset: SoftTissueRegionPreset::PelvicVaginal,
            entry_radii_m: Some([0.011, 0.024]),
            yield_threshold: 0.18,
            compliance: 0.72,
            viscoelastic_creep_sec: 0.35,
            viscoelastic_rebound_sec: 0.45,
            tier2_bulge_gain: 1.15,
            clusters: vec![
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_LABIA_L.into(),
                    axis_local: [0.96, 0.25, 0.0],
                    max_displacement_m: 0.016,
                    max_rotation_deg: 14.0,
                    rotation_axis_local: [0.0, 1.0, 0.0],
                    gain: 1.0,
                    phase_delay_sec: 0.0,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_LABIA_R.into(),
                    axis_local: [-0.96, 0.25, 0.0],
                    max_displacement_m: 0.016,
                    max_rotation_deg: 14.0,
                    rotation_axis_local: [0.0, -1.0, 0.0],
                    gain: 1.0,
                    phase_delay_sec: 0.0,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PELVIS_RING_L.into(),
                    axis_local: [1.0, 0.0, 0.0],
                    max_displacement_m: 0.014,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [0.0, 1.0, 0.0],
                    gain: 0.9,
                    phase_delay_sec: 0.02,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PELVIS_RING_R.into(),
                    axis_local: [-1.0, 0.0, 0.0],
                    max_displacement_m: 0.014,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [0.0, -1.0, 0.0],
                    gain: 0.9,
                    phase_delay_sec: 0.02,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PELVIS_RING_TOP.into(),
                    axis_local: [0.0, 0.15, 1.0],
                    max_displacement_m: 0.010,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [1.0, 0.0, 0.0],
                    gain: 0.85,
                    phase_delay_sec: 0.02,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PELVIS_RING_BOT.into(),
                    axis_local: [0.0, 0.15, -1.0],
                    max_displacement_m: 0.012,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [-1.0, 0.0, 0.0],
                    gain: 0.9,
                    phase_delay_sec: 0.03,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PERINEUM.into(),
                    axis_local: [0.0, 0.25, -0.96],
                    max_displacement_m: 0.010,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [-1.0, 0.0, 0.0],
                    gain: 0.75,
                    phase_delay_sec: 0.06,
                },
            ],
        },
        SoftTissueRegionPreset::PelvicAnal => SoftTissueProfileSpec {
            preset: SoftTissueRegionPreset::PelvicAnal,
            entry_radii_m: Some([0.010, 0.010]),
            yield_threshold: 0.28,
            compliance: 0.50,
            viscoelastic_creep_sec: 0.45,
            viscoelastic_rebound_sec: 0.55,
            tier2_bulge_gain: 1.0,
            clusters: vec![
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_SPHINCTER_RING.into(),
                    axis_local: [0.0, 1.0, 0.0],
                    max_displacement_m: 0.012,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [1.0, 0.0, 0.0],
                    gain: 1.0,
                    phase_delay_sec: 0.0,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PELVIS_RING_TOP.into(),
                    axis_local: [0.0, 0.15, 1.0],
                    max_displacement_m: 0.012,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [1.0, 0.0, 0.0],
                    gain: 0.9,
                    phase_delay_sec: 0.02,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PELVIS_RING_BOT.into(),
                    axis_local: [0.0, 0.15, -1.0],
                    max_displacement_m: 0.012,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [-1.0, 0.0, 0.0],
                    gain: 0.9,
                    phase_delay_sec: 0.02,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PELVIS_RING_L.into(),
                    axis_local: [1.0, 0.10, 0.0],
                    max_displacement_m: 0.012,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [0.0, 1.0, 0.0],
                    gain: 0.9,
                    phase_delay_sec: 0.02,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PELVIS_RING_R.into(),
                    axis_local: [-1.0, 0.10, 0.0],
                    max_displacement_m: 0.012,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [0.0, -1.0, 0.0],
                    gain: 0.9,
                    phase_delay_sec: 0.02,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_PERINEUM.into(),
                    axis_local: [0.0, 0.20, 0.98],
                    max_displacement_m: 0.008,
                    max_rotation_deg: 0.0,
                    rotation_axis_local: [1.0, 0.0, 0.0],
                    gain: 0.70,
                    phase_delay_sec: 0.05,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_GLUTE_L.into(),
                    axis_local: [0.95, 0.30, 0.0],
                    max_displacement_m: 0.018,
                    max_rotation_deg: 6.0,
                    rotation_axis_local: [0.0, 0.0, 1.0],
                    gain: 0.65,
                    phase_delay_sec: 0.04,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_GLUTE_R.into(),
                    axis_local: [-0.95, 0.30, 0.0],
                    max_displacement_m: 0.018,
                    max_rotation_deg: 6.0,
                    rotation_axis_local: [0.0, 0.0, -1.0],
                    gain: 0.65,
                    phase_delay_sec: 0.04,
                },
            ],
        },
        SoftTissueRegionPreset::GluteCleft => SoftTissueProfileSpec {
            preset: SoftTissueRegionPreset::GluteCleft,
            entry_radii_m: Some([0.016, 0.045]),
            yield_threshold: 0.10,
            compliance: 0.78,
            viscoelastic_creep_sec: 0.30,
            viscoelastic_rebound_sec: 0.40,
            tier2_bulge_gain: 1.20,
            clusters: vec![
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_GLUTE_L.into(),
                    axis_local: [0.94, 0.34, 0.0],
                    max_displacement_m: 0.026,
                    max_rotation_deg: 10.0,
                    rotation_axis_local: [0.0, 0.0, 1.0],
                    gain: 1.0,
                    phase_delay_sec: 0.0,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_GLUTE_R.into(),
                    axis_local: [-0.94, 0.34, 0.0],
                    max_displacement_m: 0.026,
                    max_rotation_deg: 10.0,
                    rotation_axis_local: [0.0, 0.0, -1.0],
                    gain: 1.0,
                    phase_delay_sec: 0.0,
                },
            ],
        },
        SoftTissueRegionPreset::ChestCleavage => SoftTissueProfileSpec {
            preset: SoftTissueRegionPreset::ChestCleavage,
            entry_radii_m: Some([0.018, 0.042]),
            yield_threshold: 0.10,
            compliance: 0.80,
            viscoelastic_creep_sec: 0.28,
            viscoelastic_rebound_sec: 0.38,
            tier2_bulge_gain: 1.25,
            clusters: vec![
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_CHEST_L.into(),
                    axis_local: [0.92, 0.35, 0.15],
                    max_displacement_m: 0.028,
                    max_rotation_deg: 12.0,
                    rotation_axis_local: [0.0, 0.0, 1.0],
                    gain: 1.0,
                    phase_delay_sec: 0.0,
                },
                SoftTissueClusterBinding {
                    role_token: AUX_ROLE_CHEST_R.into(),
                    axis_local: [-0.92, 0.35, 0.15],
                    max_displacement_m: 0.028,
                    max_rotation_deg: 12.0,
                    rotation_axis_local: [0.0, 0.0, -1.0],
                    gain: 1.0,
                    phase_delay_sec: 0.0,
                },
            ],
        },
        SoftTissueRegionPreset::Custom => SoftTissueProfileSpec {
            preset: SoftTissueRegionPreset::Custom,
            entry_radii_m: Some([0.018, 0.018]),
            yield_threshold: 0.15,
            compliance: 0.60,
            viscoelastic_creep_sec: 0.25,
            viscoelastic_rebound_sec: 0.35,
            tier2_bulge_gain: 1.0,
            clusters: Vec::new(),
        },
    }
}

/// Infer the GPU [`DeformFieldPod::region_mask`] bitmask for a soft-tissue preset and profile key.
pub fn deform_region_mask_for_preset(preset: SoftTissueRegionPreset, region_key: &str) -> u32 {
    match preset {
        SoftTissueRegionPreset::Oral => DEFORM_REGION_HEAD_FACE,
        SoftTissueRegionPreset::PelvicVaginal
        | SoftTissueRegionPreset::PelvicAnal
        | SoftTissueRegionPreset::GluteCleft => DEFORM_REGION_PELVIS_LOWER,
        SoftTissueRegionPreset::ChestCleavage => DEFORM_REGION_TORSO_CHEST,
        SoftTissueRegionPreset::Custom => {
            let lower = region_key.trim().to_ascii_lowercase();
            if lower.contains("face") || lower.contains("oral") || lower.contains("mouth") {
                DEFORM_REGION_HEAD_FACE
            } else if lower.contains("chest") || lower.contains("breast") || lower.contains("cleavage") {
                DEFORM_REGION_TORSO_CHEST
            } else if lower.contains("belly") || lower.contains("abdomen") {
                DEFORM_REGION_BELLY
            } else if lower.contains("pelv")
                || lower.contains("glute")
                || lower.contains("labia")
                || lower.contains("anal")
                || lower.contains("vagin")
                || lower.contains("hip")
            {
                DEFORM_REGION_PELVIS_LOWER
            } else {
                DEFORM_REGION_ALL
            }
        }
    }
}

/// Generalized profile-driven soft-tissue solver.
///
/// 1. Resolves `[soft_tissue_profiles.<name>]` from `input.body_profile` (merging preset defaults
///    for any unspecified fields/clusters) or falls back cleanly to [`default_profile_for_preset`].
/// 2. Advances per-actor+region viscoelastic creep & damped rebound state.
/// 3. Resolves Tier 1 `@role:aux.*` / `@role:face.*` / custom cluster bindings into clamped
///    [`BonePoseOverride`]s with strictly `local_scale: None` (and excludes `*Eye*`/`*Brow*`/
///    `*Lid*`/`*Skin` from all oral/facial bindings).
/// 4. Emits Tier 2 anisotropic elliptical [`DeformFieldPod`] intents (`RadialStretch`,
///    `CorridorBulge`, `SurfaceDrag`), providing full `1.0x` deformation when Tier 1 helper bones
///    are absent and attenuated micro-surface detail when Tier 1 bones are present.
pub fn solve_anatomical_soft_tissue(
    state: &mut AnatomicalSoftTissueState,
    input: &AnatomicalSoftTissueInput<'_>,
) -> AnatomicalSoftTissueOutput {
    // 1. Resolve effective SoftTissueProfileSpec.
    let lookup_name = input
        .profile_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(input.region_key);
    let custom_spec = input
        .body_profile
        .and_then(|bp| bp.soft_tissue_profiles.get(lookup_name));

    let resolved_preset = custom_spec.map_or(input.preset, |s| s.preset);
    let preset_defaults = default_profile_for_preset(resolved_preset);
    let spec = if let Some(cs) = custom_spec {
        SoftTissueProfileSpec {
            preset: cs.preset,
            entry_radii_m: cs.entry_radii_m.or(preset_defaults.entry_radii_m),
            yield_threshold: sanitize_unit(cs.yield_threshold),
            compliance: sanitize_unit(cs.compliance),
            viscoelastic_creep_sec: sanitize_non_neg(cs.viscoelastic_creep_sec),
            viscoelastic_rebound_sec: sanitize_non_neg(cs.viscoelastic_rebound_sec),
            tier2_bulge_gain: sanitize_non_neg(cs.tier2_bulge_gain).clamp(0.0, 2.5),
            clusters: if cs.clusters.is_empty() {
                preset_defaults.clusters.clone()
            } else {
                cs.clusters.clone()
            },
        }
    } else {
        preset_defaults
    };

    let raw_radii = spec.entry_radii_m.unwrap_or([0.016, 0.016]);
    let rx = sanitize_positive(raw_radii[0], 0.016).clamp(0.004, 0.15);
    let rz = sanitize_positive(raw_radii[1], 0.016).clamp(0.004, 0.15);
    let r_mean = (rx * rz).sqrt().max(0.004);
    let rx_ratio = (rx / r_mean).clamp(0.25, 4.0);
    let rz_ratio = (rz / r_mean).clamp(0.25, 4.0);
    let is_anisotropic = (rx_ratio - 1.0).abs() > 1e-3 || (rz_ratio - 1.0).abs() > 1e-3;

    // 2. Sanitize telemetry inputs and evaluate smooth entry-yield threshold gate.
    let tel = input.telemetry;
    let dt = if input.dt.is_finite() && input.dt > 1e-6 {
        input.dt.clamp(1e-4, 0.25)
    } else {
        1.0 / 60.0
    };
    let approach_w = sanitize_unit(input.approach_weight);
    let probe_r = if tel.effective_probe_radius_m.is_finite() && tel.effective_probe_radius_m > 1e-4
    {
        tel.effective_probe_radius_m.clamp(0.002, 0.15)
    } else {
        sanitize_positive(input.probe_radius_m, 0.020).clamp(0.002, 0.15)
    };
    let depth_n = sanitize_unit(tel.normalized_depth);
    let radial_strain = sanitize_non_neg(tel.radial_strain).clamp(0.0, 3.0);
    let ant_strain = sanitize_non_neg(tel.anticipated_radial_strain).clamp(0.0, 2.0);
    let deep_bulge = sanitize_non_neg(tel.deep_bulge_factor).clamp(0.0, 1.5);
    let raw_drag_m =
        (sanitize_finite(tel.stroke_drag_m) + sanitize_finite(tel.follow_through_m)).clamp(-0.04, 0.04);

    let drive_signal = if tel.entry_contact {
        (0.50 * (probe_r / r_mean).clamp(0.0, 2.5) * 0.5
            + 0.35 * radial_strain.clamp(0.0, 2.0) * 0.5
            + 0.35 * depth_n)
            .clamp(0.0, 1.5)
    } else {
        (approach_w * ant_strain.clamp(0.0, 1.5) * 0.45).clamp(0.0, 0.75)
    };

    let yield_thresh = sanitize_unit(spec.yield_threshold);
    let yield_gate = if yield_thresh <= 1e-4 {
        if drive_signal > 1e-4 { 1.0 } else { 0.0 }
    } else {
        let edge0 = (yield_thresh * 0.5).max(0.0);
        let edge1 = (yield_thresh * 1.5).max(edge0 + 0.05);
        smoothstep(edge0, edge1, drive_signal)
    };

    let compliance_scale = (0.35 + 0.65 * sanitize_unit(spec.compliance)).clamp(0.20, 1.0);
    let target_opening = (drive_signal * yield_gate * compliance_scale).clamp(0.0, 1.5);

    // 3. Advance per-actor+region viscoelastic creep & damped rebound memory.
    let region_state = state.region_state_mut(input.actor, input.region_key);
    if !region_state.elastic_opening.is_finite()
        || !region_state.creep_opening.is_finite()
        || !region_state.rebound_vel.is_finite()
    {
        region_state.reset();
    }

    const ELASTIC_SHARE: f32 = 0.60;
    const CREEP_SHARE: f32 = 0.40;
    let loaded = target_opening > 1e-4;
    if loaded {
        let tau_el = SOFT_TISSUE_ELASTIC_TAU_SEC;
        let tau_cr = sanitize_non_neg(spec.viscoelastic_creep_sec).max(0.02);
        let k_el = (1.0 - (-dt / tau_el).exp()).clamp(0.0, 1.0);
        let k_cr = (1.0 - (-dt / tau_cr).exp()).clamp(0.0, 1.0);
        let prev_total = region_state.total_opening();
        region_state.elastic_opening +=
            (target_opening * ELASTIC_SHARE - region_state.elastic_opening) * k_el;
        region_state.creep_opening +=
            (target_opening * CREEP_SHARE - region_state.creep_opening) * k_cr;
        region_state.rebound_vel = (region_state.total_opening() - prev_total) / dt;
    } else {
        let tau_reb = sanitize_non_neg(spec.viscoelastic_rebound_sec).max(0.03);
        let omega = 3.0 / tau_reb;
        let zeta = 0.85_f32;
        let total = region_state.total_opening();
        let denom = 1.0 + 2.0 * zeta * omega * dt + omega * omega * dt * dt;
        let v_next = (region_state.rebound_vel - dt * omega * omega * total) / denom;
        let next_total = (total + v_next * dt).clamp(0.0, 1.5);
        if next_total.is_finite() && v_next.is_finite() {
            region_state.rebound_vel = v_next;
            region_state.elastic_opening = next_total * ELASTIC_SHARE;
            region_state.creep_opening = next_total * CREEP_SHARE;
        } else {
            region_state.reset();
        }
    }

    let smooth_alpha = (1.0 - (-dt / 0.045).exp()).clamp(0.0, 1.0);
    let drag_target = if tel.entry_contact || depth_n > 0.01 {
        raw_drag_m
    } else {
        0.0
    };
    region_state.smoothed_drag_m = sanitize_finite(
        region_state.smoothed_drag_m + (drag_target - region_state.smoothed_drag_m) * smooth_alpha,
    )
    .clamp(-0.04, 0.04);
    let bulge_target = if tel.entry_contact || depth_n > 0.01 {
        (deep_bulge * yield_gate).clamp(0.0, 1.5)
    } else {
        0.0
    };
    region_state.smoothed_bulge = sanitize_finite(
        region_state.smoothed_bulge + (bulge_target - region_state.smoothed_bulge) * smooth_alpha,
    )
    .clamp(0.0, 1.5);

    let effective_opening = region_state.total_opening();
    let smoothed_drag_m = region_state.smoothed_drag_m;
    let smoothed_bulge = region_state.smoothed_bulge;

    // 4. Solve Tier 1 bone overrides (ALWAYS `local_scale: None`, excluding *Eye*/*Brow*/*Lid*/*Skin).
    let mut bone_overrides: Vec<BonePoseOverride> = Vec::new();
    let is_oral_or_facial = resolved_preset == SoftTissueRegionPreset::Oral;

    if is_oral_or_facial && spec.clusters.is_empty() {
        let facial_in = AnatomicalFacialInput::from_corridor_telemetry(tel, approach_w);
        let facial_out = region_state.facial_solver.solve(&facial_in, dt);
        for mut ov in facial_out.overrides {
            // Filter strictly against live skeleton bones when provided.
            if let Some(live_ids) = input.available_bone_ids {
                if !live_ids.contains(&ov.bone_id) {
                    continue;
                }
            }
            ov.local_scale = None;
            bone_overrides.push(ov);
        }
    } else {
        for cluster in &spec.clusters {
            let token = cluster.role_token.trim();
            if token.is_empty() {
                continue;
            }
            let facial_context = is_oral_or_facial || is_facial_bone_name(token);
            if facial_context && is_excluded_oral_facial_bone(token) {
                continue;
            }

            // Phase-delayed cluster activation envelope.
            let phase_delay = sanitize_non_neg(cluster.phase_delay_sec);
            let cluster_env = if phase_delay > 1e-4 {
                let entry = region_state
                    .cluster_envelopes
                    .entry(token.to_string())
                    .or_insert(0.0);
                let k = (1.0 - (-dt / phase_delay).exp()).clamp(0.0, 1.0);
                let next = sanitize_finite(*entry + (effective_opening - *entry) * k).clamp(0.0, 1.5);
                *entry = next;
                next
            } else {
                effective_opening
            };

            if cluster_env < 1e-4 && smoothed_drag_m.abs() < 1e-5 {
                continue;
            }

            // Resolve concrete Tier 1 bone IDs for this cluster.
            let concrete_ids = resolve_cluster_bone_ids(
                token,
                input.body_profile,
                input.available_bone_ids,
                facial_context,
            );
            if concrete_ids.is_empty() {
                continue;
            }

            let gain = sanitize_finite(cluster.gain).clamp(-2.0, 2.0);
            let axis_local = safe_normalize(Vec3::from_array(cluster.axis_local), Vec3::Y);
            let max_disp =
                sanitize_non_neg(cluster.max_displacement_m).clamp(0.0, MAX_SOFT_TISSUE_BONE_DISP_M);
            let disp_mag = (max_disp * cluster_env * gain).clamp(-max_disp, max_disp);
            let drag_contrib = Vec3::new(0.0, smoothed_drag_m * 0.45, 0.0);
            let raw_trans = axis_local * disp_mag + drag_contrib;
            let local_trans = if raw_trans.length() > MAX_SOFT_TISSUE_BONE_DISP_M {
                raw_trans.normalize() * MAX_SOFT_TISSUE_BONE_DISP_M
            } else {
                raw_trans
            };

            let max_rot_deg =
                sanitize_non_neg(cluster.max_rotation_deg).clamp(0.0, MAX_SOFT_TISSUE_BONE_ROT_DEG);
            let local_rot = if max_rot_deg > 1e-3 {
                let rot_axis = safe_normalize(Vec3::from_array(cluster.rotation_axis_local), Vec3::X);
                let angle_rad = (max_rot_deg * cluster_env * gain)
                    .clamp(-max_rot_deg, max_rot_deg)
                    .to_radians();
                Some(Quat::from_axis_angle(rot_axis, angle_rad).normalize().to_array())
            } else {
                None
            };

            for bone_id in concrete_ids {
                bone_overrides.push(BonePoseOverride {
                    bone_id,
                    local_translation: Some(if local_trans.is_finite() {
                        local_trans.to_array()
                    } else {
                        [0.0; 3]
                    }),
                    local_rotation: local_rot,
                    local_scale: None, // HARD INVARIANT: never non-uniformly scale soft-tissue bones!
                    weight: 1.0,
                });
            }
        }
    }

    let active_tier1_bone_count = bone_overrides.len();
    let is_tier1_fallback = active_tier1_bone_count == 0;

    // 5. Emit Tier 2 DeformFieldPod intents (full 1.0x when Tier 1 absent, attenuated micro-surface when present).
    let region_mask = deform_region_mask_for_preset(resolved_preset, input.region_key);
    let tier1_coverage = if is_tier1_fallback {
        DeformTierCoverage::vanilla()
    } else {
        DeformTierCoverage::from_region_mask(region_mask)
    };
    let (tier_gain, tier_flags) =
        tier1_coverage.gain_and_flags_for_region(region_mask, DEFORM_FLAG_VOLUME_PRESERVE);
    let max_disp = if region_mask == DEFORM_REGION_HEAD_FACE {
        MAX_FACIAL_SOFT_TISSUE_DISPLACEMENT_M
    } else {
        MAX_VERTEX_DISPLACEMENT_M
    };

    let mut deform_intents: Vec<SoftTissueDeformIntent> = Vec::with_capacity(3);
    if effective_opening > 1e-4 || smoothed_bulge > 1e-4 || smoothed_drag_m.abs() > 1e-4 {
        let entry_pos = sanitize_vec3(input.corridor_world.position_vec3(), Vec3::ZERO);
        let corridor_rot = input.corridor_world.rotation_quat();
        let inward_axis = safe_normalize(corridor_rot * Vec3::Y, Vec3::Y);
        let bulge_gain = sanitize_non_neg(spec.tier2_bulge_gain).clamp(0.0, 2.5);

        // 5A. Anisotropic elliptical RadialStretch at the orifice opening plane.
        let stretch_m = ((probe_r * 0.65 + (probe_r - r_mean).max(0.0) * 0.5)
            * effective_opening
            * tier_gain
            * bulge_gain)
            .clamp(0.0, max_disp);
        if stretch_m > 1e-4 {
            let stretch_radius = (probe_r * 3.0 + r_mean * 1.4 + 0.025).clamp(0.045, 0.18);
            let inner_radius = (probe_r.max(r_mean) * 0.90).clamp(0.004, stretch_radius * 0.65);
            let (aux_vec, flags) = if is_anisotropic {
                (
                    [inner_radius, rx_ratio, rz_ratio],
                    tier_flags | DEFORM_FLAG_ANISOTROPIC_ELLIPSE,
                )
            } else {
                ([inner_radius, 0.0, 0.0], tier_flags)
            };
            deform_intents.push(SoftTissueDeformIntent {
                pod: DeformFieldPod::new(
                    DeformPrimitiveKind::RadialStretch,
                    entry_pos.to_array(),
                    stretch_radius,
                    inward_axis.to_array(),
                    stretch_m,
                    aux_vec,
                    2.0,
                    input.actor_slot,
                    region_mask,
                    flags,
                ),
                is_tier1_fallback,
            });
        }

        // 5B. Internal/adjacent wall CorridorBulge.
        let bulge_drive = (0.30 * effective_opening * depth_n + 0.70 * smoothed_bulge).clamp(0.0, 1.5);
        let bulge_m = (probe_r * 0.55 * bulge_drive * tier_gain * bulge_gain).clamp(0.0, max_disp);
        if bulge_m > 1e-4 {
            let depth_m = sanitize_non_neg(tel.depth_m).clamp(0.0, 0.25);
            let bulge_center = entry_pos + inward_axis * depth_m.max(0.015);
            let bulge_radius = (probe_r * 3.4 + 0.036).clamp(0.050, 0.20);
            deform_intents.push(SoftTissueDeformIntent {
                pod: DeformFieldPod::new(
                    DeformPrimitiveKind::CorridorBulge,
                    bulge_center.to_array(),
                    bulge_radius,
                    inward_axis.to_array(),
                    bulge_m,
                    [0.0, 0.0, 0.0],
                    2.0,
                    input.actor_slot,
                    region_mask,
                    tier_flags | DEFORM_FLAG_VOLUME_PRESERVE,
                ),
                is_tier1_fallback,
            });
        }

        // 5C. Tangential SurfaceDrag along corridor axis.
        let drag_m = (smoothed_drag_m * tier_gain).clamp(-max_disp, max_disp);
        if drag_m.abs() > 1e-4 {
            let drag_radius = (probe_r * 2.8 + r_mean + 0.028).clamp(0.045, 0.16);
            deform_intents.push(SoftTissueDeformIntent {
                pod: DeformFieldPod::new(
                    DeformPrimitiveKind::SurfaceDrag,
                    entry_pos.to_array(),
                    drag_radius,
                    inward_axis.to_array(),
                    drag_m,
                    inward_axis.to_array(),
                    2.0,
                    input.actor_slot,
                    region_mask,
                    tier_flags,
                ),
                is_tier1_fallback,
            });
        }
    }

    AnatomicalSoftTissueOutput {
        bone_overrides,
        deform_intents,
        resolved_preset,
        active_tier1_bone_count,
        effective_opening,
        yield_gate,
        entry_radii_m: [rx, rz],
    }
}

fn resolve_cluster_bone_ids(
    role_token: &str,
    body_profile: Option<&ResolvedBodyProfile>,
    available_bone_ids: Option<&[u16]>,
    facial_context: bool,
) -> Vec<u16> {
    let mut out = Vec::new();
    let is_live = |id: u16| -> bool {
        match available_bone_ids {
            Some(ids) => ids.contains(&id),
            None => true,
        }
    };

    if role_token.starts_with("@role:aux.") {
        // 1. Check concrete bone mappings declared/auto-classified in ResolvedBodyProfile.
        if let Some(bp) = body_profile {
            for concrete_name in bp.resolve_aux_bones(role_token) {
                if facial_context && is_excluded_oral_facial_bone(concrete_name) {
                    continue;
                }
                let id = resolve_bone_id(concrete_name);
                if is_live(id) && !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        // 2. Also accept canonical `@role:aux.*` token directly when present in live skeleton IDs.
        if out.is_empty() {
            let role_id = resolve_bone_id(role_token);
            if let Some(ids) = available_bone_ids {
                if ids.contains(&role_id) {
                    out.push(role_id);
                }
            }
        }
        return out;
    }

    // Concrete bone name or `@role:face.*` token.
    if facial_context && is_excluded_oral_facial_bone(role_token) {
        return out;
    }
    let id = resolve_bone_id(role_token);
    if is_live(id) {
        out.push(id);
    }
    out
}

#[inline]
fn sanitize_finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

#[inline]
fn sanitize_non_neg(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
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
fn sanitize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() { v } else { fallback }
}

#[inline]
fn safe_normalize(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() {
        let len_sq = v.length_squared();
        if len_sq > 1e-10 {
            return v / len_sq.sqrt();
        }
    }
    fallback
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body_profile::{
        parse_body_profile_toml, BodyProfileRegistry, BodyProfileSpec,
    };
    use backlot_bridge::{AnatomyIdentityKey, SkeletonMetrics};

    fn active_telemetry() -> CorridorContactTelemetry {
        CorridorContactTelemetry {
            depth_m: 0.08,
            normalized_depth: 0.65,
            radial_offset_m: [0.005, 0.0],
            radial_strain: 1.25,
            axial_velocity_mps: 0.25,
            entry_contact: true,
            effective_probe_radius_m: 0.025,
            anticipated_radial_strain: 1.15,
            smoothed_axial_vel_mps: 0.22,
            is_sliding: true,
            stroke_drag_m: 0.006,
            follow_through_m: 0.002,
            rub_intensity: 0.5,
            impact_impulse: 0.0,
            deep_bulge_factor: 0.80,
            capture_state: crate::corridor::CorridorCaptureState::Engaged,
        }
    }

    fn custom_anatomy_profile() -> ResolvedBodyProfile {
        let toml = r#"
[body]
id = "acme.universal-anatomy"
name = "Universal Anatomy Test"
version = "1.0.0"

[match]
ped_model_hashes = [42]

[aux_bones]
"@role:aux.labia_l" = "AUX_Labia_L"
"@role:aux.labia_r" = "AUX_Labia_R"
"@role:aux.pelvis_ring_top" = "AUX_PelvisRing_Top"
"@role:aux.pelvis_ring_bot" = "AUX_PelvisRing_Bot"
"@role:aux.pelvis_ring_l" = "AUX_PelvisRing_L"
"@role:aux.pelvis_ring_r" = "AUX_PelvisRing_R"
"@role:aux.sphincter_ring" = "AUX_Sphincter_Ring"
"@role:aux.perineum" = "AUX_Perineum"
"@role:aux.glute_l" = "AUX_Glute_L"
"@role:aux.glute_r" = "AUX_Glute_R"
"@role:aux.chest_l" = "AUX_Chest_L"
"@role:aux.chest_r" = "AUX_Chest_R"

[soft_tissue_profiles.custom_tail_pouch]
preset = "custom"
entry_radii_m = [0.014, 0.028]
yield_threshold = 0.12
compliance = 0.75
viscoelastic_creep_sec = 0.30
viscoelastic_rebound_sec = 0.40
tier2_bulge_gain = 1.2
clusters = [
  { role_token = "@role:aux.pelvis_ring_l", axis_local = [1.0, 0.0, 0.0], max_displacement_m = 0.018, max_rotation_deg = 8.0, rotation_axis_local = [0.0, 1.0, 0.0], gain = 1.0, phase_delay_sec = 0.0 },
  { role_token = "@role:aux.pelvis_ring_r", axis_local = [-1.0, 0.0, 0.0], max_displacement_m = 0.018, max_rotation_deg = 8.0, rotation_axis_local = [0.0, -1.0, 0.0], gain = 1.0, phase_delay_sec = 0.05 }
]
"#;
        let spec: BodyProfileSpec = parse_body_profile_toml(toml).expect("parse profile");
        let mut reg = BodyProfileRegistry::default();
        reg.register_author_profile(spec);
        let key = AnatomyIdentityKey {
            ped_model_hash: 42,
            ..Default::default()
        };
        (*reg.resolve(key, SkeletonMetrics::preset_average(), &[])).clone()
    }

    #[test]
    fn vanilla_rig_without_tier1_aux_bones_gracefully_emits_tier2_elliptical_deform_intents() {
        let mut solver = AnatomicalSoftTissueSolver::new();
        let actor = EntityHandle::new(1, 1);
        let tel = active_telemetry();
        let presets = [
            SoftTissueRegionPreset::Oral,
            SoftTissueRegionPreset::PelvicVaginal,
            SoftTissueRegionPreset::PelvicAnal,
            SoftTissueRegionPreset::GluteCleft,
            SoftTissueRegionPreset::ChestCleavage,
            SoftTissueRegionPreset::Custom,
        ];

        for preset in presets {
            let empty_bones: [u16; 0] = [];
            let inp = AnatomicalSoftTissueInput {
                actor,
                actor_slot: 0,
                region_key: "vanilla_region",
                preset,
                profile_name: None,
                body_profile: None,
                available_bone_ids: Some(&empty_bones),
                corridor_world: TransformPod::IDENTITY,
                telemetry: &tel,
                approach_weight: 1.0,
                probe_radius_m: 0.025,
                dt: 1.0 / 60.0,
            };
            let out = solver.solve(&inp);
            assert_eq!(out.active_tier1_bone_count, 0);
            assert!(out.bone_overrides.is_empty());
            assert!(
                !out.deform_intents.is_empty(),
                "preset {preset:?} on vanilla rig must emit Tier 2 deform intents"
            );
            assert!(out.deform_intents.iter().all(|i| i.is_tier1_fallback));
            assert!(out.deform_intents.iter().all(|i| {
                i.pod.strength_m.is_finite()
                    && i.pod.center_world.iter().all(|v| v.is_finite())
                    && i.pod.aux_vec.iter().all(|v| v.is_finite())
            }));
            // Elliptical presets must flag DEFORM_FLAG_ANISOTROPIC_ELLIPSE on RadialStretch.
            if matches!(
                preset,
                SoftTissueRegionPreset::Oral
                    | SoftTissueRegionPreset::PelvicVaginal
                    | SoftTissueRegionPreset::GluteCleft
                    | SoftTissueRegionPreset::ChestCleavage
            ) {
                let stretch = out
                    .deform_intents
                    .iter()
                    .find(|i| i.pod.primitive_kind() == DeformPrimitiveKind::RadialStretch)
                    .expect("expected RadialStretch intent");
                assert_ne!(
                    stretch.pod.flags & DEFORM_FLAG_ANISOTROPIC_ELLIPSE,
                    0,
                    "elliptical preset {preset:?} must emit DEFORM_FLAG_ANISOTROPIC_ELLIPSE"
                );
            }
            solver.reset();
        }
    }

    #[test]
    fn custom_profile_drives_tier1_aux_bones_with_unity_scale_and_viscoelastic_creep_rebound() {
        let profile = custom_anatomy_profile();
        let mut state = AnatomicalSoftTissueState::new();
        let actor = EntityHandle::new(2, 1);
        let tel = active_telemetry();

        // 1. Verify all built-in presets with Tier 1 aux bones emit unity-scale overrides.
        for (region_key, preset) in [
            ("vaginal", SoftTissueRegionPreset::PelvicVaginal),
            ("anal", SoftTissueRegionPreset::PelvicAnal),
            ("glute", SoftTissueRegionPreset::GluteCleft),
            ("chest", SoftTissueRegionPreset::ChestCleavage),
        ] {
            let inp = AnatomicalSoftTissueInput {
                actor,
                actor_slot: 0,
                region_key,
                preset,
                profile_name: None,
                body_profile: Some(&profile),
                available_bone_ids: None,
                corridor_world: TransformPod::IDENTITY,
                telemetry: &tel,
                approach_weight: 1.0,
                probe_radius_m: 0.025,
                dt: 0.05,
            };
            let out = solve_anatomical_soft_tissue(&mut state, &inp);
            assert!(
                out.active_tier1_bone_count >= 2,
                "expected active Tier 1 bones for {preset:?}, got {}",
                out.active_tier1_bone_count
            );
            for ov in &out.bone_overrides {
                assert_eq!(
                    ov.local_scale, None,
                    "soft-tissue override must ALWAYS keep local_scale: None"
                );
            }
            // Tier 2 intents are attenuated micro-surface when Tier 1 bones are active.
            assert!(out.deform_intents.iter().all(|i| !i.is_tier1_fallback));
        }

        // 2. Verify custom `[soft_tissue_profiles.custom_tail_pouch]` creep + rebound over time.
        let mut opening_early = 0.0_f32;
        let mut opening_sustained = 0.0_f32;
        for step in 0..30 {
            let inp = AnatomicalSoftTissueInput {
                actor,
                actor_slot: 0,
                region_key: "custom_tail_pouch",
                preset: SoftTissueRegionPreset::Custom,
                profile_name: Some("custom_tail_pouch"),
                body_profile: Some(&profile),
                available_bone_ids: None,
                corridor_world: TransformPod::IDENTITY,
                telemetry: &tel,
                approach_weight: 1.0,
                probe_radius_m: 0.025,
                dt: 1.0 / 30.0,
            };
            let out = solve_anatomical_soft_tissue(&mut state, &inp);
            if step == 1 {
                opening_early = out.effective_opening;
            }
            opening_sustained = out.effective_opening;
            assert_eq!(out.bone_overrides.len(), 2);
            assert!(out.bone_overrides.iter().all(|o| o.local_scale.is_none()));
        }
        assert!(
            opening_sustained > opening_early * 1.4,
            "viscoelastic creep must grow smoothly under sustained load: early={opening_early}, sustained={opening_sustained}"
        );

        // Release contact -> damped viscoelastic rebound settles toward 0 cleanly.
        let idle = CorridorContactTelemetry::default();
        let mut opening_after_release = opening_sustained;
        for _ in 0..60 {
            let inp = AnatomicalSoftTissueInput {
                actor,
                actor_slot: 0,
                region_key: "custom_tail_pouch",
                preset: SoftTissueRegionPreset::Custom,
                profile_name: Some("custom_tail_pouch"),
                body_profile: Some(&profile),
                available_bone_ids: None,
                corridor_world: TransformPod::IDENTITY,
                telemetry: &idle,
                approach_weight: 0.0,
                probe_radius_m: 0.025,
                dt: 1.0 / 30.0,
            };
            let out = solve_anatomical_soft_tissue(&mut state, &inp);
            opening_after_release = out.effective_opening;
        }
        assert!(
            opening_after_release < opening_sustained * 0.1,
            "viscoelastic rebound must settle smoothly toward rest: {opening_after_release}"
        );
    }

    #[test]
    fn oral_and_facial_bindings_strictly_exclude_eye_brow_lid_and_skin_bones() {
        for forbidden in [
            "FACIAL_L_Eye",
            "FB_R_Eye_000",
            "FACIAL_L_BrowInner",
            "FB_L_Brow_Out_000",
            "FACIAL_R_EyelidUpper",
            "FB_LowerLid_L",
            "FACIAL_C_FacialSkin",
            "@role:face.eye_l",
            "@role:face.brow_r",
            "@role:face.lid_upper",
            "@role:face.skin",
        ] {
            assert!(
                is_excluded_oral_facial_bone(forbidden),
                "must exclude `{forbidden}` from oral/facial bindings"
            );
        }
        for allowed in [
            "@role:face.jaw",
            "@role:face.lip_upper",
            "@role:face.cheek_lower_l",
            "@role:face.masseter_r",
            "@role:face.tongue_2",
        ] {
            assert!(
                !is_excluded_oral_facial_bone(allowed),
                "must allow `{allowed}` in oral/facial bindings"
            );
        }

        // Custom oral profile attempting to bind Eye/Brow/Lid/Skin + valid Lip must ONLY emit Lip!
        let mut profile = custom_anatomy_profile();
        profile.soft_tissue_profiles.insert(
            "hostile_oral".into(),
            SoftTissueProfileSpec {
                preset: SoftTissueRegionPreset::Oral,
                entry_radii_m: Some([0.024, 0.014]),
                yield_threshold: 0.05,
                compliance: 0.8,
                viscoelastic_creep_sec: 0.1,
                viscoelastic_rebound_sec: 0.2,
                tier2_bulge_gain: 1.0,
                clusters: vec![
                    SoftTissueClusterBinding {
                        role_token: "FACIAL_L_Eye".into(),
                        ..Default::default()
                    },
                    SoftTissueClusterBinding {
                        role_token: "FB_R_Brow_000".into(),
                        ..Default::default()
                    },
                    SoftTissueClusterBinding {
                        role_token: "FACIAL_L_EyelidUpper".into(),
                        ..Default::default()
                    },
                    SoftTissueClusterBinding {
                        role_token: "FACIAL_FacialSkin".into(),
                        ..Default::default()
                    },
                    SoftTissueClusterBinding {
                        role_token: "@role:face.lip_upper".into(),
                        axis_local: [0.0, 0.0, 1.0],
                        max_displacement_m: 0.012,
                        ..Default::default()
                    },
                ],
            },
        );
        let mut state = AnatomicalSoftTissueState::new();
        let tel = active_telemetry();
        let inp = AnatomicalSoftTissueInput {
            actor: EntityHandle::new(9, 1),
            actor_slot: 0,
            region_key: "hostile_oral",
            preset: SoftTissueRegionPreset::Oral,
            profile_name: Some("hostile_oral"),
            body_profile: Some(&profile),
            available_bone_ids: None,
            corridor_world: TransformPod::IDENTITY,
            telemetry: &tel,
            approach_weight: 1.0,
            probe_radius_m: 0.025,
            dt: 1.0 / 60.0,
        };
        let out = solve_anatomical_soft_tissue(&mut state, &inp);
        assert_eq!(out.bone_overrides.len(), 1);
        assert_eq!(
            out.bone_overrides[0].bone_id,
            resolve_bone_id("@role:face.lip_upper")
        );
        assert_eq!(out.bone_overrides[0].local_scale, None);
    }

    #[test]
    fn nan_and_inf_inputs_produce_zero_nans_across_state_and_intents() {
        let mut state = AnatomicalSoftTissueState::new();
        let hostile_tel = CorridorContactTelemetry {
            depth_m: f32::NAN,
            normalized_depth: f32::INFINITY,
            radial_offset_m: [f32::NAN, f32::NEG_INFINITY],
            radial_strain: f32::NAN,
            axial_velocity_mps: f32::INFINITY,
            entry_contact: true,
            effective_probe_radius_m: f32::NAN,
            anticipated_radial_strain: f32::INFINITY,
            smoothed_axial_vel_mps: f32::NAN,
            is_sliding: true,
            stroke_drag_m: f32::NAN,
            follow_through_m: f32::INFINITY,
            rub_intensity: f32::NAN,
            impact_impulse: f32::NAN,
            deep_bulge_factor: f32::NAN,
            capture_state: crate::corridor::CorridorCaptureState::Engaged,
        };
        let inp = AnatomicalSoftTissueInput {
            actor: EntityHandle::new(3, 1),
            actor_slot: 0,
            region_key: "pelvis_nan",
            preset: SoftTissueRegionPreset::PelvicVaginal,
            profile_name: None,
            body_profile: None,
            available_bone_ids: None,
            corridor_world: TransformPod {
                position: [f32::NAN, f32::INFINITY, 0.0],
                rotation: [f32::NAN, 0.0, 0.0, 1.0],
            },
            telemetry: &hostile_tel,
            approach_weight: f32::NAN,
            probe_radius_m: f32::NAN,
            dt: f32::NAN,
        };
        let out = solve_anatomical_soft_tissue(&mut state, &inp);
        assert!(out.effective_opening.is_finite());
        assert!(out.yield_gate.is_finite());
        assert!(out.entry_radii_m.iter().all(|v| v.is_finite()));
        for intent in &out.deform_intents {
            assert!(intent.pod.center_world.iter().all(|v| v.is_finite()));
            assert!(intent.pod.axis_world.iter().all(|v| v.is_finite()));
            assert!(intent.pod.strength_m.is_finite());
            assert!(intent.pod.aux_vec.iter().all(|v| v.is_finite()));
        }
    }
}
