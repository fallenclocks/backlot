//! Actor-scoped anatomical body profiles (`body_profile.toml`), CBPC-style weight morphing,
//! ArchiveXL-inspired garment refit compression, canonical `@role:aux.*` helper-bone
//! auto-classification, and 4-tier LRU-cached [`BodyProfileRegistry`].

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
    sync::Arc,
};

use backlot_bridge::{
    bones::{bone_id_to_name, bone_name_to_id},
    hash_canonical_str, quantize_mm_5, AnatomyIdentityKey, EntityHandle, SkeletonMetrics,
};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    manifest::SocketSpec,
    material_feedback::{MaterialFeedbackOverlaySpec, MaterialFeedbackSpec},
    spring_bones::SpringBoneSpec,
};

/// Maximum permitted size of a `body_profile.toml` file (512 KiB).
pub const MAX_BODY_PROFILE_BYTES: u64 = 512 * 1024;

/// Default bounded capacity of [`BodyProfileRegistry`]'s LRU resolution cache.
pub const DEFAULT_PROFILE_CACHE_CAPACITY: usize = 128;

fn default_schema_version() -> u32 {
    1
}

fn default_one() -> f32 {
    1.0
}

#[derive(Debug, Error)]
pub enum BodyProfileError {
    #[error("I/O error reading body_profile.toml: {0}")]
    Io(#[from] io::Error),
    #[error("failed to parse body_profile.toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unsupported body_profile schema_version {0} (expected 1)")]
    UnsupportedSchemaVersion(u32),
    #[error("body_profile.toml exceeds maximum size of {max} bytes (got {size} bytes)")]
    TooLarge { size: u64, max: u64 },
}

/// ArchiveXL-inspired garment refit deformation mode controlling body-proxy radial scaling
/// and soft-tissue spring damping/amplitude attenuation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GarmentRefitMode {
    /// Natural unrestrained silhouette (bare / loose-fitting).
    #[default]
    Natural,
    /// Tight supportive / compression fit (corset, fitted vest, compression top).
    Compressed,
    /// Snug form-fitting wrap with moderate soft-tissue flattening.
    Squished,
    /// Rigid armor / hard plate shell suppressing soft-tissue oscillation.
    RigidArmor,
}

impl GarmentRefitMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Natural => "natural",
            Self::Compressed => "compressed",
            Self::Squished => "squished",
            Self::RigidArmor => "rigid_armor",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "natural" | "none" | "unrestrained" => Some(Self::Natural),
            "compressed" | "tight" | "corset" => Some(Self::Compressed),
            "squished" | "snug" | "fitted" => Some(Self::Squished),
            "rigid_armor" | "armor" | "rigid" => Some(Self::RigidArmor),
            _ => None,
        }
    }

    /// Biomechanical default proxy radial scaling and spring attenuation for this mode.
    pub const fn default_params(self) -> GarmentRefitParams {
        match self {
            Self::Natural => GarmentRefitParams {
                radial_scale: 1.0,
                anterior_scale: 1.0,
                posterior_scale: 1.0,
                width_scale: 1.0,
                spring_amplitude_scale: 1.0,
                spring_damping_mult: 1.0,
            },
            Self::Compressed => GarmentRefitParams {
                radial_scale: 0.88,
                anterior_scale: 0.84,
                posterior_scale: 0.94,
                width_scale: 0.92,
                spring_amplitude_scale: 0.42,
                spring_damping_mult: 1.45,
            },
            Self::Squished => GarmentRefitParams {
                radial_scale: 0.93,
                anterior_scale: 0.90,
                posterior_scale: 0.96,
                width_scale: 0.95,
                spring_amplitude_scale: 0.65,
                spring_damping_mult: 1.25,
            },
            Self::RigidArmor => GarmentRefitParams {
                radial_scale: 1.04,
                anterior_scale: 1.04,
                posterior_scale: 1.04,
                width_scale: 1.04,
                spring_amplitude_scale: 0.05,
                spring_damping_mult: 2.50,
            },
        }
    }
}

/// Radial scaling multipliers and spring attenuation for a single [`GarmentRefitMode`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GarmentRefitParams {
    /// Uniform radial multiplier applied on top of directional scales.
    #[serde(default = "default_one")]
    pub radial_scale: f32,
    /// Directional anterior (`-Y`) radius scale multiplier.
    #[serde(default = "default_one")]
    pub anterior_scale: f32,
    /// Directional posterior (`+Y`) radius scale multiplier.
    #[serde(default = "default_one")]
    pub posterior_scale: f32,
    /// Directional side-to-side (`±X`) width scale multiplier.
    #[serde(default = "default_one")]
    pub width_scale: f32,
    /// Spring-bone amplitude (`max_offset_mm` & `max_rot_deg`) multiplier (`0.0..=2.0`).
    #[serde(default = "default_one")]
    pub spring_amplitude_scale: f32,
    /// Spring-bone damping ratio multiplier (`>= 0.25`).
    #[serde(default = "default_one")]
    pub spring_damping_mult: f32,
}

impl Default for GarmentRefitParams {
    fn default() -> Self {
        GarmentRefitMode::Natural.default_params()
    }
}

impl GarmentRefitParams {
    pub fn sanitized(self) -> Self {
        let clamp_scale = |v: f32| if v.is_finite() { v.clamp(0.50, 1.50) } else { 1.0 };
        Self {
            radial_scale: clamp_scale(self.radial_scale),
            anterior_scale: clamp_scale(self.anterior_scale),
            posterior_scale: clamp_scale(self.posterior_scale),
            width_scale: clamp_scale(self.width_scale),
            spring_amplitude_scale: if self.spring_amplitude_scale.is_finite() {
                self.spring_amplitude_scale.clamp(0.0, 2.0)
            } else {
                1.0
            },
            spring_damping_mult: if self.spring_damping_mult.is_finite() {
                self.spring_damping_mult.clamp(0.25, 4.0)
            } else {
                1.0
            },
        }
    }

    pub fn effective_anterior_mult(self) -> f32 {
        let s = self.sanitized();
        (s.radial_scale * s.anterior_scale).clamp(0.50, 1.60)
    }

    pub fn effective_posterior_mult(self) -> f32 {
        let s = self.sanitized();
        (s.radial_scale * s.posterior_scale).clamp(0.50, 1.60)
    }

    pub fn effective_width_mult(self) -> f32 {
        let s = self.sanitized();
        (s.radial_scale * s.width_scale).clamp(0.50, 1.60)
    }
}

/// Per-profile `[garment_refit]` table allowing body-mod authors to customize how
/// `compressed`, `squished`, and `rigid_armor` refit modes reshape proxy volumes and springs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GarmentRefitConfig {
    pub default_mode: GarmentRefitMode,
    pub natural: Option<GarmentRefitParams>,
    pub compressed: Option<GarmentRefitParams>,
    pub squished: Option<GarmentRefitParams>,
    pub rigid_armor: Option<GarmentRefitParams>,
}

impl GarmentRefitConfig {
    pub fn params_for(&self, mode: GarmentRefitMode) -> GarmentRefitParams {
        let raw = match mode {
            GarmentRefitMode::Natural => self.natural,
            GarmentRefitMode::Compressed => self.compressed,
            GarmentRefitMode::Squished => self.squished,
            GarmentRefitMode::RigidArmor => self.rigid_armor,
        };
        raw.unwrap_or_else(|| mode.default_params()).sanitized()
    }
}

/// `[body]` metadata block in `body_profile.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyProfileMeta {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// `[match]` selector binding a [`BodyProfileSpec`] to actor anatomy keys.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BodyProfileMatch {
    pub ped_model_hashes: Vec<u64>,
    pub base_body_upper_hashes: Vec<u64>,
    pub base_body_lower_hashes: Vec<u64>,
    pub skeleton_sig_hashes: Vec<u64>,
}

impl BodyProfileMatch {
    /// Compute deterministic specificity score against `key`.
    /// Returns `None` if any non-empty matcher list fails to match `key`, or if all lists are empty.
    pub fn match_specificity(&self, key: AnatomyIdentityKey) -> Option<u32> {
        let mut score = 0u32;
        if !self.ped_model_hashes.is_empty() {
            if !self.ped_model_hashes.contains(&key.ped_model_hash) {
                return None;
            }
            score += 8;
        }
        if !self.base_body_upper_hashes.is_empty() {
            if !self.base_body_upper_hashes.contains(&key.base_body_upper_hash) {
                return None;
            }
            score += 4;
        }
        if !self.base_body_lower_hashes.is_empty() {
            if !self.base_body_lower_hashes.contains(&key.base_body_lower_hash) {
                return None;
            }
            score += 4;
        }
        if !self.skeleton_sig_hashes.is_empty() {
            if !self.skeleton_sig_hashes.contains(&key.skeleton_sig_hash) {
                return None;
            }
            score += 2;
        }
        (score > 0).then_some(score)
    }
}

/// `[metrics_mm]` directional anatomical measurements in millimeters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BodyMetricsMmSpec {
    pub pelvis_height_mm: Option<u16>,
    pub shoulder_height_mm: Option<u16>,
    pub shoulder_width_mm: Option<u16>,
    pub arm_span_mm: Option<u16>,
    pub upper_leg_mm: Option<u16>,
    pub lower_leg_mm: Option<u16>,
    pub heel_offset_mm: Option<u16>,
    pub chest_anterior_mm: Option<u16>,
    pub chest_posterior_mm: Option<u16>,
    pub chest_width_mm: Option<u16>,
    pub chest_depth_mm: Option<u16>,
    pub belly_anterior_mm: Option<u16>,
    pub belly_posterior_mm: Option<u16>,
    pub waist_width_mm: Option<u16>,
    pub belly_depth_mm: Option<u16>,
    pub pelvis_anterior_mm: Option<u16>,
    pub pelvis_posterior_mm: Option<u16>,
    pub hip_width_mm: Option<u16>,
    pub pelvis_depth_mm: Option<u16>,
    pub arm_radius_mm: Option<u16>,
    pub thigh_radius_mm: Option<u16>,
    pub limb_radius_mm: Option<u16>,
}

/// Signed millimeter deltas applied during CBPC-style linear weight morphing (`-1.0..=+1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BodyMetricsDeltaMm {
    pub chest_anterior_mm: f32,
    pub chest_posterior_mm: f32,
    pub chest_width_mm: f32,
    pub belly_anterior_mm: f32,
    pub belly_posterior_mm: f32,
    pub waist_width_mm: f32,
    pub pelvis_anterior_mm: f32,
    pub pelvis_posterior_mm: f32,
    pub hip_width_mm: f32,
    pub shoulder_width_mm: f32,
    pub arm_radius_mm: f32,
    pub thigh_radius_mm: f32,
}

impl BodyMetricsDeltaMm {
    pub fn all_finite(&self) -> bool {
        [
            self.chest_anterior_mm,
            self.chest_posterior_mm,
            self.chest_width_mm,
            self.belly_anterior_mm,
            self.belly_posterior_mm,
            self.waist_width_mm,
            self.pelvis_anterior_mm,
            self.pelvis_posterior_mm,
            self.hip_width_mm,
            self.shoulder_width_mm,
            self.arm_radius_mm,
            self.thigh_radius_mm,
        ]
        .iter()
        .all(|v| v.is_finite())
    }
}

/// `[weight_morph]` CBPC-style linear interpolation specification across `-1.0` (skinny),
/// `0.0` (base), `+1.0` (heavy), plus optional muscular delta.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeightMorphSpec {
    pub skinny: BodyMetricsDeltaMm,
    pub heavy: BodyMetricsDeltaMm,
    pub muscular: BodyMetricsDeltaMm,
    /// Optional default muscularity factor (`0.0..=1.0`) applied when profile is resolved.
    pub muscular_factor: f32,
}

impl WeightMorphSpec {
    /// Compute linearly interpolated delta for `weight_norm` in `-1.0..=+1.0` and `muscular_norm` in `0.0..=1.0`.
    pub fn sample_delta(&self, weight_norm: f32, muscular_norm: f32) -> BodyMetricsDeltaMm {
        let w = if weight_norm.is_finite() {
            weight_norm.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let m = if muscular_norm.is_finite() {
            muscular_norm.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (base_d, t) = if w < 0.0 {
            (&self.skinny, -w)
        } else {
            (&self.heavy, w)
        };
        let combine = |a: f32, b: f32| -> f32 {
            let va = if a.is_finite() { a } else { 0.0 };
            let vb = if b.is_finite() { b } else { 0.0 };
            va * t + vb * m
        };
        BodyMetricsDeltaMm {
            chest_anterior_mm: combine(base_d.chest_anterior_mm, self.muscular.chest_anterior_mm),
            chest_posterior_mm: combine(base_d.chest_posterior_mm, self.muscular.chest_posterior_mm),
            chest_width_mm: combine(base_d.chest_width_mm, self.muscular.chest_width_mm),
            belly_anterior_mm: combine(base_d.belly_anterior_mm, self.muscular.belly_anterior_mm),
            belly_posterior_mm: combine(base_d.belly_posterior_mm, self.muscular.belly_posterior_mm),
            waist_width_mm: combine(base_d.waist_width_mm, self.muscular.waist_width_mm),
            pelvis_anterior_mm: combine(base_d.pelvis_anterior_mm, self.muscular.pelvis_anterior_mm),
            pelvis_posterior_mm: combine(
                base_d.pelvis_posterior_mm,
                self.muscular.pelvis_posterior_mm,
            ),
            hip_width_mm: combine(base_d.hip_width_mm, self.muscular.hip_width_mm),
            shoulder_width_mm: combine(base_d.shoulder_width_mm, self.muscular.shoulder_width_mm),
            arm_radius_mm: combine(base_d.arm_radius_mm, self.muscular.arm_radius_mm),
            thigh_radius_mm: combine(base_d.thigh_radius_mm, self.muscular.thigh_radius_mm),
        }
    }
}

/// Accepts either a single bone name (`"L_Breast"`) or an ordered chain (`["Tail_01", "Tail_02"]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BoneNameOrList {
    Single(String),
    List(Vec<String>),
}

impl BoneNameOrList {
    pub fn to_vec(&self) -> Vec<String> {
        match self {
            Self::Single(s) => vec![s.clone()],
            Self::List(v) => v.clone(),
        }
    }
}

/// Complete declarative `body_profile.toml` specification (~40-line body-mod authoring standard).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyProfileSpec {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub body: BodyProfileMeta,
    #[serde(rename = "match", default)]
    pub matcher: BodyProfileMatch,
    #[serde(default)]
    pub metrics_mm: BodyMetricsMmSpec,
    #[serde(default)]
    pub weight_morph: WeightMorphSpec,
    #[serde(default)]
    pub aux_bones: BTreeMap<String, BoneNameOrList>,
    #[serde(default)]
    pub sockets: BTreeMap<String, SocketSpec>,
    #[serde(default)]
    pub custom_landmarks: BTreeMap<String, CustomLandmarkSpec>,
    #[serde(default)]
    pub soft_tissue_profiles: BTreeMap<String, SoftTissueProfileSpec>,
    #[serde(default)]
    pub spring_bones: Vec<SpringBoneSpec>,
    #[serde(default)]
    pub sdf_overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub garment_refit: GarmentRefitConfig,
    #[serde(default)]
    pub body_swap: Option<crate::body_swap::BodySwapTemplateSpec>,
    #[serde(default)]
    pub material_feedback: Option<MaterialFeedbackOverlaySpec>,
}

fn default_landmark_forward() -> [f32; 3] {
    [0.0, -1.0, 0.0]
}

fn default_landmark_up() -> [f32; 3] {
    [0.0, 0.0, 1.0]
}

fn default_unit_y() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

fn default_unit_x() -> [f32; 3] {
    [1.0, 0.0, 0.0]
}

fn default_compliance() -> f32 {
    0.55
}

fn default_creep_sec() -> f32 {
    0.25
}

fn default_rebound_sec() -> f32 {
    0.35
}

/// Custom anatomical landmark anchored to a skeleton bone in `body_profile.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CustomLandmarkSpec {
    pub parent_bone: String,
    pub offset_local_m: [f32; 3],
    #[serde(default = "default_landmark_forward")]
    pub forward_local: [f32; 3],
    #[serde(default = "default_landmark_up")]
    pub up_local: [f32; 3],
    pub default_opening_radii_m: Option<[f32; 2]>,
}

impl Default for CustomLandmarkSpec {
    fn default() -> Self {
        Self {
            parent_bone: "SKEL_Pelvis".to_string(),
            offset_local_m: [0.0, 0.0, 0.0],
            forward_local: default_landmark_forward(),
            up_local: default_landmark_up(),
            default_opening_radii_m: None,
        }
    }
}

/// Built-in anatomical soft-tissue preset templates or a custom `body_profile.toml` cluster set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoftTissueRegionPreset {
    #[default]
    Oral,
    PelvicVaginal,
    PelvicAnal,
    GluteCleft,
    ChestCleavage,
    Custom,
}

/// Individual `@role:aux.*` or named-bone soft-tissue displacement/hinge binding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SoftTissueClusterBinding {
    pub role_token: String,
    #[serde(default = "default_unit_y")]
    pub axis_local: [f32; 3],
    pub max_displacement_m: f32,
    pub max_rotation_deg: f32,
    #[serde(default = "default_unit_x")]
    pub rotation_axis_local: [f32; 3],
    #[serde(default = "default_one")]
    pub gain: f32,
    pub phase_delay_sec: f32,
}

impl Default for SoftTissueClusterBinding {
    fn default() -> Self {
        Self {
            role_token: String::new(),
            axis_local: default_unit_y(),
            max_displacement_m: 0.015,
            max_rotation_deg: 0.0,
            rotation_axis_local: default_unit_x(),
            gain: 1.0,
            phase_delay_sec: 0.0,
        }
    }
}

/// Declarative soft-tissue compliance & cluster behavior profile (`[soft_tissue_profiles.<name>]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SoftTissueProfileSpec {
    pub preset: SoftTissueRegionPreset,
    pub entry_radii_m: Option<[f32; 2]>,
    pub yield_threshold: f32,
    #[serde(default = "default_compliance")]
    pub compliance: f32,
    #[serde(default = "default_creep_sec")]
    pub viscoelastic_creep_sec: f32,
    #[serde(default = "default_rebound_sec")]
    pub viscoelastic_rebound_sec: f32,
    #[serde(default = "default_one")]
    pub tier2_bulge_gain: f32,
    pub clusters: Vec<SoftTissueClusterBinding>,
}

impl Default for SoftTissueProfileSpec {
    fn default() -> Self {
        Self {
            preset: SoftTissueRegionPreset::Oral,
            entry_radii_m: None,
            yield_threshold: 0.15,
            compliance: default_compliance(),
            viscoelastic_creep_sec: default_creep_sec(),
            viscoelastic_rebound_sec: default_rebound_sec(),
            tier2_bulge_gain: 1.0,
            clusters: Vec::new(),
        }
    }
}

/// Parse a `body_profile.toml` document with schema version validation.
pub fn parse_body_profile_toml(input: &str) -> Result<BodyProfileSpec, BodyProfileError> {
    let spec: BodyProfileSpec = toml::from_str(input)?;
    if spec.schema_version != 1 {
        return Err(BodyProfileError::UnsupportedSchemaVersion(
            spec.schema_version,
        ));
    }
    Ok(spec)
}

/// Load and validate a `body_profile.toml` file from disk with bounded reads.
pub fn load_body_profile_from_file(path: &Path) -> Result<BodyProfileSpec, BodyProfileError> {
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_BODY_PROFILE_BYTES {
        return Err(BodyProfileError::TooLarge {
            size: meta.len(),
            max: MAX_BODY_PROFILE_BYTES,
        });
    }
    let mut buf = Vec::new();
    file.take(MAX_BODY_PROFILE_BYTES.saturating_add(1))
        .read_to_end(&mut buf)?;
    if (buf.len() as u64) > MAX_BODY_PROFILE_BYTES {
        return Err(BodyProfileError::TooLarge {
            size: buf.len() as u64,
            max: MAX_BODY_PROFILE_BYTES,
        });
    }
    let content =
        String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    parse_body_profile_toml(&content)
}

/// Canonical directional body-region radii (millimeters) resolved for a specific actor.
///
/// Always preserves exact anterior (`-Y`) and posterior (`+Y`) separation independently of
/// legacy symmetric depth heuristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DirectionalBodyMetricsMm {
    pub chest_anterior_mm: u16,
    pub chest_posterior_mm: u16,
    pub chest_width_mm: u16,
    pub belly_anterior_mm: u16,
    pub belly_posterior_mm: u16,
    pub waist_width_mm: u16,
    pub pelvis_anterior_mm: u16,
    pub pelvis_posterior_mm: u16,
    pub hip_width_mm: u16,
    pub shoulder_width_mm: u16,
    pub arm_radius_mm: u16,
    pub thigh_radius_mm: u16,
}

impl DirectionalBodyMetricsMm {
    /// Derive baseline directional measurements from `SkeletonMetrics`, preserving exact
    /// anatomical anterior/posterior spine placement (`region_anterior_mm` / `region_posterior_mm`)
    /// so `RestPoseFallback` matches legacy `Heavy`/`Muscular`/`Skinny` torso volumes identically.
    pub fn from_skeleton_metrics(skel: SkeletonMetrics) -> Self {
        let chest_ant = skel.region_anterior_mm(Some("SKEL_Spine3"));
        let chest_post = skel.region_posterior_mm(Some("SKEL_Spine3"));
        let belly_ant = skel.region_anterior_mm(Some("SKEL_Spine1"));
        let belly_post = skel.region_posterior_mm(Some("SKEL_Spine1"));
        let pelvis_ant = skel.region_anterior_mm(Some("SKEL_Pelvis"));
        let pelvis_post = skel.region_posterior_mm(Some("SKEL_Pelvis"));
        Self {
            chest_anterior_mm: chest_ant.max(25),
            chest_posterior_mm: chest_post.max(25),
            chest_width_mm: skel.region_width_mm(Some("SKEL_Spine3")).max(120),
            belly_anterior_mm: belly_ant.max(25),
            belly_posterior_mm: belly_post.max(25),
            waist_width_mm: skel.region_width_mm(Some("SKEL_Spine1")).max(120),
            pelvis_anterior_mm: pelvis_ant.max(25),
            pelvis_posterior_mm: pelvis_post.max(25),
            hip_width_mm: skel.region_width_mm(Some("SKEL_Pelvis")).max(120),
            shoulder_width_mm: if skel.shoulder_width_mm > 0 {
                skel.shoulder_width_mm
            } else {
                skel.region_width_mm(Some("SKEL_Spine3"))
            },
            arm_radius_mm: skel.effective_arm_radius_mm(),
            thigh_radius_mm: skel.effective_thigh_radius_mm(),
        }
    }

    /// Apply explicit [`BodyMetricsMmSpec`] overrides on top of baseline directional metrics.
    pub fn with_overrides(mut self, spec: &BodyMetricsMmSpec) -> Self {
        if let Some(d) = spec.chest_depth_mm {
            if spec.chest_anterior_mm.is_none() && spec.chest_posterior_mm.is_none() {
                let ant = ((d as f32) * 0.58).round() as u16;
                self.chest_anterior_mm = ant.max(20);
                self.chest_posterior_mm = d.saturating_sub(ant).max(20);
            }
        }
        if let Some(v) = spec.chest_anterior_mm {
            self.chest_anterior_mm = v.max(20);
        }
        if let Some(v) = spec.chest_posterior_mm {
            self.chest_posterior_mm = v.max(20);
        }
        if let Some(v) = spec.chest_width_mm {
            self.chest_width_mm = v.max(100);
        }

        if let Some(d) = spec.belly_depth_mm {
            if spec.belly_anterior_mm.is_none() && spec.belly_posterior_mm.is_none() {
                let ant = ((d as f32) * 0.58).round() as u16;
                self.belly_anterior_mm = ant.max(20);
                self.belly_posterior_mm = d.saturating_sub(ant).max(20);
            }
        }
        if let Some(v) = spec.belly_anterior_mm {
            self.belly_anterior_mm = v.max(20);
        }
        if let Some(v) = spec.belly_posterior_mm {
            self.belly_posterior_mm = v.max(20);
        }
        if let Some(v) = spec.waist_width_mm {
            self.waist_width_mm = v.max(100);
        }

        if let Some(d) = spec.pelvis_depth_mm {
            if spec.pelvis_anterior_mm.is_none() && spec.pelvis_posterior_mm.is_none() {
                let ant = ((d as f32) * 0.45).round() as u16;
                self.pelvis_anterior_mm = ant.max(20);
                self.pelvis_posterior_mm = d.saturating_sub(ant).max(20);
            }
        }
        if let Some(v) = spec.pelvis_anterior_mm {
            self.pelvis_anterior_mm = v.max(20);
        }
        if let Some(v) = spec.pelvis_posterior_mm {
            self.pelvis_posterior_mm = v.max(20);
        }
        if let Some(v) = spec.hip_width_mm {
            self.hip_width_mm = v.max(100);
        }
        if let Some(v) = spec.shoulder_width_mm {
            self.shoulder_width_mm = v.max(100);
        }
        if let Some(v) = spec.limb_radius_mm {
            if spec.arm_radius_mm.is_none() {
                self.arm_radius_mm = ((v as f32) * 0.72).round().max(18.0) as u16;
            }
            if spec.thigh_radius_mm.is_none() {
                self.thigh_radius_mm = ((v as f32) * 1.28).round().max(28.0) as u16;
            }
        }
        if let Some(v) = spec.arm_radius_mm {
            self.arm_radius_mm = v.max(18);
        }
        if let Some(v) = spec.thigh_radius_mm {
            self.thigh_radius_mm = v.max(28);
        }
        self
    }

    /// Apply a signed CBPC-style weight-morph delta while keeping all radii anatomically positive.
    pub fn apply_delta(self, d: BodyMetricsDeltaMm) -> Self {
        let add_clamped = |base: u16, delta: f32, lo: u16, hi: u16| -> u16 {
            let v = if delta.is_finite() {
                (base as f32 + delta).round()
            } else {
                base as f32
            };
            v.clamp(lo as f32, hi as f32) as u16
        };
        Self {
            chest_anterior_mm: add_clamped(self.chest_anterior_mm, d.chest_anterior_mm, 25, 450),
            chest_posterior_mm: add_clamped(self.chest_posterior_mm, d.chest_posterior_mm, 25, 350),
            chest_width_mm: add_clamped(self.chest_width_mm, d.chest_width_mm, 120, 750),
            belly_anterior_mm: add_clamped(self.belly_anterior_mm, d.belly_anterior_mm, 25, 500),
            belly_posterior_mm: add_clamped(self.belly_posterior_mm, d.belly_posterior_mm, 25, 350),
            waist_width_mm: add_clamped(self.waist_width_mm, d.waist_width_mm, 120, 750),
            pelvis_anterior_mm: add_clamped(self.pelvis_anterior_mm, d.pelvis_anterior_mm, 25, 400),
            pelvis_posterior_mm: add_clamped(
                self.pelvis_posterior_mm,
                d.pelvis_posterior_mm,
                25,
                450,
            ),
            hip_width_mm: add_clamped(self.hip_width_mm, d.hip_width_mm, 120, 750),
            shoulder_width_mm: add_clamped(self.shoulder_width_mm, d.shoulder_width_mm, 120, 800),
            arm_radius_mm: add_clamped(self.arm_radius_mm, d.arm_radius_mm, 18, 160),
            thigh_radius_mm: add_clamped(self.thigh_radius_mm, d.thigh_radius_mm, 28, 220),
        }
    }

    /// Synchronize directional radii into a [`SkeletonMetrics`] struct with refreshed hash.
    pub fn apply_to_skeleton_metrics(
        &self,
        mut base: SkeletonMetrics,
        spec: Option<&BodyMetricsMmSpec>,
    ) -> SkeletonMetrics {
        if let Some(s) = spec {
            if let Some(v) = s.pelvis_height_mm {
                base.pelvis_height_mm = quantize_mm_5(v);
            }
            if let Some(v) = s.shoulder_height_mm {
                base.shoulder_height_mm = quantize_mm_5(v);
            }
            if let Some(v) = s.arm_span_mm {
                base.arm_span_mm = quantize_mm_5(v);
            }
            if let Some(v) = s.upper_leg_mm {
                base.upper_leg_mm = quantize_mm_5(v);
            }
            if let Some(v) = s.lower_leg_mm {
                base.lower_leg_mm = quantize_mm_5(v);
            }
            if let Some(v) = s.heel_offset_mm {
                base.heel_offset_mm = quantize_mm_5(v);
            }
        }
        base.chest_anterior_mm = quantize_mm_5(self.chest_anterior_mm);
        base.chest_posterior_mm = quantize_mm_5(self.chest_posterior_mm);
        base.chest_depth_mm = base.chest_anterior_mm.saturating_add(base.chest_posterior_mm);
        base.chest_width_mm = quantize_mm_5(self.chest_width_mm);

        base.belly_anterior_mm = quantize_mm_5(self.belly_anterior_mm);
        base.belly_posterior_mm = quantize_mm_5(self.belly_posterior_mm);
        base.belly_depth_mm = base.belly_anterior_mm.saturating_add(base.belly_posterior_mm);
        base.waist_width_mm = quantize_mm_5(self.waist_width_mm);

        base.pelvis_anterior_mm = quantize_mm_5(self.pelvis_anterior_mm);
        base.pelvis_posterior_mm = quantize_mm_5(self.pelvis_posterior_mm);
        base.pelvis_depth_mm = base
            .pelvis_anterior_mm
            .saturating_add(base.pelvis_posterior_mm);
        base.hip_width_mm = quantize_mm_5(self.hip_width_mm);
        base.shoulder_width_mm = quantize_mm_5(self.shoulder_width_mm);

        base.arm_radius_mm = quantize_mm_5(self.arm_radius_mm);
        base.thigh_radius_mm = quantize_mm_5(self.thigh_radius_mm);
        base.limb_radius_mm = quantize_mm_5(
            ((base.arm_radius_mm as u32 + base.thigh_radius_mm as u32) / 2) as u16,
        );
        base.torso_depth_mm = base.chest_depth_mm.max(base.belly_depth_mm);
        base.recompute_hash();
        base
    }
}

/// Canonical `@role:aux.*` bone role constants.
pub const AUX_ROLE_CHEST_L: &str = "@role:aux.chest_l";
pub const AUX_ROLE_CHEST_R: &str = "@role:aux.chest_r";
pub const AUX_ROLE_GLUTE_L: &str = "@role:aux.glute_l";
pub const AUX_ROLE_GLUTE_R: &str = "@role:aux.glute_r";
pub const AUX_ROLE_BELLY: &str = "@role:aux.belly";
pub const AUX_ROLE_GENITAL_CHAIN: &str = "@role:aux.genital_chain";
pub const AUX_ROLE_TAIL_CHAIN: &str = "@role:aux.tail_chain";
pub const AUX_ROLE_WING_L: &str = "@role:aux.wing_l";
pub const AUX_ROLE_WING_R: &str = "@role:aux.wing_r";
pub const AUX_ROLE_CLOTH_HAIR: &str = "@role:aux.cloth_hair";
pub const AUX_ROLE_PELVIS_RING_TOP: &str = "@role:aux.pelvis_ring_top";
pub const AUX_ROLE_PELVIS_RING_BOT: &str = "@role:aux.pelvis_ring_bot";
pub const AUX_ROLE_PELVIS_RING_L: &str = "@role:aux.pelvis_ring_l";
pub const AUX_ROLE_PELVIS_RING_R: &str = "@role:aux.pelvis_ring_r";
pub const AUX_ROLE_LABIA_L: &str = "@role:aux.labia_l";
pub const AUX_ROLE_LABIA_R: &str = "@role:aux.labia_r";
pub const AUX_ROLE_SPHINCTER_RING: &str = "@role:aux.sphincter_ring";
pub const AUX_ROLE_PERINEUM: &str = "@role:aux.perineum";

/// Detect left/right laterality from a normalized lowercase bone name token stream.
fn detect_side(lower: &str) -> Option<char> {
    // Split on common bone separators (`_`, `-`, `.`, ` `) and also inspect suffix/prefix patterns.
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    for &tok in &tokens {
        match tok {
            "l" | "left" | "lt" => return Some('l'),
            "r" | "right" | "rt" => return Some('r'),
            _ => {}
        }
    }
    if tokens.iter().any(|t| t.starts_with("left") || t.ends_with("left")) {
        return Some('l');
    }
    if tokens.iter().any(|t| t.starts_with("right") || t.ends_with("right")) {
        return Some('r');
    }
    // Check camel/joined suffixes like `breastl` / `breastr` / `glute01l`
    if lower.ends_with("_l") || lower.ends_with(".l") || lower.ends_with("l01") || lower.ends_with("l1") {
        return Some('l');
    }
    if lower.ends_with("_r") || lower.ends_with(".r") || lower.ends_with("r01") || lower.ends_with("r1") {
        return Some('r');
    }
    None
}

/// Auto-classify a custom `.yft` / helper bone name into a canonical `@role:aux.*` token.
///
/// Canonical `rage9_biped_v1` core bones (`SKEL_Pelvis`, `SKEL_Spine3`, `SKEL_Head`, etc.)
/// always return `None` so standard locomotion/IK bones are never misclassified as auxiliary
/// soft-tissue or secondary bones.
pub fn classify_aux_bone_role(bone_name: &str) -> Option<&'static str> {
    let trimmed = bone_name.trim();
    if trimmed.is_empty() || bone_name_to_id(trimmed).is_some() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("facial_") {
        return None;
    }

    let side = detect_side(&lower);

    // Chest / breast / pectoral helper bones.
    if lower.contains("breast")
        || lower.contains("pec")
        || lower.contains("boob")
        || lower.contains("bust")
        || lower.contains("mamm")
        || (lower.contains("chest") && side.is_some())
    {
        return match side {
            Some('l') => Some(AUX_ROLE_CHEST_L),
            Some('r') => Some(AUX_ROLE_CHEST_R),
            _ => None,
        };
    }

    // Glute / buttock / hip-pad helper bones.
    if lower.contains("glute")
        || lower.contains("butt")
        || lower.contains("rear")
        || lower.contains("hip_pad")
        || lower.contains("hippad")
        || (lower.contains("cheek") && !lower.contains("face") && !lower.contains("facial"))
    {
        return match side {
            Some('l') => Some(AUX_ROLE_GLUTE_L),
            Some('r') => Some(AUX_ROLE_GLUTE_R),
            _ => None,
        };
    }

    // Wings (custom creature / fantasy rigs).
    if lower.contains("wing") || lower.contains("pinion") {
        return match side {
            Some('l') => Some(AUX_ROLE_WING_L),
            Some('r') => Some(AUX_ROLE_WING_R),
            _ => None,
        };
    }

    // Tail chain.
    if lower.contains("tail") || lower.contains("caudal") {
        // Distinguish ponytail (hair) from anatomical tail.
        if lower.contains("pony") || lower.contains("pig") || lower.contains("hair") {
            return Some(AUX_ROLE_CLOTH_HAIR);
        }
        return Some(AUX_ROLE_TAIL_CHAIN);
    }

    // Belly / abdomen helper bones.
    if lower.contains("belly")
        || lower.contains("abdomen")
        || lower.contains("stomach")
        || lower.contains("tummy")
        || lower.contains("gut")
        || lower.contains("paunch")
    {
        return Some(AUX_ROLE_BELLY);
    }

    // Orifice / spreader pelvic ring & labia / perineum helper bones.
    if lower.contains("sphincter") || lower.contains("anal_ring") || lower.contains("analring") {
        return Some(AUX_ROLE_SPHINCTER_RING);
    }
    if lower.contains("perineum") || lower.contains("taint") {
        return Some(AUX_ROLE_PERINEUM);
    }
    if lower.contains("pelvis_ring") || lower.contains("orifice_ring") {
        if lower.contains("top") || lower.contains("upper") || lower.contains("ant") {
            return Some(AUX_ROLE_PELVIS_RING_TOP);
        }
        if lower.contains("bot") || lower.contains("lower") || lower.contains("post") {
            return Some(AUX_ROLE_PELVIS_RING_BOT);
        }
        return match side {
            Some('l') => Some(AUX_ROLE_PELVIS_RING_L),
            Some('r') => Some(AUX_ROLE_PELVIS_RING_R),
            _ => None,
        };
    }
    if lower.contains("labia") {
        if let Some(s) = side {
            return Some(if s == 'l' {
                AUX_ROLE_LABIA_L
            } else {
                AUX_ROLE_LABIA_R
            });
        }
    }

    // Genital / groin anatomical chain helper bones.
    if lower.contains("genital")
        || lower.contains("groin")
        || lower.contains("crotch")
        || lower.contains("pelvis_aux")
        || lower.contains("phall")
        || lower.contains("penis")
        || lower.contains("shaft")
        || lower.contains("scrot")
        || lower.contains("vulva")
        || lower.contains("labia")
    {
        return Some(AUX_ROLE_GENITAL_CHAIN);
    }

    // Cloth / hair / physics dangle helper bones.
    if lower.contains("hair")
        || lower.contains("braid")
        || lower.contains("bang")
        || lower.contains("ponytail")
        || lower.contains("cloak")
        || lower.contains("cape")
        || lower.contains("coat")
        || lower.contains("skirt")
        || lower.contains("dress")
        || lower.contains("ribbon")
        || lower.contains("scarf")
        || lower.contains("tassel")
        || lower.contains("cloth")
        || lower.contains("pouch")
        || lower.contains("holster")
        || lower.contains("earring")
        || lower.contains("pendant")
        || lower.contains("dangler")
    {
        return Some(AUX_ROLE_CLOTH_HAIR);
    }

    None
}

/// Resolution tier that produced a [`ResolvedBodyProfile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyProfileTier {
    /// Tier 1 (highest precedence): user's per-anatomy calibration override.
    UserCalibration,
    /// Tier 2: author-provided `body_profile.toml` matched against [`AnatomyIdentityKey`].
    AuthorBodyProfile,
    /// Tier 3: live automatic capsule / mesh scan calibration cached per anatomy key.
    AutoCapsuleCalibration,
    /// Tier 4 (lowest precedence): rest-pose `SkeletonMetrics` fallback.
    RestPoseFallback,
}

/// Sanitized scalar body parameters pushed at runtime by a C-ABI v0.12 companion body plugin.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RuntimeBodyScalars {
    pub age_norm: f32,
    pub muscle_mass: f32,
    pub body_fat: f32,
    pub breast_volume: f32,
    pub garment_support: f32,
}

/// Immutable resolved anatomical profile for a specific actor instance.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedBodyProfile {
    pub profile_id: String,
    pub tier: BodyProfileTier,
    pub identity_key: AnatomyIdentityKey,
    pub effective_metrics: SkeletonMetrics,
    pub directional_mm: DirectionalBodyMetricsMm,
    pub sockets: BTreeMap<String, SocketSpec>,
    pub aux_bones: BTreeMap<String, Vec<String>>,
    pub custom_landmarks: BTreeMap<String, CustomLandmarkSpec>,
    pub soft_tissue_profiles: BTreeMap<String, SoftTissueProfileSpec>,
    pub spring_bones: Vec<SpringBoneSpec>,
    pub sdf_overrides: BTreeMap<String, String>,
    pub garment_refit: GarmentRefitConfig,
    pub material_feedback: MaterialFeedbackSpec,
    /// Active C-ABI v0.12 companion body scalars when a runtime surface is bound to this actor.
    pub runtime_scalars: Option<RuntimeBodyScalars>,
    /// Active C-ABI v0.12 companion dynamic socket overrides indexed by canonical `socket_hash`.
    pub runtime_sockets_by_hash: BTreeMap<u64, RuntimeSocketOverride>,
}

impl ResolvedBodyProfile {
    /// Look up an actor-scoped socket override by bare or namespaced name.
    pub fn resolve_socket(&self, name: &str) -> Option<&SocketSpec> {
        if let Some(sock) = self.sockets.get(name) {
            return Some(sock);
        }
        if let Some((_, bare)) = name.rsplit_once(':') {
            return self.sockets.get(bare);
        }
        None
    }

    /// Look up a dynamic C-ABI v0.12 companion socket pose by full or bare socket name.
    pub fn resolve_runtime_socket(&self, name: &str) -> Option<RuntimeSocketOverride> {
        if self.runtime_sockets_by_hash.is_empty() {
            return None;
        }
        let h_full = hash_canonical_str(name);
        if let Some(&ov) = self.runtime_sockets_by_hash.get(&h_full) {
            return Some(ov);
        }
        if let Some((_, bare)) = name.rsplit_once(':') {
            let h_bare = hash_canonical_str(bare);
            if let Some(&ov) = self.runtime_sockets_by_hash.get(&h_bare) {
                return Some(ov);
            }
        }
        None
    }

    /// Look up an actor-scoped `.bsdf` grid path override for a socket or body-proxy part.
    pub fn resolve_sdf_path(&self, socket_or_part: &str) -> Option<&str> {
        if let Some(p) = self.sdf_overrides.get(socket_or_part) {
            return Some(p.as_str());
        }
        if let Some(sock) = self.resolve_socket(socket_or_part) {
            if let Some(p) = sock.sdf_path.as_deref() {
                return Some(p);
            }
        }
        if let Some((_, bare)) = socket_or_part.rsplit_once(':') {
            return self.sdf_overrides.get(bare).map(String::as_str);
        }
        None
    }

    /// Return concrete bone names mapped to an `@role:aux.*` token for this actor.
    pub fn resolve_aux_bones(&self, role: &str) -> &[String] {
        self.aux_bones.get(role).map_or(&[], Vec::as_slice)
    }

    /// Compute effective [`GarmentRefitParams`] for `mode` using this profile's `[garment_refit]`.
    pub fn effective_refit(&self, mode: GarmentRefitMode) -> GarmentRefitParams {
        self.garment_refit.params_for(mode)
    }

    /// Expand `@role:aux.*` tokens in `base_springs` + actor-scoped `self.spring_bones`,
    /// applying [`GarmentRefitMode`] amplitude and damping attenuation cleanly.
    pub fn resolve_spring_bones(
        &self,
        base_springs: &[SpringBoneSpec],
        refit_mode: GarmentRefitMode,
    ) -> Vec<SpringBoneSpec> {
        let refit = self.effective_refit(refit_mode);
        let mut merged: Vec<SpringBoneSpec> = base_springs.to_vec();
        for actor_spec in &self.spring_bones {
            if let Some(pos) = merged.iter().position(|s| s.id == actor_spec.id) {
                merged[pos] = actor_spec.clone();
            } else {
                merged.push(actor_spec.clone());
            }
        }

        let mut resolved = Vec::with_capacity(merged.len());
        for spec in merged {
            if spec.bone.starts_with("@role:aux.") {
                let mapped = self.resolve_aux_bones(&spec.bone);
                for (idx, concrete_bone) in mapped.iter().enumerate() {
                    let mut expanded = spec.clone();
                    if mapped.len() > 1 {
                        expanded.id = format!("{}_{idx}", spec.id);
                    }
                    expanded.bone = concrete_bone.clone();
                    Self::apply_refit_to_spring(&mut expanded, refit);
                    resolved.push(expanded);
                }
            } else {
                let mut adj = spec;
                // Only attenuate torso/pelvis/aux soft-tissue springs under compression/armor.
                if classify_aux_bone_role(&adj.bone).is_some()
                    || matches!(
                        adj.bone.as_str(),
                        "SKEL_Spine1" | "SKEL_Spine2" | "SKEL_Spine3" | "SKEL_Pelvis"
                    )
                {
                    Self::apply_refit_to_spring(&mut adj, refit);
                }
                resolved.push(adj);
            }
        }
        resolved
    }

    fn apply_refit_to_spring(spec: &mut SpringBoneSpec, refit: GarmentRefitParams) {
        spec.max_offset_mm = (spec.max_offset_mm * refit.spring_amplitude_scale).max(0.0);
        spec.max_rot_deg = (spec.max_rot_deg * refit.spring_amplitude_scale).max(0.0);
        spec.damping = (spec.damping * refit.spring_damping_mult).clamp(0.05, 4.0);
    }
}

/// Bone-relative dynamic socket pose pushed at runtime by a companion body framework (C-ABI v0.12).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RuntimeSocketOverride {
    pub socket_hash: u64,
    pub parent_bone_id: u16,
    pub offset_local_m: [f32; 3],
    pub normal_local: [f32; 3],
    pub opening_radius_m: f32,
}

/// Per-actor dynamic directional body surface metrics & scalar parameters ingested at runtime
/// from a companion body framework (`HostApiVTable::upsert_appearance_surface`, C-ABI v0.12).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeAppearanceSurface {
    pub directional_mm: DirectionalBodyMetricsMm,
    pub age_norm: f32,
    pub muscle_mass: f32,
    pub body_fat: f32,
    pub breast_volume: f32,
    pub garment_support: f32,
    pub sockets: Vec<RuntimeSocketOverride>,
    pub revision: u64,
}

/// 4-tier actor-scoped body profile registry with bounded LRU cache keyed by [`AnatomyIdentityKey`].
///
/// Precedence cascade:
/// 0. `RuntimeAppearanceSurface` (companion body-framework live surface push, C-ABI v0.12)
/// 1. `UserCalibration` (explicit per-anatomy user override)
/// 2. `AuthorBodyProfile` (`body_profile.toml` matched by specificity score)
/// 3. `AutoCapsuleCalibration` (cached live mesh/capsule scan)
/// 4. `RestPoseFallback` (default rest-pose `SkeletonMetrics`)
#[derive(Debug, Clone)]
pub struct BodyProfileRegistry {
    user_calibrations: BTreeMap<AnatomyIdentityKey, BodyProfileSpec>,
    author_profiles: Vec<BodyProfileSpec>,
    auto_calibrations: BTreeMap<AnatomyIdentityKey, BodyMetricsMmSpec>,
    runtime_surfaces: BTreeMap<EntityHandle, RuntimeAppearanceSurface>,
    actor_runtime_cache: BTreeMap<(EntityHandle, AnatomyIdentityKey, u64, u64), Arc<ResolvedBodyProfile>>,
    cache: BTreeMap<(AnatomyIdentityKey, u64), (u64, Arc<ResolvedBodyProfile>)>,
    lru_clock: u64,
    runtime_revision: u64,
    max_cache_entries: usize,
}

impl Default for BodyProfileRegistry {
    fn default() -> Self {
        Self::new(DEFAULT_PROFILE_CACHE_CAPACITY)
    }
}

impl BodyProfileRegistry {
    pub fn new(max_cache_entries: usize) -> Self {
        Self {
            user_calibrations: BTreeMap::new(),
            author_profiles: Vec::new(),
            auto_calibrations: BTreeMap::new(),
            runtime_surfaces: BTreeMap::new(),
            actor_runtime_cache: BTreeMap::new(),
            cache: BTreeMap::new(),
            lru_clock: 0,
            runtime_revision: 0,
            max_cache_entries: max_cache_entries.max(1),
        }
    }

    /// Upsert a runtime companion body-framework surface override for `actor`, invalidating
    /// any cached resolved profile for `actor` immediately.
    pub fn upsert_runtime_surface(
        &mut self,
        actor: EntityHandle,
        mut surface: RuntimeAppearanceSurface,
    ) {
        self.runtime_revision = self.runtime_revision.wrapping_add(1).max(1);
        surface.revision = self.runtime_revision;
        self.runtime_surfaces.insert(actor, surface);
        self.actor_runtime_cache.retain(|&(a, _, _, _), _| a != actor);
    }

    /// Clear any runtime companion body-framework surface override for `actor`, invalidating
    /// its cached resolved profile. Returns `true` if an override existed.
    pub fn clear_runtime_surface(&mut self, actor: EntityHandle) -> bool {
        let removed = self.runtime_surfaces.remove(&actor).is_some();
        if removed {
            self.actor_runtime_cache.retain(|&(a, _, _, _), _| a != actor);
        }
        removed
    }

    /// Inspect an active runtime companion body-framework surface override for `actor`.
    pub fn runtime_surface(&self, actor: EntityHandle) -> Option<&RuntimeAppearanceSurface> {
        self.runtime_surfaces.get(&actor)
    }

    /// Actor-scoped profile resolution layering any active [`RuntimeAppearanceSurface`] pushed
    /// via C-ABI v0.12 on top of the 4-tier [`Self::resolve`] cascade with O(1) cache hit on
    /// steady-state ticks.
    pub fn resolve_for_actor(
        &mut self,
        actor: EntityHandle,
        key: AnatomyIdentityKey,
        fallback_skel: SkeletonMetrics,
        extra_bone_names: &[&str],
    ) -> Arc<ResolvedBodyProfile> {
        let base = self.resolve(key, fallback_skel, extra_bone_names);
        let Some(surf) = self.runtime_surfaces.get(&actor) else {
            return base;
        };
        let subkey = Self::cache_subkey(fallback_skel, extra_bone_names);
        let cache_key = (actor, key, subkey, surf.revision);
        if let Some(hit) = self.actor_runtime_cache.get(&cache_key) {
            return Arc::clone(hit);
        }
        let mut merged = (*base).clone();
        let scalars = RuntimeBodyScalars {
            age_norm: if surf.age_norm.is_finite() {
                surf.age_norm.clamp(0.0, 1.0)
            } else {
                0.0
            },
            muscle_mass: if surf.muscle_mass.is_finite() {
                surf.muscle_mass.clamp(0.0, 1.0)
            } else {
                0.0
            },
            body_fat: if surf.body_fat.is_finite() {
                surf.body_fat.clamp(0.0, 1.0)
            } else {
                0.0
            },
            breast_volume: if surf.breast_volume.is_finite() {
                surf.breast_volume.clamp(0.0, 2.0)
            } else {
                0.0
            },
            garment_support: if surf.garment_support.is_finite() {
                surf.garment_support.clamp(0.0, 1.0)
            } else {
                0.0
            },
        };
        merged.runtime_scalars = Some(scalars);

        let mut d = merged.directional_mm;
        let apply_delta_u16 = |cur: u16, delta_mm: f32, lo: u16, hi: u16| -> u16 {
            ((cur as f32) + delta_mm).round().clamp(lo as f32, hi as f32) as u16
        };
        // Apply C-ABI v0.12 scalar body modulations to channels without explicit mm overrides.
        if surf.directional_mm.chest_anterior_mm > 0 {
            d.chest_anterior_mm = surf.directional_mm.chest_anterior_mm;
        } else {
            let breast_delta = if scalars.breast_volume > 1e-4 {
                scalars.breast_volume * 35.0
            } else {
                0.0
            };
            let muscle_delta = if scalars.muscle_mass > 1e-4 {
                (scalars.muscle_mass - 0.5) * 16.0
            } else {
                0.0
            };
            let total = breast_delta + muscle_delta;
            if total.abs() > 0.25 {
                d.chest_anterior_mm = apply_delta_u16(d.chest_anterior_mm, total, 60, 320);
            }
        }
        if surf.directional_mm.chest_posterior_mm > 0 {
            d.chest_posterior_mm = surf.directional_mm.chest_posterior_mm;
        }
        if surf.directional_mm.chest_width_mm > 0 {
            d.chest_width_mm = surf.directional_mm.chest_width_mm;
        } else if scalars.muscle_mass > 1e-4 {
            let delta = (scalars.muscle_mass - 0.5) * 40.0;
            if delta.abs() > 0.25 {
                d.chest_width_mm = apply_delta_u16(d.chest_width_mm, delta, 200, 620);
            }
        }
        if surf.directional_mm.belly_anterior_mm > 0 {
            d.belly_anterior_mm = surf.directional_mm.belly_anterior_mm;
        } else if scalars.body_fat > 1e-4 {
            let delta = (scalars.body_fat - 0.3) * 70.0;
            if delta.abs() > 0.25 {
                d.belly_anterior_mm = apply_delta_u16(d.belly_anterior_mm, delta, 60, 360);
            }
        }
        if surf.directional_mm.belly_posterior_mm > 0 {
            d.belly_posterior_mm = surf.directional_mm.belly_posterior_mm;
        }
        if surf.directional_mm.waist_width_mm > 0 {
            d.waist_width_mm = surf.directional_mm.waist_width_mm;
        } else if scalars.body_fat > 1e-4 {
            let delta = (scalars.body_fat - 0.3) * 80.0;
            if delta.abs() > 0.25 {
                d.waist_width_mm = apply_delta_u16(d.waist_width_mm, delta, 180, 620);
            }
        }
        if surf.directional_mm.pelvis_anterior_mm > 0 {
            d.pelvis_anterior_mm = surf.directional_mm.pelvis_anterior_mm;
        }
        if surf.directional_mm.pelvis_posterior_mm > 0 {
            d.pelvis_posterior_mm = surf.directional_mm.pelvis_posterior_mm;
        } else if scalars.body_fat > 1e-4 {
            let delta = (scalars.body_fat - 0.3) * 40.0;
            if delta.abs() > 0.25 {
                d.pelvis_posterior_mm = apply_delta_u16(d.pelvis_posterior_mm, delta, 60, 320);
            }
        }
        if surf.directional_mm.hip_width_mm > 0 {
            d.hip_width_mm = surf.directional_mm.hip_width_mm;
        } else if scalars.body_fat > 1e-4 {
            let delta = (scalars.body_fat - 0.3) * 60.0;
            if delta.abs() > 0.25 {
                d.hip_width_mm = apply_delta_u16(d.hip_width_mm, delta, 200, 620);
            }
        }
        if surf.directional_mm.shoulder_width_mm > 0 {
            d.shoulder_width_mm = surf.directional_mm.shoulder_width_mm;
        } else if scalars.muscle_mass > 1e-4 {
            let delta = (scalars.muscle_mass - 0.5) * 44.0;
            if delta.abs() > 0.25 {
                d.shoulder_width_mm = apply_delta_u16(d.shoulder_width_mm, delta, 240, 640);
            }
        }
        if surf.directional_mm.arm_radius_mm > 0 {
            d.arm_radius_mm = surf.directional_mm.arm_radius_mm;
        } else if scalars.muscle_mass > 1e-4 || scalars.body_fat > 1e-4 {
            let m_delta = if scalars.muscle_mass > 1e-4 {
                (scalars.muscle_mass - 0.5) * 18.0
            } else {
                0.0
            };
            let f_delta = if scalars.body_fat > 1e-4 {
                (scalars.body_fat - 0.3) * 14.0
            } else {
                0.0
            };
            let delta = m_delta + f_delta;
            if delta.abs() > 0.25 {
                d.arm_radius_mm = apply_delta_u16(d.arm_radius_mm, delta, 30, 120);
            }
        }
        if surf.directional_mm.thigh_radius_mm > 0 {
            d.thigh_radius_mm = surf.directional_mm.thigh_radius_mm;
        } else if scalars.muscle_mass > 1e-4 || scalars.body_fat > 1e-4 {
            let m_delta = if scalars.muscle_mass > 1e-4 {
                (scalars.muscle_mass - 0.5) * 20.0
            } else {
                0.0
            };
            let f_delta = if scalars.body_fat > 1e-4 {
                (scalars.body_fat - 0.3) * 24.0
            } else {
                0.0
            };
            let delta = m_delta + f_delta;
            if delta.abs() > 0.25 {
                d.thigh_radius_mm = apply_delta_u16(d.thigh_radius_mm, delta, 45, 160);
            }
        }
        merged.directional_mm = d;
        merged.effective_metrics = d.apply_to_skeleton_metrics(merged.effective_metrics, None);

        // Modulate soft-tissue compliance/rebound and spring-bone jiggle by `garment_support` & `age_norm`.
        let support_amp = (1.0 - 0.65 * scalars.garment_support).clamp(0.15, 1.0);
        let support_damp = (1.0 + 0.50 * scalars.garment_support).clamp(1.0, 2.0);
        let age_softness = (1.0 + 0.18 * scalars.age_norm).clamp(1.0, 1.25);
        if scalars.garment_support > 1e-4 || scalars.age_norm > 1e-4 {
            for sp in &mut merged.spring_bones {
                sp.max_offset_mm = (sp.max_offset_mm * support_amp).max(0.0);
                sp.max_rot_deg = (sp.max_rot_deg * support_amp).max(0.0);
                sp.damping = (sp.damping * support_damp).clamp(0.05, 4.0);
            }
            for st in merged.soft_tissue_profiles.values_mut() {
                st.compliance = (st.compliance * support_amp * age_softness).clamp(0.05, 1.5);
                st.viscoelastic_rebound_sec =
                    (st.viscoelastic_rebound_sec * age_softness).clamp(0.05, 2.0);
                st.tier2_bulge_gain = (st.tier2_bulge_gain * support_amp).clamp(0.1, 2.0);
            }
        }

        // Layer C-ABI v0.12 dynamic companion sockets (by canonical hash) onto `merged.sockets`
        // and `merged.runtime_sockets_by_hash` so corridor/contact solvers consume them on Frame T.
        for &rs in &surf.sockets {
            if rs.socket_hash == 0
                || !rs.offset_local_m.iter().all(|v| v.is_finite())
                || !rs.normal_local.iter().all(|v| v.is_finite())
            {
                continue;
            }
            merged.runtime_sockets_by_hash.insert(rs.socket_hash, rs);
            let rot_deg = Vec3::from_array(rs.normal_local)
                .try_normalize()
                .map(|n| {
                    let q = Quat::from_rotation_arc(Vec3::Y, n).normalize();
                    let (rx, ry, rz) = q.to_euler(EulerRot::XYZ);
                    [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()]
                });
            for (sock_name, sock) in &mut merged.sockets {
                let matches_full = hash_canonical_str(sock_name) == rs.socket_hash;
                let matches_bare = sock_name
                    .rsplit_once(':')
                    .is_some_and(|(_, bare)| hash_canonical_str(bare) == rs.socket_hash);
                if matches_full || matches_bare {
                    if rs.parent_bone_id > 0 {
                        if let Some(bname) = bone_id_to_name(rs.parent_bone_id) {
                            sock.parent_bone = bname.to_string();
                        }
                    }
                    sock.offset_local = rs.offset_local_m;
                    if let Some(rd) = rot_deg {
                        sock.rotation_deg = rd;
                    }
                    if rs.opening_radius_m.is_finite() && rs.opening_radius_m > 1e-4 {
                        sock.entry_radius_m = Some(rs.opening_radius_m.clamp(0.004, 0.20));
                    }
                }
            }
        }

        let arc = Arc::new(merged);
        if self.actor_runtime_cache.len() >= self.max_cache_entries {
            self.actor_runtime_cache.clear();
        }
        self.actor_runtime_cache.insert(cache_key, Arc::clone(&arc));
        arc
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    pub fn max_cache_entries(&self) -> usize {
        self.max_cache_entries
    }

    /// Tier 1: register a user calibration profile for an exact [`AnatomyIdentityKey`].
    pub fn register_user_calibration(
        &mut self,
        key: AnatomyIdentityKey,
        spec: BodyProfileSpec,
    ) {
        self.user_calibrations.insert(key, spec);
        self.invalidate_key(key);
    }

    /// Tier 2: register an author-provided `body_profile.toml` (later profiles override matching `body.id`).
    pub fn register_author_profile(&mut self, spec: BodyProfileSpec) {
        if let Some(pos) = self
            .author_profiles
            .iter()
            .position(|p| p.body.id == spec.body.id)
        {
            self.author_profiles[pos] = spec;
        } else {
            self.author_profiles.push(spec);
        }
        self.clear_cache();
    }

    /// Tier 3: register an automatic capsule/bounds calibration for an exact [`AnatomyIdentityKey`].
    pub fn register_auto_calibration(
        &mut self,
        key: AnatomyIdentityKey,
        metrics: BodyMetricsMmSpec,
    ) {
        self.auto_calibrations.insert(key, metrics);
        self.invalidate_key(key);
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.actor_runtime_cache.clear();
    }

    fn invalidate_key(&mut self, key: AnatomyIdentityKey) {
        self.cache.retain(|&(k, _), _| k != key);
        // Merged profiles inherit every channel the companion left unspecified.
        self.actor_runtime_cache.retain(|&(_, k, _, _), _| k != key);
    }

    fn extra_bones_hash(extra_bone_names: &[&str]) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for name in extra_bone_names {
            for &b in name.as_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x00000100000001b3);
            }
            h ^= 0xff;
            h = h.wrapping_mul(0x00000100000001b3);
        }
        h
    }

    fn cache_subkey(fallback_skel: SkeletonMetrics, extra_bone_names: &[&str]) -> u64 {
        fallback_skel.hash ^ Self::extra_bones_hash(extra_bone_names).rotate_left(17)
    }

    /// Resolve the effective [`ResolvedBodyProfile`] for `(key, fallback_skel, extra_bone_names)`,
    /// hitting the bounded LRU cache on steady-state ticks (zero allocations on cache hit!).
    pub fn resolve(
        &mut self,
        key: AnatomyIdentityKey,
        fallback_skel: SkeletonMetrics,
        extra_bone_names: &[&str],
    ) -> Arc<ResolvedBodyProfile> {
        let subkey = Self::cache_subkey(fallback_skel, extra_bone_names);
        let full_key = (key, subkey);
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let stamp = self.lru_clock;

        if let Some((last_used, arc)) = self.cache.get_mut(&full_key) {
            *last_used = stamp;
            return Arc::clone(arc);
        }

        let resolved = Arc::new(self.compute_resolved(key, fallback_skel, extra_bone_names));

        if self.cache.len() >= self.max_cache_entries {
            if let Some(evict_key) = self
                .cache
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(&k, _)| k)
            {
                self.cache.remove(&evict_key);
            }
        }
        self.cache.insert(full_key, (stamp, Arc::clone(&resolved)));
        resolved
    }

    /// Read-only resolution (checks cache first, otherwise computes without mutating cache).
    pub fn resolve_readonly(
        &self,
        key: AnatomyIdentityKey,
        fallback_skel: SkeletonMetrics,
        extra_bone_names: &[&str],
    ) -> Arc<ResolvedBodyProfile> {
        let subkey = Self::cache_subkey(fallback_skel, extra_bone_names);
        if let Some((_, arc)) = self.cache.get(&(key, subkey)) {
            return Arc::clone(arc);
        }
        Arc::new(self.compute_resolved(key, fallback_skel, extra_bone_names))
    }

    fn resolve_material_feedback(&self, key: AnatomyIdentityKey) -> MaterialFeedbackSpec {
        let mut resolved = MaterialFeedbackSpec::default();
        let mut matches: Vec<(u32, usize, MaterialFeedbackOverlaySpec)> = self
            .author_profiles
            .iter()
            .enumerate()
            .filter_map(|(idx, spec)| {
                let specificity = spec.matcher.match_specificity(key)?;
                let overlay = spec.material_feedback?;
                Some((specificity, idx, overlay))
            })
            .collect();
        matches.sort_by_key(|&(specificity, idx, _)| (specificity, idx));
        for (_, _, overlay) in matches {
            resolved.apply_overlay(&overlay);
        }
        if let Some(user_spec) = self.user_calibrations.get(&key) {
            if let Some(ref overlay) = user_spec.material_feedback {
                resolved.apply_overlay(overlay);
            }
        }
        resolved.sanitized()
    }

    fn compute_resolved(
        &self,
        key: AnatomyIdentityKey,
        fallback_skel: SkeletonMetrics,
        extra_bone_names: &[&str],
    ) -> ResolvedBodyProfile {
        let resolved_material_feedback = self.resolve_material_feedback(key);

        // Auto-classify any live extra bone names first so explicit profile `[aux_bones]` can override them.
        let mut auto_aux: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for &bone_name in extra_bone_names {
            if let Some(role) = classify_aux_bone_role(bone_name) {
                let list = auto_aux.entry(role.to_string()).or_default();
                if !list.iter().any(|b| b == bone_name) {
                    list.push(bone_name.to_string());
                }
            }
        }

        let weight_norm = (key.weight_bucket_q as f32 / 100.0).clamp(-1.0, 1.0);

        // Tier 1: UserCalibration
        if let Some(user_spec) = self.user_calibrations.get(&key) {
            return Self::build_from_spec(
                user_spec,
                BodyProfileTier::UserCalibration,
                key,
                fallback_skel,
                weight_norm,
                auto_aux,
                resolved_material_feedback,
            );
        }

        // Tier 2: AuthorBodyProfile (highest specificity; later registration breaks ties)
        let mut best_author: Option<(u32, &BodyProfileSpec)> = None;
        for spec in &self.author_profiles {
            if let Some(score) = spec.matcher.match_specificity(key) {
                if best_author.is_none_or(|(best_score, _)| score >= best_score) {
                    best_author = Some((score, spec));
                }
            }
        }
        if let Some((_, author_spec)) = best_author {
            return Self::build_from_spec(
                author_spec,
                BodyProfileTier::AuthorBodyProfile,
                key,
                fallback_skel,
                weight_norm,
                auto_aux,
                resolved_material_feedback,
            );
        }

        // Tier 3: AutoCapsuleCalibration
        if let Some(auto_metrics) = self.auto_calibrations.get(&key) {
            let directional_mm = DirectionalBodyMetricsMm::from_skeleton_metrics(fallback_skel)
                .with_overrides(auto_metrics);
            let effective_metrics =
                directional_mm.apply_to_skeleton_metrics(fallback_skel, Some(auto_metrics));
            return ResolvedBodyProfile {
                profile_id: format!("auto_capsule:{}", key.file_slug()),
                tier: BodyProfileTier::AutoCapsuleCalibration,
                identity_key: key,
                effective_metrics,
                directional_mm,
                sockets: BTreeMap::new(),
                aux_bones: auto_aux,
                custom_landmarks: BTreeMap::new(),
                soft_tissue_profiles: BTreeMap::new(),
                spring_bones: Vec::new(),
                sdf_overrides: BTreeMap::new(),
                garment_refit: GarmentRefitConfig::default(),
                material_feedback: resolved_material_feedback,
                runtime_scalars: None,
                runtime_sockets_by_hash: BTreeMap::new(),
            };
        }

        // Tier 4: RestPoseFallback
        let directional_mm = DirectionalBodyMetricsMm::from_skeleton_metrics(fallback_skel);
        ResolvedBodyProfile {
            profile_id: "rest_pose_fallback".into(),
            tier: BodyProfileTier::RestPoseFallback,
            identity_key: key,
            effective_metrics: fallback_skel,
            directional_mm,
            sockets: BTreeMap::new(),
            aux_bones: auto_aux,
            custom_landmarks: BTreeMap::new(),
            soft_tissue_profiles: BTreeMap::new(),
            spring_bones: Vec::new(),
            sdf_overrides: BTreeMap::new(),
            garment_refit: GarmentRefitConfig::default(),
            material_feedback: resolved_material_feedback,
            runtime_scalars: None,
            runtime_sockets_by_hash: BTreeMap::new(),
        }
    }

    fn build_from_spec(
        spec: &BodyProfileSpec,
        tier: BodyProfileTier,
        key: AnatomyIdentityKey,
        fallback_skel: SkeletonMetrics,
        weight_norm: f32,
        mut aux_bones: BTreeMap<String, Vec<String>>,
        material_feedback: MaterialFeedbackSpec,
    ) -> ResolvedBodyProfile {
        let base_dir = DirectionalBodyMetricsMm::from_skeleton_metrics(fallback_skel)
            .with_overrides(&spec.metrics_mm);
        let morph_delta = spec
            .weight_morph
            .sample_delta(weight_norm, spec.weight_morph.muscular_factor);
        let directional_mm = base_dir.apply_delta(morph_delta);
        let effective_metrics =
            directional_mm.apply_to_skeleton_metrics(fallback_skel, Some(&spec.metrics_mm));

        // Explicit `[aux_bones]` overrides win over auto-classified bone lists.
        for (role, mapping) in &spec.aux_bones {
            aux_bones.insert(role.clone(), mapping.to_vec());
        }

        ResolvedBodyProfile {
            profile_id: spec.body.id.clone(),
            tier,
            identity_key: key,
            effective_metrics,
            directional_mm,
            sockets: spec.sockets.clone(),
            aux_bones,
            custom_landmarks: spec.custom_landmarks.clone(),
            soft_tissue_profiles: spec.soft_tissue_profiles.clone(),
            spring_bones: spec.spring_bones.clone(),
            sdf_overrides: spec.sdf_overrides.clone(),
            garment_refit: spec.garment_refit.clone(),
            material_feedback,
            runtime_scalars: None,
            runtime_sockets_by_hash: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fixed landmarks for a 1.80 m standing rig, in mm.
    fn fixture_rig() -> SkeletonMetrics {
        SkeletonMetrics::from_measurements_mm(960, 1480, 1800, 455, 445, 25)
    }
    // Generate a 400 mm wide elliptical chest section.
    fn generated_surface(depth_radius_mm: u16) -> RuntimeAppearanceSurface {
        let mut d = DirectionalBodyMetricsMm::from_skeleton_metrics(fixture_rig());
        let mut bounds = [i32::MAX, i32::MIN, i32::MAX, i32::MIN];
        for i in 0..32 {
            let (sin, cos) = (std::f32::consts::TAU * i as f32 / 32.0).sin_cos();
            let x = (200.0 * cos).round() as i32;
            let y = (depth_radius_mm as f32 * sin).round() as i32;
            bounds = [
                bounds[0].min(x),
                bounds[1].max(x),
                bounds[2].min(y),
                bounds[3].max(y),
            ];
        }
        d.chest_width_mm = (bounds[1] - bounds[0]) as u16;
        d.chest_anterior_mm = (-bounds[2]) as u16;
        d.chest_posterior_mm = bounds[3] as u16;
        RuntimeAppearanceSurface {
            directional_mm: d,
            age_norm: 0.0,
            muscle_mass: 0.0,
            body_fat: 0.0,
            breast_volume: 0.0,
            garment_support: 0.0,
            sockets: vec![],
            revision: 0,
        }
    }

    #[test]
    fn same_rig_surface_swaps_refresh_proxies_and_isolate_actors() {
        use crate::{
            body_proxy::resolve_body_volume_for_actor, manifest::PostureState,
            pose_eval::evaluate_actor_rig_pose,
        };
        use backlot_bridge::TransformPod;

        let mut reg = BodyProfileRegistry::default();
        let key = AnatomyIdentityKey {
            skeleton_sig_hash: 777,
            ..Default::default()
        };
        let skel = fixture_rig();
        let rig = |actor| {
            evaluate_actor_rig_pose(
                "fixture",
                actor,
                TransformPod::IDENTITY,
                skel,
                PostureState::Standing,
                &[],
                [0.0; 3],
                &[],
            )
        };
        let changing = rig(EntityHandle::new(1, 1));
        let control = rig(EntityHandle::new(2, 1));
        let volume = |pose, profile: &ResolvedBodyProfile| {
            resolve_body_volume_for_actor(
                pose,
                skel,
                Some(profile),
                GarmentRefitMode::Natural,
                None,
            )
        };
        let a = generated_surface(120);
        let b = generated_surface(180);
        reg.upsert_runtime_surface(control.actor, a.clone());
        let stable = reg.resolve_for_actor(control.actor, key, skel, &[]);
        let baseline = volume(&control, &stable);
        for (surface, radius) in [(&a, 120), (&b, 180), (&a, 120), (&b, 180), (&a, 120)] {
            reg.upsert_runtime_surface(changing.actor, surface.clone());
            let profile = reg.resolve_for_actor(changing.actor, key, skel, &[]);
            assert_eq!(profile.directional_mm, surface.directional_mm);
            assert_eq!(profile.effective_metrics.chest_depth_mm, radius * 2);
            let current = volume(&changing, &profile);
            assert!((current.chest.radii[0] - 0.2).abs() < 1e-6);
            assert!((current.chest.radii[1] * 1000.0 - radius as f32).abs() < 1e-3);
            assert_eq!(current.belly, baseline.belly);
            assert_eq!(current.pelvis, baseline.pelvis);
            if radius == 120 {
                assert_eq!(current.chest, baseline.chest);
            }
            let other = reg.resolve_for_actor(control.actor, key, skel, &[]);
            assert!(Arc::ptr_eq(&stable, &other));
            assert_eq!(volume(&control, &other), baseline);
        }
    }

    #[test]
    fn recalibration_refreshes_inherited_channels_under_an_unchanged_surface() {
        let mut reg = BodyProfileRegistry::default();
        let actor = EntityHandle::new(1, 1);
        let key = AnatomyIdentityKey::default();
        let skel = fixture_rig();
        let mut partial = generated_surface(120);
        partial.directional_mm.chest_anterior_mm = 0;
        reg.upsert_runtime_surface(actor, partial);
        for radius in [120, 180, 120] {
            reg.register_auto_calibration(
                key,
                BodyMetricsMmSpec {
                    chest_anterior_mm: Some(radius),
                    chest_posterior_mm: Some(90),
                    ..Default::default()
                },
            );
            let profile = reg.resolve_for_actor(actor, key, skel, &[]);
            assert_eq!(profile.directional_mm.chest_anterior_mm, radius);
            assert_eq!(profile.directional_mm.chest_posterior_mm, 120);
        }
    }

    const SAMPLE_CURVY_PROFILE: &str = r#"
[body]
id = "acme.body-curvy"
name = "Curvy Custom Body"
version = "1.0.0"

[match]
ped_model_hashes = [1001]
skeleton_sig_hashes = [777]

[metrics_mm]
chest_anterior_mm = 175
chest_posterior_mm = 95
chest_width_mm = 370
belly_anterior_mm = 120
belly_posterior_mm = 90
waist_width_mm = 285
pelvis_anterior_mm = 115
pelvis_posterior_mm = 165
hip_width_mm = 420
arm_radius_mm = 44
thigh_radius_mm = 92

[weight_morph.skinny]
chest_anterior_mm = -20.0
belly_anterior_mm = -25.0
pelvis_posterior_mm = -20.0
hip_width_mm = -40.0

[weight_morph.heavy]
chest_anterior_mm = 30.0
belly_anterior_mm = 55.0
pelvis_posterior_mm = 35.0
hip_width_mm = 60.0

[aux_bones]
"@role:aux.chest_l" = "CUSTOM_L_Chest"
"@role:aux.chest_r" = "CUSTOM_R_Chest"
"@role:aux.tail_chain" = ["TAIL_01", "TAIL_02"]

[sockets.chest_center]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.18, 0.02]
proxy_part = "chest"
sdf_path = "sdfs/curvy_chest.bsdf"

[garment_refit]
default_mode = "natural"

[garment_refit.compressed]
radial_scale = 0.85
anterior_scale = 0.88
spring_amplitude_scale = 0.35
spring_damping_mult = 1.60
"#;

    #[test]
    fn parses_body_profile_applies_weight_morph_and_4tier_cascade() {
        let spec = parse_body_profile_toml(SAMPLE_CURVY_PROFILE).expect("parse profile");
        assert_eq!(spec.body.id, "acme.body-curvy");

        let mut reg = BodyProfileRegistry::new(2);
        let base_key = AnatomyIdentityKey {
            ped_model_hash: 1001,
            base_body_upper_hash: 10,
            base_body_lower_hash: 20,
            skeleton_sig_hash: 777,
            weight_bucket_q: 0,
        };
        let skel = SkeletonMetrics::preset_average();

        // Tier 4 fallback when registry has no matching profile
        let t4 = reg.resolve(base_key, skel, &["RB_Glute_L", "RB_Glute_R"]);
        assert_eq!(t4.tier, BodyProfileTier::RestPoseFallback);
        assert_eq!(t4.resolve_aux_bones(AUX_ROLE_GLUTE_L), &["RB_Glute_L"]);
        assert_eq!(t4.resolve_aux_bones(AUX_ROLE_GLUTE_R), &["RB_Glute_R"]);

        // Tier 3 AutoCapsuleCalibration beats Tier 4
        reg.register_auto_calibration(
            base_key,
            BodyMetricsMmSpec {
                chest_anterior_mm: Some(150),
                chest_posterior_mm: Some(90),
                ..Default::default()
            },
        );
        let t3 = reg.resolve(base_key, skel, &[]);
        assert_eq!(t3.tier, BodyProfileTier::AutoCapsuleCalibration);
        assert_eq!(t3.directional_mm.chest_anterior_mm, 150);

        // Tier 2 AuthorBodyProfile beats Tier 3
        reg.register_author_profile(spec.clone());
        let t2 = reg.resolve(base_key, skel, &["RB_Glute_L"]);
        assert_eq!(t2.tier, BodyProfileTier::AuthorBodyProfile);
        assert_eq!(t2.directional_mm.chest_anterior_mm, 175);
        assert_eq!(t2.directional_mm.pelvis_posterior_mm, 165);
        assert_eq!(t2.resolve_aux_bones(AUX_ROLE_CHEST_L), &["CUSTOM_L_Chest"]);
        assert_eq!(t2.resolve_aux_bones(AUX_ROLE_GLUTE_L), &["RB_Glute_L"]);
        assert_eq!(t2.resolve_sdf_path("chest_center"), Some("sdfs/curvy_chest.bsdf"));

        // Weight morphing: +1.0 heavy vs -1.0 skinny linearly shifts radii
        let heavy_key = AnatomyIdentityKey {
            weight_bucket_q: 100,
            ..base_key
        };
        let skinny_key = AnatomyIdentityKey {
            weight_bucket_q: -100,
            ..base_key
        };
        let heavy = reg.resolve(heavy_key, skel, &[]);
        let skinny = reg.resolve(skinny_key, skel, &[]);
        assert_eq!(heavy.directional_mm.belly_anterior_mm, 175); // 120 + 55
        assert_eq!(skinny.directional_mm.belly_anterior_mm, 95); // 120 - 25
        assert_eq!(heavy.directional_mm.hip_width_mm, 480); // 420 + 60
        assert_eq!(skinny.directional_mm.hip_width_mm, 380); // 420 - 40

        // Bounded LRU cache respects max_cache_entries = 2
        assert!(reg.cache_len() <= 2);

        // Tier 1 UserCalibration beats Tier 2
        let mut user_spec = spec;
        user_spec.body.id = "user.custom".into();
        user_spec.metrics_mm.chest_anterior_mm = Some(190);
        reg.register_user_calibration(base_key, user_spec);
        let t1 = reg.resolve(base_key, skel, &[]);
        assert_eq!(t1.tier, BodyProfileTier::UserCalibration);
        assert_eq!(t1.directional_mm.chest_anterior_mm, 190);
    }

    #[test]
    fn classify_aux_bone_role_covers_all_canonical_roles_and_rejects_core_bones() {
        assert_eq!(classify_aux_bone_role("SKEL_Spine3"), None);
        assert_eq!(classify_aux_bone_role("SKEL_Pelvis"), None);
        assert_eq!(classify_aux_bone_role("FACIAL_L_Cheek"), None);

        assert_eq!(classify_aux_bone_role("RB_L_Breast"), Some(AUX_ROLE_CHEST_L));
        assert_eq!(classify_aux_bone_role("MH_Pec_Right"), Some(AUX_ROLE_CHEST_R));
        assert_eq!(classify_aux_bone_role("DEF_Glute_L"), Some(AUX_ROLE_GLUTE_L));
        assert_eq!(classify_aux_bone_role("JNT_Butt_R"), Some(AUX_ROLE_GLUTE_R));
        assert_eq!(classify_aux_bone_role("AUX_Belly_01"), Some(AUX_ROLE_BELLY));
        assert_eq!(
            classify_aux_bone_role("PH_Genital_02"),
            Some(AUX_ROLE_GENITAL_CHAIN)
        );
        assert_eq!(
            classify_aux_bone_role("JNT_Tail_03"),
            Some(AUX_ROLE_TAIL_CHAIN)
        );
        assert_eq!(classify_aux_bone_role("DEF_Wing_L_01"), Some(AUX_ROLE_WING_L));
        assert_eq!(classify_aux_bone_role("Wing_Right_Tip"), Some(AUX_ROLE_WING_R));
        assert_eq!(
            classify_aux_bone_role("PH_Ponytail_02"),
            Some(AUX_ROLE_CLOTH_HAIR)
        );
        assert_eq!(
            classify_aux_bone_role("RB_Coat_Hem_01"),
            Some(AUX_ROLE_CLOTH_HAIR)
        );
    }

    #[test]
    fn garment_refit_mode_scales_springs_and_expands_aux_roles() {
        let spec = parse_body_profile_toml(SAMPLE_CURVY_PROFILE).unwrap();
        let mut reg = BodyProfileRegistry::default();
        reg.register_author_profile(spec);
        let key = AnatomyIdentityKey {
            ped_model_hash: 1001,
            skeleton_sig_hash: 777,
            ..Default::default()
        };
        let profile = reg.resolve(key, SkeletonMetrics::preset_average(), &[]);

        let base_springs = vec![
            SpringBoneSpec {
                id: "chest_l".into(),
                bone: AUX_ROLE_CHEST_L.into(),
                freq_hz: 4.0,
                damping: 0.50,
                max_offset_mm: 20.0,
                max_rot_deg: 16.0,
                ..SpringBoneSpec::default()
            },
            SpringBoneSpec {
                id: "tail".into(),
                bone: AUX_ROLE_TAIL_CHAIN.into(),
                freq_hz: 3.0,
                damping: 0.50,
                max_offset_mm: 30.0,
                max_rot_deg: 20.0,
                ..SpringBoneSpec::default()
            },
        ];

        let nat = profile.resolve_spring_bones(&base_springs, GarmentRefitMode::Natural);
        assert_eq!(nat.len(), 3);
        assert_eq!(nat[0].bone, "CUSTOM_L_Chest");
        assert_eq!(nat[1].bone, "TAIL_01");
        assert_eq!(nat[2].bone, "TAIL_02");
        assert!((nat[0].max_offset_mm - 20.0).abs() < 1e-4);

        let comp = profile.resolve_spring_bones(&base_springs, GarmentRefitMode::Compressed);
        // Custom profile compressed: amplitude_scale = 0.35, damping_mult = 1.60
        assert!((comp[0].max_offset_mm - 7.0).abs() < 1e-4);
        assert!((comp[0].damping - 0.80).abs() < 1e-4);

        let armor = profile.resolve_spring_bones(&base_springs, GarmentRefitMode::RigidArmor);
        assert!(armor[0].max_offset_mm <= 1.1);
        assert!(armor[0].damping >= 1.2);
    }

    #[test]
    fn material_feedback_composes_independently_across_mods_without_clobbering_metrics() {
        let mod_a_body = parse_body_profile_toml(
            r#"
[body]
id = "mod_a.curvy"
name = "Mod A Body"
version = "1.0.0"

[match]
ped_model_hashes = [4040]

[metrics_mm]
chest_anterior_mm = 180

[material_feedback]
blanch_gain = 0.60
flush_gain = 0.50
"#,
        )
        .unwrap();

        let mod_b_shader = parse_body_profile_toml(
            r#"
[body]
id = "mod_b.wet_flush"
name = "Mod B Shader"
version = "1.0.0"

[match]
ped_model_hashes = [4040]
skeleton_sig_hashes = [808]

[material_feedback]
moisture_gain = 0.90
preserve_weather_wetness = true
"#,
        )
        .unwrap();

        let mut reg = BodyProfileRegistry::default();
        // Register Mod A and Mod B in registry (Mod A wins body metrics if it's more specific or registered differently,
        // or test lower-specificity Mod B adding `[material_feedback]` while keeping Mod A's higher-specificity chest).
        let mod_a_spec = BodyProfileSpec {
            matcher: BodyProfileMatch {
                ped_model_hashes: vec![4040],
                skeleton_sig_hashes: vec![808],
                ..Default::default()
            },
            ..mod_a_body
        };
        let mod_b_spec = BodyProfileSpec {
            matcher: BodyProfileMatch {
                ped_model_hashes: vec![4040],
                skeleton_sig_hashes: Vec::new(),
                ..Default::default()
            },
            ..mod_b_shader
        };
        reg.register_author_profile(mod_b_spec);
        reg.register_author_profile(mod_a_spec);

        let key = AnatomyIdentityKey {
            ped_model_hash: 4040,
            skeleton_sig_hash: 808,
            ..Default::default()
        };
        let resolved = reg.resolve(key, SkeletonMetrics::preset_average(), &[]);
        // Higher-specificity Mod A won body profile metrics:
        assert_eq!(resolved.profile_id, "mod_a.curvy");
        assert_eq!(resolved.directional_mm.chest_anterior_mm, 180);
        // Mod B's `[material_feedback]` (moisture_gain = 0.90) AND Mod A's (blanch_gain = 0.60) BOTH composed cleanly!
        assert!((resolved.material_feedback.moisture_gain - 0.90).abs() < 1e-5);
        assert!((resolved.material_feedback.blanch_gain - 0.60).abs() < 1e-5);
        assert!((resolved.material_feedback.flush_gain - 0.50).abs() < 1e-5);
        assert!(resolved.material_feedback.preserve_weather_wetness);
    }
}
