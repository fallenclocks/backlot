use std::borrow::Cow;
use std::collections::BTreeMap;

use backlot_audio::{AudioOverrideSpec, RadioStationSpec};
use backlot_vfs::{
    MetaPatchSpec, MloCarveOutSpec, PoolHintSpec, VfsMountSpec, WorldSwapSpec,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    affordance::AnchorModelEntry,
    body_profile::BodyProfileSpec,
    contact_driver::ContactDriverSpec,
    corridor::{CorridorBiomechanics, DepthWaypoint},
    garment::{GarmentRuleSpec, GarmentSlot, GarmentState},
    ik::EffectorAlignMode,
    pose_match::EntryMatchMode,
    spring_bones::SpringBoneSpec,
};

/// Backward-compatible default playback-rate scaling range `[min_rate, max_rate]` across
/// normalized scene intensity (`0.0..=1.0`) when neither `NodeSpec::intensity_rate_range` nor
/// `SceneSpec::intensity_rate_range` is authored.
pub const DEFAULT_INTENSITY_RATE_RANGE: [f32; 2] = [0.70, 1.50];

/// Minimum legal rate bound in `intensity_rate_range`.
pub const MIN_INTENSITY_RATE: f32 = 0.1;

/// Maximum legal rate bound in `intensity_rate_range`.
pub const MAX_INTENSITY_RATE: f32 = 4.0;

#[derive(Debug, Error)]
pub enum ManifestParseError {
    #[error("failed to parse manifest.toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unsupported schema_version {0} (expected 1 or 2)")]
    UnsupportedSchemaVersion(u32),
    #[error("invalid shared_origin pair or reserved bone mask in scene `{0}`")]
    InvalidSharedOrigin(String),
    #[error("invalid paired_hands in scene `{0}`: check schema 2 shared_origin roles, hand bones, offsets, clip-time window, correction limit and competing IK")]
    InvalidPairedHands(String),
    #[error("invalid intensity_rate_range [{lo}, {hi}] at `{field}`: {reason}")]
    InvalidIntensityRateRange {
        field: String,
        lo: f32,
        hi: f32,
        reason: &'static str,
    },
}

/// Optional pack-local asset paths and streaming declarations.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PackAssetsSpec {
    pub anim_dicts: Vec<String>,
    pub clips_dir: Option<String>,
    pub audio_banks: Vec<String>,
    pub props: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackManifest {
    pub schema_version: u32,
    pub pack: PackMeta,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    #[serde(default)]
    pub conflicts: BTreeMap<String, String>,
    #[serde(default)]
    pub blender: BlenderConfig,
    #[serde(default)]
    pub assets: PackAssetsSpec,
    #[serde(default)]
    pub bone_masks: BTreeMap<String, BoneMaskSpec>,
    #[serde(default)]
    pub sockets: BTreeMap<String, SocketSpec>,
    #[serde(default)]
    pub contact_profiles: BTreeMap<String, ContactProfileSpec>,
    #[serde(default)]
    pub scenes: Vec<SceneSpec>,
    #[serde(default)]
    pub overrides: Vec<PartialOverrideSpec>,
    #[serde(default)]
    pub distributions: Vec<DistributionRuleSpec>,
    #[serde(default)]
    pub anim_layers: Vec<AnimLayerSpec>,
    #[serde(default)]
    pub contact_drivers: Vec<ContactDriverSpec>,
    #[serde(default)]
    pub spring_bones: Vec<SpringBoneSpec>,
    #[serde(default)]
    pub garment_states: BTreeMap<String, GarmentRuleSpec>,
    #[serde(default)]
    pub body_profiles: Vec<BodyProfileSpec>,
    #[serde(default)]
    pub anchor_models: Vec<AnchorModelEntry>,
    #[serde(default)]
    pub vfs_mounts: Vec<VfsMountSpec>,
    #[serde(default)]
    pub meta_patches: Vec<MetaPatchSpec>,
    #[serde(default)]
    pub mlo_carve_outs: Vec<MloCarveOutSpec>,
    #[serde(default)]
    pub world_swaps: Vec<WorldSwapSpec>,
    #[serde(default)]
    pub pool_hints: Vec<PoolHintSpec>,
    #[serde(default)]
    pub audio_overrides: Vec<AudioOverrideSpec>,
    #[serde(default)]
    pub radio_stations: Vec<RadioStationSpec>,
}

/// Content rating taxonomy for pack/scene catalog filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentRating {
    #[default]
    Sfw,
    Mature,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackMeta {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub min_framework_version: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub content_rating: ContentRating,
    #[serde(default)]
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlenderConfig {
    #[serde(default = "default_coord_space")]
    pub coordinate_space: String,
    #[serde(default = "default_forward_axis")]
    pub forward_axis: String,
    #[serde(default = "default_unit_scale")]
    pub unit_scale: f32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_rig_profile")]
    pub rig_profile: String,
    #[serde(default = "default_root_bone")]
    pub root_motion_bone: String,
}

impl Default for BlenderConfig {
    fn default() -> Self {
        Self {
            coordinate_space: default_coord_space(),
            forward_axis: default_forward_axis(),
            unit_scale: default_unit_scale(),
            fps: default_fps(),
            rig_profile: default_rig_profile(),
            root_motion_bone: default_root_bone(),
        }
    }
}

fn default_coord_space() -> String {
    "z_up_rh".into()
}
fn default_forward_axis() -> String {
    "-Y".into()
}
fn default_unit_scale() -> f32 {
    1.0
}
fn default_fps() -> u32 {
    30
}
fn default_rig_profile() -> String {
    "rage9_biped_v1".into()
}
fn default_root_bone() -> String {
    "SKEL_ROOT".into()
}
fn default_true() -> bool {
    true
}
fn default_priority() -> u8 {
    50
}
fn default_max_knee_flex_deg() -> f32 {
    45.0
}
fn default_role_yield() -> f32 {
    0.5
}
fn default_blend_sec() -> f32 {
    0.2
}
fn default_rate() -> f32 {
    1.0
}
fn default_crossfade_sec() -> f32 {
    0.15
}
fn default_skeleton_tags() -> Vec<String> {
    vec!["humanoid_biped".into()]
}
fn default_archetype_tags() -> Vec<String> {
    vec!["any".into()]
}
fn default_anchors() -> Vec<String> {
    vec!["open_ground".into()]
}
fn default_trigger_max_distance_m() -> f32 {
    2.5
}
fn default_trigger_cooldown_sec() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoneMaskMode {
    Override,
    Additive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoneMaskSpec {
    pub mode: BoneMaskMode,
    pub bones: Vec<String>,
    #[serde(default)]
    pub include_children: bool,
    #[serde(default = "default_true")]
    pub preserve_cloth_hair: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WantedEscalation {
    #[default]
    None,
    NativeWitness,
    Silent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApproachSpeed {
    #[default]
    Walk,
    Jog,
    Sprint,
}

impl ApproachSpeed {
    pub const fn speed_mps(self) -> f32 {
        match self {
            Self::Walk => 1.45,
            Self::Jog => 3.1,
            Self::Sprint => 5.4,
        }
    }
}

fn default_approach_timeout_sec() -> f32 {
    6.0
}

fn default_max_slope_deg() -> f32 {
    15.0
}

fn default_clearance_radius_m() -> f32 {
    0.65
}

/// Optional Stage 1 native locomotion & spatial-clearance parameters for a scene.
/// When `capture_radius_m` is omitted (`None`), Backlot dynamically derives it
/// from the initiator's `SkeletonMetrics` arm reach and the entry node's IK/window intent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproachSpec {
    #[serde(default)]
    pub capture_radius_m: Option<f32>,
    #[serde(default)]
    pub move_speed: ApproachSpeed,
    #[serde(default = "default_approach_timeout_sec")]
    pub timeout_sec: f32,
    #[serde(default = "default_max_slope_deg")]
    pub max_slope_deg: f32,
    #[serde(default = "default_clearance_radius_m")]
    pub clearance_radius_m: f32,
    #[serde(default)]
    pub warp_duration_sec: Option<f32>,
    /// When `true`, orient both actors cleanly face-to-face on Stage-2 scene entry at the
    /// resolved separation distance (`pair_separation_m` or dynamic reach separation).
    #[serde(default)]
    pub pair_align_facing: bool,
    /// Optional nominal horizontal separation in meters between paired actors when
    /// `pair_align_facing = true` (adjusted proportionally by pair torso depth).
    #[serde(default)]
    pub pair_separation_m: Option<f32>,
}

impl Default for ApproachSpec {
    fn default() -> Self {
        Self {
            capture_radius_m: None,
            move_speed: ApproachSpeed::Walk,
            timeout_sec: default_approach_timeout_sec(),
            max_slope_deg: default_max_slope_deg(),
            clearance_radius_m: default_clearance_radius_m(),
            warp_duration_sec: None,
            pair_align_facing: false,
            pair_separation_m: None,
        }
    }
}

/// Coarse posture state used for automatic posture transition routing between nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostureState {
    #[default]
    Standing,
    Kneeling,
    Seated,
    Prone,
    Supine,
    AllFours,
    SideLying,
    Wall,
    Elevated,
}

/// How a scene is triggered in-world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerMode {
    #[default]
    Manual,
    L2Prompt,
    Radial,
    Proximity,
}

/// Optional in-world trigger metadata for a scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneTriggerSpec {
    #[serde(default)]
    pub mode: TriggerMode,
    #[serde(default)]
    pub prompt_label: Option<String>,
    #[serde(default)]
    pub input_hint: Option<String>,
    #[serde(default)]
    pub radial_category: Option<String>,
    #[serde(default = "default_trigger_max_distance_m")]
    pub max_distance_m: f32,
    #[serde(default = "default_true")]
    pub require_idle: bool,
    #[serde(default = "default_trigger_cooldown_sec")]
    pub cooldown_sec: f32,
}

impl Default for SceneTriggerSpec {
    fn default() -> Self {
        Self {
            mode: TriggerMode::Manual,
            prompt_label: None,
            input_hint: None,
            radial_category: None,
            max_distance_m: default_trigger_max_distance_m(),
            require_idle: true,
            cooldown_sec: default_trigger_cooldown_sec(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneSpec {
    pub id: String,
    pub display_name: String,
    pub entry_node: String,
    #[serde(default = "default_priority")]
    pub priority: u8,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub visibility_tags: Vec<String>,
    #[serde(default)]
    pub content_rating: ContentRating,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub allow_combat_or_downed: bool,
    #[serde(default)]
    pub wanted_escalation: WantedEscalation,
    #[serde(default = "default_anchors")]
    pub allowed_anchors: Vec<String>,
    #[serde(default)]
    pub camera_hint: Option<String>,
    #[serde(default)]
    pub trigger: Option<SceneTriggerSpec>,
    #[serde(default)]
    pub approach: ApproachSpec,
    #[serde(default)]
    pub intensity_rate_range: Option<[f32; 2]>,
    pub roles: Vec<RoleSpec>,
    pub nodes: Vec<NodeSpec>,
    #[serde(default)]
    pub edges: Vec<EdgeSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleSpec {
    pub slot: String,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default = "default_skeleton_tags")]
    pub skeleton_tags: Vec<String>,
    #[serde(default = "default_archetype_tags")]
    pub archetype_tags: Vec<String>,
    #[serde(default = "default_true")]
    pub allow_pelvis_compensation: bool,
    #[serde(default = "default_max_knee_flex_deg")]
    pub max_knee_flex_deg: f32,
    #[serde(default = "default_role_yield")]
    pub yield_weight: f32,
    /// Optional role slot name this actor should look toward in N-actor scenes (defaults to
    /// nearest or corridor-linked partner when unset).
    #[serde(default)]
    pub gaze_target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactRuleMode {
    #[default]
    Forbid,
    SurfaceContact,
    AllowOverlap,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactRuleSpec {
    pub part_a: String,
    pub part_b: String,
    #[serde(default)]
    pub mode: ContactRuleMode,
    #[serde(default)]
    pub max_depth_mm: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactProfileSpec {
    #[serde(default)]
    pub rules: Vec<ContactRuleSpec>,
}

/// Geometric kind of a named socket declared in `[sockets.<name>]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocketKind {
    #[default]
    Point,
    Corridor,
    Chain,
    SurfacePatch,
}

/// High-level multi-part surface contact synthesis archetype for a socket or interaction rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactArchetype {
    /// Five-finger phalanx surface conforming onto a partner torso/limb/head curved surface.
    #[default]
    HandBodyWrap,
    /// Full forearm/arm/calf/thigh capsule wrap around a partner torso, hip, or limb capsule.
    LimbCapsuleWrap,
    /// Localized normal indentation pressing into soft tissue with Tier 2 `SurfaceIndent`.
    SurfacePress,
    /// Tangential sliding traction with LuGre friction + Tier 2 `SurfaceIndent`/`SurfaceDrag`.
    SurfaceSlide,
    /// Perimeter seal compliance around an elliptical orifice opening normal.
    OrificeSeal,
}

/// Named mesh/bone socket declared in `[sockets.<name>]` for anatomical or prop contact targeting.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SocketSpec {
    pub parent_bone: String,
    #[serde(default)]
    pub offset_local: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default)]
    pub proxy_part: Option<String>,
    #[serde(default)]
    pub kind: SocketKind,
    #[serde(default)]
    pub entry_radius_m: Option<f32>,
    #[serde(default)]
    pub entry_radius_x_m: Option<f32>,
    #[serde(default)]
    pub entry_radius_z_m: Option<f32>,
    #[serde(default)]
    pub funnel_depth_m: Option<f32>,
    #[serde(default)]
    pub funnel_flare_ratio: Option<f32>,
    #[serde(default)]
    pub keep_out_normal_local: Option<[f32; 3]>,
    #[serde(default)]
    pub keep_out_clearance_m: Option<f32>,
    #[serde(default)]
    pub entry_yield_threshold: Option<f32>,
    #[serde(default)]
    pub min_depth_m: Option<f32>,
    #[serde(default)]
    pub max_depth_m: Option<f32>,
    #[serde(default)]
    pub curve_bend_deg: Option<[f32; 2]>,
    #[serde(default)]
    pub chain_bones: Vec<String>,
    #[serde(default)]
    pub segment_radii_m: Vec<f32>,
    #[serde(default)]
    pub max_bend_per_joint_deg: Option<f32>,
    #[serde(default)]
    pub patch_radii_m: Option<[f32; 3]>,
    #[serde(default)]
    pub compliance: Option<f32>,
    #[serde(default)]
    pub max_squish_mm: Option<f32>,
    #[serde(default)]
    pub sdf_path: Option<String>,
    #[serde(default)]
    pub depth_waypoints: Vec<DepthWaypoint>,
    #[serde(default)]
    pub hold_aim_angle_deg: Option<f32>,
    #[serde(default)]
    pub approach_angle_deg: Option<f32>,
    #[serde(default)]
    pub segment_lengths_m: Vec<f32>,
    #[serde(default)]
    pub bend_cone_range_deg: Option<f32>,
    #[serde(default)]
    pub biomechanics: Option<CorridorBiomechanics>,
    #[serde(default)]
    pub stroke_drag: Option<f32>,
    #[serde(default)]
    pub stroke_follow_through: Option<f32>,
    #[serde(default)]
    pub anchor_landmark: Option<String>,
    #[serde(default)]
    pub grasp_archetype: Option<backlot_bridge::GraspArchetype>,
    #[serde(default)]
    pub contact_archetype: Option<ContactArchetype>,
    #[serde(default)]
    pub soft_tissue_profile: Option<String>,
    /// Optional per-socket safe radial dilation ratio (`max_safe_dilation = entry_radius_m * ratio`,
    /// defaults to `1.45` when omitted).
    #[serde(default)]
    pub max_stretch_ratio: Option<f32>,
    /// Optional explicit radial capture radius (meters) gating corridor capture vs. miss hysteresis.
    #[serde(default)]
    pub radial_capture_radius_m: Option<f32>,
    /// Optional explicit 6-DoF alignment mode (`position_only`, `align_normal`, `full_6_dof`).
    #[serde(default)]
    pub align_mode: Option<EffectorAlignMode>,
    /// Optional single-source prop model name (e.g. `"p_bottlemedicine01x"`).
    #[serde(default)]
    pub prop_model: Option<String>,
    /// Optional normalized axial grip station `[0.0, 1.0]` along the prop length (default `0.42`).
    #[serde(default)]
    pub grip_station_fraction: Option<f32>,
    /// Optional tip station distance (meters from prop base along principal axis).
    #[serde(default)]
    pub tip_station_m: Option<f32>,
    /// Optional prop bounding dimensions `[width_x, depth_y, length_z]` in meters (offline fallback).
    #[serde(default)]
    pub prop_dimensions_m: Option<[f32; 3]>,
    /// Optional prop local pivot offset `[x, y, z]` in meters relative to bounding center.
    #[serde(default)]
    pub prop_pivot_local_m: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactAnchorKind {
    ChestToChest,
    PelvisToPelvis,
    PelvisToThigh,
    BoneToBone,
    CorridorAlign,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactAnchorSpec {
    pub source_role: String,
    pub target_role: String,
    pub kind: ContactAnchorKind,
    #[serde(default)]
    pub source_bone: Option<String>,
    #[serde(default)]
    pub target_bone: Option<String>,
    /// Optional list of candidate corridor sockets/bones on `target_role` dynamically arbitrated
    /// per tick via `select_best_corridor(...)` (aim-weighted + rear-hemisphere rejection +
    /// hysteresis stickiness) when `kind == CorridorAlign`.
    #[serde(default)]
    pub candidate_target_bones: Vec<String>,
    #[serde(default)]
    pub offset_local: [f32; 3],
    #[serde(default)]
    pub max_cone_deg: Option<f32>,
    #[serde(default)]
    pub min_depth_m: Option<f32>,
    #[serde(default)]
    pub max_depth_m: Option<f32>,
}

impl ContactAnchorSpec {
    /// Collect all non-empty target socket/bone names (`target_bone` followed by unique entries
    /// from `candidate_target_bones`).
    pub fn resolved_target_candidates(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        if let Some(tb) = self.target_bone.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            out.push(tb);
        }
        for c in &self.candidate_target_bones {
            let trimmed = c.trim();
            if !trimmed.is_empty() && !out.contains(&trimmed) {
                out.push(trimmed);
            }
        }
        out
    }
}

/// Placement slot on a matched world/furniture anchor for a single role in `schema_version = 2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorSlotKind {
    /// Open flat ground staging (default when no furniture surface is used).
    #[default]
    OpenGround,
    /// Positioned directly on the anchor furniture surface (e.g., seated on chair/bench, lying on bed/table).
    OnSurface,
    /// Positioned on the clear floor adjacent to the anchor furniture facing inward (e.g., standing beside seated/lying partner).
    AdjacentFloor,
}

/// Per-role posture & anchor-slot specification (`[scenes.nodes.postures.<role>]`) enabling
/// asymmetric scenes (e.g. initiator `standing` on `adjacent_floor` + target `seated` on `on_surface`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RolePostureSpec {
    pub posture: PostureState,
    #[serde(default)]
    pub anchor_slot: AnchorSlotKind,
    /// Optional vertical fine-tune (meters) above/below the resolved anchor surface height.
    #[serde(default)]
    pub surface_offset_m: f32,
    /// Optional yaw override (degrees) relative to the anchor's outward front normal.
    #[serde(default)]
    pub facing_override_deg: Option<f32>,
}

/// High-level semantic contact intent (`schema_version = 2`, `[[scenes.nodes.contacts]]`) resolved
/// against the Actor Body Contract (`v0.12 SurfaceDesc -> .bmesh/.bsdf -> body_profile.toml -> [sockets]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SemanticContactKind {
    CorridorAlign,
    SurfaceWrap,
    Kiss,
    Grip,
    Tether,
}

/// Slim `schema_version = 2` semantic contact declaration replacing verbose per-scene socket/offset
/// duplication.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticContactSpec {
    pub source_role: String,
    pub target_role: String,
    pub kind: SemanticContactKind,
    pub source_socket: String,
    pub target_socket: String,
    #[serde(default)]
    pub candidate_targets: Vec<String>,
    #[serde(default)]
    pub max_cone_deg: Option<f32>,
    #[serde(default)]
    pub min_depth_m: Option<f32>,
    #[serde(default)]
    pub max_depth_m: Option<f32>,
}

impl SemanticContactSpec {
    /// Convert this high-level semantic contact into the unified [`ContactAnchorSpec`] consumed by
    /// the corridor, island-IK, and audit pipelines.
    pub fn to_contact_anchor(&self) -> ContactAnchorSpec {
        let kind = match self.kind {
            SemanticContactKind::CorridorAlign => ContactAnchorKind::CorridorAlign,
            SemanticContactKind::SurfaceWrap
            | SemanticContactKind::Kiss
            | SemanticContactKind::Grip
            | SemanticContactKind::Tether => ContactAnchorKind::BoneToBone,
        };
        ContactAnchorSpec {
            source_role: self.source_role.clone(),
            target_role: self.target_role.clone(),
            kind,
            source_bone: Some(self.source_socket.clone()),
            target_bone: Some(self.target_socket.clone()),
            candidate_target_bones: self.candidate_targets.clone(),
            offset_local: [0.0, 0.0, 0.0],
            max_cone_deg: self.max_cone_deg,
            min_depth_m: self.min_depth_m,
            max_depth_m: self.max_depth_m,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedHandsSpec {
    pub role: String,
    pub bone: String,
    pub offset_m: [f32; 3],
    pub other_role: String,
    pub other_bone: String,
    pub other_offset_m: [f32; 3],
    pub from_sec: f32,
    pub to_sec: f32,
    pub blend_sec: f32,
    pub max_correction_m: f32,
}

impl PairedHandsSpec {
    pub(crate) fn marker(&self, role: &str) -> Option<(usize, [f32; 3])> {
        let (bone, offset) = if role == self.role {
            (&self.bone, self.offset_m)
        } else if role == self.other_role {
            (&self.other_bone, self.other_offset_m)
        } else {
            return None;
        };
        let id = backlot_bridge::bones::bone_name_to_id(bone)?;
        let side = crate::rig_binding::ARMS.iter().position(|arm| arm[3] == id)?;
        Some((side, offset))
    }

    pub(crate) fn fits_duration(&self, duration: f32) -> bool {
        duration.is_finite()
            && self.blend_sec > 0.0
            && self.from_sec >= self.blend_sec
            && self.from_sec < self.to_sec
            && self.to_sec + self.blend_sec <= duration
    }

    pub(crate) fn valid(&self, node: &NodeSpec) -> bool {
        let [first, second] = node.clips.as_slice() else { return false };
        self.role != self.other_role
            && first.role != second.role
            && self.fits_duration(node.duration_sec * first.rate)
            && self.max_correction_m > 0.0
            && self.max_correction_m <= 0.35
            && node.clips.iter().all(|clip| {
                let Some((side, offset)) = self.marker(&clip.role) else { return false };
                let limb = [IkLimb::LeftHand, IkLimb::RightHand][side];
                glam::Vec3::from_array(offset).length() <= 0.25
                    && !node.ik_pins.iter().any(|p| p.source_role == clip.role && p.limb == limb)
                    && !node.effectors.iter().any(|e| {
                        e.source_role == clip.role
                            && crate::shared_fit::may_drive_arm(side, &e.source_bone)
                    })
            })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_hands: Option<PairedHandsSpec>,
    pub id: String,
    pub duration_sec: f32,
    #[serde(default)]
    pub looping: bool,
    #[serde(default)]
    pub posture_in: Option<PostureState>,
    #[serde(default)]
    pub posture_out: Option<PostureState>,
    /// Per-role postures & furniture anchor slots (`schema_version = 2`, `[scenes.nodes.postures.<role>]`).
    #[serde(default)]
    pub postures: BTreeMap<String, RolePostureSpec>,
    #[serde(default)]
    pub euphoria_stiffness: BTreeMap<String, f32>,
    #[serde(default)]
    pub contact_anchor: Option<ContactAnchorSpec>,
    /// Optional additional simultaneous contact anchors/corridors active on this node (e.g.
    /// dual-hand, mouth + pelvis, or 3+ actor scenes), evaluated alongside `contact_anchor`.
    #[serde(default)]
    pub contact_anchors: Vec<ContactAnchorSpec>,
    /// Slim `schema_version = 2` semantic contact intents (`[[scenes.nodes.contacts]]`) resolved
    /// through the Actor Body Contract alongside any legacy `contact_anchor` / `contact_anchors`.
    #[serde(default)]
    pub contacts: Vec<SemanticContactSpec>,
    #[serde(default)]
    pub contact_profile: Option<String>,
    #[serde(default)]
    pub contact_rules: Vec<ContactRuleSpec>,
    pub clips: Vec<ClipSpec>,
    #[serde(default)]
    pub ik_pins: Vec<IkPinSpec>,
    #[serde(default)]
    pub effectors: Vec<EffectorSpec>,
    #[serde(default)]
    pub windows: Vec<ActionWindowSpec>,
    #[serde(default)]
    pub keyframes: Vec<KeyframeSpec>,
    #[serde(default)]
    pub entry_match: EntryMatchMode,
    #[serde(default)]
    pub inertialize_half_life_sec: Option<f32>,
    #[serde(default)]
    pub intensity_rate_range: Option<[f32; 2]>,
    /// When `true`, blocks deep corridor penetration while allowing surface/foreplay contact
    /// and sets `INTERACT_FLAG_FOREPLAY_ONLY` for companion micro-solvers (C-ABI v0.12).
    #[serde(default)]
    pub foreplay_only: bool,
    /// When `true`, signals companion micro-solvers (`INTERACT_FLAG_OVERRIDE_MICRO`) that this
    /// node authors explicit keyframed micro-motion and procedural micro-solvers should yield.
    #[serde(default)]
    pub override_procedural_micro: bool,
}

impl NodeSpec {
    /// Resolve the active [`PostureState`] for `role`, preferring per-role `[postures.<role>]`
    /// (`schema_version = 2`) and falling back to legacy node-global `posture_in`.
    pub fn posture_for_role(&self, role: &str) -> Option<PostureState> {
        self.postures
            .get(role)
            .map(|p| p.posture)
            .or(self.posture_in)
    }

    /// Look up the full per-role [`RolePostureSpec`] (posture + anchor slot + surface offset).
    pub fn role_posture_spec(&self, role: &str) -> Option<&RolePostureSpec> {
        self.postures.get(role)
    }

    /// Effective primary posture for legacy node-level callers (prefers `posture_in`, then the
    /// first authored per-role posture).
    pub fn primary_posture(&self) -> PostureState {
        self.posture_in
            .or_else(|| self.postures.values().next().map(|p| p.posture))
            .unwrap_or(PostureState::Standing)
    }

    /// Iterate over every contact anchor on this node (`contact_anchor`, `contact_anchors`, and
    /// `schema_version = 2` semantic `contacts`).
    pub fn all_contact_anchors(&self) -> impl Iterator<Item = Cow<'_, ContactAnchorSpec>> {
        self.contact_anchor
            .iter()
            .chain(self.contact_anchors.iter())
            .map(Cow::Borrowed)
            .chain(self.contacts.iter().map(|c| Cow::Owned(c.to_contact_anchor())))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipSpec {
    pub role: String,
    #[serde(default)]
    pub anim_dict: String,
    #[serde(default)]
    pub anim_clip: String,
    pub bone_mask: String,
    #[serde(default = "default_blend_sec")]
    pub blend_in_sec: f32,
    #[serde(default = "default_blend_sec")]
    pub blend_out_sec: f32,
    #[serde(default = "default_rate")]
    pub rate: f32,
    #[serde(default)]
    pub bclip_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IkLimb {
    LeftHand,
    RightHand,
    LeftFoot,
    RightFoot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IkTargetKind {
    RoleBone,
    AnchorSurface,
    WorldGround,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IkPinSpec {
    pub source_role: String,
    pub limb: IkLimb,
    pub target_kind: IkTargetKind,
    #[serde(default)]
    pub target_role: Option<String>,
    #[serde(default)]
    pub target_bone: Option<String>,
    #[serde(default)]
    pub offset_local: [f32; 3],
    #[serde(default)]
    pub pole_hint_bone: Option<String>,
    #[serde(default)]
    pub weight_curve: Vec<[f32; 2]>,
}

/// 6-DoF bone or socket effector specification for multi-chain full-body IK.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectorSpec {
    pub source_role: String,
    pub source_bone: String,
    pub target_kind: IkTargetKind,
    #[serde(default)]
    pub target_role: Option<String>,
    #[serde(default)]
    pub target_bone: Option<String>,
    #[serde(default)]
    pub offset_local: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default)]
    pub align_mode: EffectorAlignMode,
    #[serde(default)]
    pub position_weight_curve: Vec<[f32; 2]>,
    #[serde(default)]
    pub orientation_weight_curve: Vec<[f32; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionWindowKind {
    Hit,
    Parry,
    BranchInput,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionWindowSpec {
    pub kind: ActionWindowKind,
    pub role: String,
    pub start_sec: f32,
    pub end_sec: f32,
    #[serde(default)]
    pub input_action: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyframeKind {
    AudioCue,
    PropAttach,
    VariationSwap,
    EuphoriaPulse,
    GarmentState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyframeSpec {
    pub time_sec: f32,
    pub kind: KeyframeKind,
    pub role: String,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
    #[serde(default)]
    pub garment_slot: Option<GarmentSlot>,
    #[serde(default)]
    pub garment_state: Option<GarmentState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionKind {
    MeterGte,
    MeterLte,
    HasTag,
    LacksTag,
    RelGte,
    RelLte,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionSpec {
    pub kind: ConditionKind,
    pub role: String,
    #[serde(default)]
    pub partner_role: Option<String>,
    #[serde(default)]
    pub meter: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub value: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeTrigger {
    OnComplete,
    OnInput,
    OnWindow,
    OnMeter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeSpec {
    pub from: String,
    pub to: String,
    pub trigger: EdgeTrigger,
    #[serde(default)]
    pub input_action: Option<String>,
    #[serde(default = "default_crossfade_sec")]
    pub crossfade_sec: f32,
    #[serde(default)]
    pub conditions: Vec<ConditionSpec>,
    #[serde(default)]
    pub entry_match: EntryMatchMode,
    #[serde(default)]
    pub inertialize_half_life_sec: Option<f32>,
}

/// Conditional partial override targeting a specific `<pack.id>:<scene_id>` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartialOverrideSpec {
    pub id: String,
    pub target_scene: String,
    pub target_node: String,
    #[serde(default = "default_priority")]
    pub priority: u8,
    #[serde(default)]
    pub conditions: Vec<ConditionSpec>,
    #[serde(default)]
    pub clip_replacements: Vec<ClipSpec>,
    #[serde(default)]
    pub audio_cues: Vec<KeyframeSpec>,
    #[serde(default)]
    pub facial_expression: Option<String>,
    #[serde(default)]
    pub camera_hint: Option<String>,
}

fn default_one_f32() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DistributionTargetKind {
    #[default]
    Actor,
    Anchor,
    Region,
}

/// Declarative SPID/KID-style entity tagging rule applied non-destructively at runtime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistributionRuleSpec {
    pub id: String,
    #[serde(default)]
    pub target_kind: DistributionTargetKind,
    #[serde(default)]
    pub match_archetypes: Vec<String>,
    #[serde(default)]
    pub match_flags: Vec<String>,
    #[serde(default)]
    pub match_wearables: Vec<String>,
    #[serde(default)]
    pub match_regions: Vec<String>,
    #[serde(default = "default_one_f32")]
    pub chance: f32,
    pub add_tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimLayerSlot {
    IdleFull,
    #[default]
    IdleUpper,
    Locomotion,
    Seated,
    VehiclePassenger,
    Custom,
}

/// Nested boolean condition tree for OAR-style conditional animation layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LayerConditionNode {
    And { children: Vec<LayerConditionNode> },
    Or { children: Vec<LayerConditionNode> },
    Not { child: Box<LayerConditionNode> },
    HasTag { tag: String },
    WearablePresent { wearable: String },
    FlagSet { flag: String },
    FlagClear { flag: String },
    MeterGte { meter: String, value: f32 },
    MeterLte { meter: String, value: f32 },
    WeatherIn { values: Vec<String> },
    WantedGte { level: u8 },
    WantedLte { level: u8 },
    BoloMatchGte { value: f32 },
    BoloMatchLte { value: f32 },
    TimeRange { start_sec: u32, end_sec: u32 },
}

/// Always-on conditional animation replacement rule (OAR-style), automatically yielding to active scenes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimLayerSpec {
    pub id: String,
    #[serde(default)]
    pub slot: AnimLayerSlot,
    #[serde(default = "default_priority")]
    pub priority: u8,
    pub bone_mask: String,
    #[serde(default)]
    pub anim_dict: String,
    #[serde(default)]
    pub anim_clip: String,
    #[serde(default)]
    pub bclip_path: Option<String>,
    #[serde(default = "default_blend_sec")]
    pub blend_in_sec: f32,
    #[serde(default = "default_blend_sec")]
    pub blend_out_sec: f32,
    #[serde(default = "default_rate")]
    pub rate: f32,
    pub condition: LayerConditionNode,
}

/// Validate an explicit `intensity_rate_range = [lo, hi]` pair.
/// Rejects non-finite values, `lo < 0.1`, `hi > 4.0`, or `lo > hi`.
pub fn validate_intensity_rate_range(
    range: [f32; 2],
    field: impl Into<String>,
) -> Result<(), ManifestParseError> {
    let [lo, hi] = range;
    let reason = if !lo.is_finite() || !hi.is_finite() {
        Some("values must be finite")
    } else if lo < MIN_INTENSITY_RATE {
        Some("min rate must be >= 0.1")
    } else if hi > MAX_INTENSITY_RATE {
        Some("max rate must be <= 4.0")
    } else if lo > hi {
        Some("min rate must be <= max rate")
    } else {
        None
    };
    if let Some(reason) = reason {
        return Err(ManifestParseError::InvalidIntensityRateRange {
            field: field.into(),
            lo,
            hi,
            reason,
        });
    }
    Ok(())
}

pub(crate) const SHARED_ORIGIN_MASK: &str = "shared_origin_full_body";

impl SceneSpec {
    pub(crate) fn shared_origin(&self) -> bool {
        self.tags.iter().any(|tag| tag == "shared_origin")
    }

    pub(crate) fn valid_shared_origin_pair(&self) -> bool {
        let [first, second] = self.roles.as_slice() else {
            return false;
        };
        first.slot != second.slot
            && self.roles.iter().all(|r| r.required && !r.slot.trim().is_empty())
            && !self.approach.pair_align_facing
            && self.approach.capture_radius_m.is_none_or(|v| (0.25..=2.0).contains(&v))
            && self.approach.warp_duration_sec.is_none_or(|v| (0.05..=1.0).contains(&v))
            && self.allowed_anchors == ["open_ground"]
            && self.edges.is_empty()
            && self.nodes.len() == 1
            && self.nodes.iter().all(|node| {
                !node.looping
                    && node.duration_sec.is_finite()
                    && node.duration_sec > 0.0
                    && node.postures.len() == 2
                    && self.roles.iter().all(|r| node.postures.contains_key(&r.slot))
                    && node.postures.values().all(|p| {
                    p.anchor_slot == AnchorSlotKind::OpenGround
                        && p.surface_offset_m == 0.0
                        && p.facing_override_deg.is_none()
                }) && node.clips.len() == 2
                    && node.clips[0].rate.is_finite()
                    && node.clips[0].rate > 0.0
                    && node.clips[0].rate == node.clips[1].rate
                    && node.paired_hands.as_ref().is_none_or(|hands| hands.valid(node))
                    && self.roles.iter().all(|role| {
                        node.clips.iter().any(|c| {
                            c.role == role.slot
                                && c.bone_mask == SHARED_ORIGIN_MASK
                                && c.bclip_path.as_ref().is_some_and(|path| {
                                    path.ends_with(".bclip") && !path.contains(':')
                                })
                                && c.anim_dict.is_empty()
                                && c.anim_clip.is_empty()
                        })
                    })
            })
    }
}

impl PackManifest {
    /// Validate manifest-level invariants (schema version and `intensity_rate_range` bounds on all
    /// scenes and nodes).
    pub fn validate(&self) -> Result<(), ManifestParseError> {
        if self.schema_version != 1 && self.schema_version != 2 {
            return Err(ManifestParseError::UnsupportedSchemaVersion(
                self.schema_version,
            ));
        }
        // A standalone layer or replacement cannot opt a scene into position references.
        for layer in &self.anim_layers {
            if layer.bone_mask == SHARED_ORIGIN_MASK {
                return Err(ManifestParseError::InvalidSharedOrigin(layer.id.clone()));
            }
        }
        for ov in &self.overrides {
            if ov.clip_replacements.iter().any(|c| c.bone_mask == SHARED_ORIGIN_MASK) {
                return Err(ManifestParseError::InvalidSharedOrigin(ov.target_scene.clone()));
            }
        }
        for (s_idx, scene) in self.scenes.iter().enumerate() {
            let valid = if scene.shared_origin() {
                scene.valid_shared_origin_pair()
                    && self.bone_masks.get(SHARED_ORIGIN_MASK).is_some_and(|mask| {
                        mask.mode == BoneMaskMode::Override
                            && mask.include_children
                            && mask.bones == ["SKEL_ROOT"]
                    })
            } else {
                !scene.nodes.iter().flat_map(|n| &n.clips).any(|c| {
                    c.bone_mask == SHARED_ORIGIN_MASK
                })
            };
            if scene.nodes.iter().any(|n| n.paired_hands.is_some())
                && (!valid || self.schema_version != 2 || !scene.shared_origin())
            {
                return Err(ManifestParseError::InvalidPairedHands(scene.id.clone()));
            }
            if !valid {
                return Err(ManifestParseError::InvalidSharedOrigin(scene.id.clone()));
            }
            if let Some(range) = scene.intensity_rate_range {
                validate_intensity_rate_range(
                    range,
                    format!("scenes[{s_idx}].intensity_rate_range"),
                )?;
            }
            for (n_idx, node) in scene.nodes.iter().enumerate() {
                if let Some(range) = node.intensity_rate_range {
                    validate_intensity_rate_range(
                        range,
                        format!("scenes[{s_idx}].nodes[{n_idx}].intensity_rate_range"),
                    )?;
                }
            }
        }
        Ok(())
    }
}

pub fn parse_manifest_toml(input: &str) -> Result<PackManifest, ManifestParseError> {
    let manifest: PackManifest = toml::from_str(input)?;
    manifest.validate()?;
    // The ordinary serde defaults for omitted anchors would otherwise make an implicit
    // ground slot indistinguishable from an explicitly authored reference frame.
    if manifest.scenes.iter().any(SceneSpec::shared_origin) {
        let raw: toml::Value = toml::from_str(input)?;
        for (i, scene) in manifest.scenes.iter().enumerate().filter(|(_, s)| s.shared_origin()) {
            let table = &raw["scenes"][i];
            if table.get("allowed_anchors").is_none()
                || scene.nodes.iter().enumerate().any(|(j, node)| {
                    node.postures.keys().any(|slot| {
                        table["nodes"][j]["postures"][slot.as_str()].get("anchor_slot").is_none()
                    })
                })
            {
                return Err(ManifestParseError::InvalidSharedOrigin(scene.id.clone()));
            }
        }
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pack_assets_and_scene_trigger_specs() {
        let toml = r#"
schema_version = 1

[pack]
id = "acme.stage6-demo"
name = "Stage 6 Demo"
version = "1.0.0"

[assets]
anim_dicts = ["acme@demo@dict1"]
clips_dir = "clips"
audio_banks = ["sfx_bank"]
props = ["prop_chair_01"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "demo_prompt"
display_name = "Demo Prompt"
entry_node = "n1"

[scenes.trigger]
mode = "l2_prompt"
prompt_label = "Interact"
input_hint = "INPUT_CONTEXT"
radial_category = "social"
max_distance_m = 3.2
require_idle = false
cooldown_sec = 2.5

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@demo@dict1"
  anim_clip = "clip_a"
  bone_mask = "full"
"#;
        let parsed = parse_manifest_toml(toml).unwrap();
        assert_eq!(parsed.assets.anim_dicts, vec!["acme@demo@dict1"]);
        assert_eq!(parsed.assets.clips_dir.as_deref(), Some("clips"));
        assert_eq!(parsed.assets.audio_banks, vec!["sfx_bank"]);
        assert_eq!(parsed.assets.props, vec!["prop_chair_01"]);

        let trig = parsed.scenes[0].trigger.as_ref().unwrap();
        assert_eq!(trig.mode, TriggerMode::L2Prompt);
        assert_eq!(trig.prompt_label.as_deref(), Some("Interact"));
        assert_eq!(trig.input_hint.as_deref(), Some("INPUT_CONTEXT"));
        assert_eq!(trig.radial_category.as_deref(), Some("social"));
        assert!((trig.max_distance_m - 3.2).abs() < 1e-6);
        assert!(!trig.require_idle);
        assert!((trig.cooldown_sec - 2.5).abs() < 1e-6);
    }

    #[test]
    fn templates_remain_valid_with_new_manifest_fields() {
        let anim_pack = include_str!("../../../templates/sample-anim-pack/manifest.toml");
        let ov_pack = include_str!("../../../templates/sample-override-pack/manifest.toml");
        let p1 = parse_manifest_toml(anim_pack).unwrap();
        let p2 = parse_manifest_toml(ov_pack).unwrap();
        assert!(p1.assets.anim_dicts.is_empty());
        assert!(p1.scenes.iter().all(|s| s.trigger.is_none()));
        assert!(p2.assets.anim_dicts.is_empty());
    }

    #[test]
    fn parses_and_validates_scene_and_node_intensity_rate_range() {
        let valid_toml = r#"
schema_version = 1

[pack]
id = "acme.rate-range"
name = "Rate Range Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "bpm_dance"
display_name = "BPM Dance"
entry_node = "intro"
intensity_rate_range = [1.0, 1.0]

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "intro"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@dance"
  anim_clip = "intro"
  bone_mask = "full"

[[scenes.nodes]]
id = "frenzy"
duration_sec = 1.0
intensity_rate_range = [0.8, 1.8]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@dance"
  anim_clip = "frenzy"
  bone_mask = "full"
"#;
        let parsed = parse_manifest_toml(valid_toml).expect("valid intensity_rate_range must parse");
        assert_eq!(parsed.scenes[0].intensity_rate_range, Some([1.0, 1.0]));
        assert_eq!(parsed.scenes[0].nodes[0].intensity_rate_range, None);
        assert_eq!(
            parsed.scenes[0].nodes[1].intensity_rate_range,
            Some([0.8, 1.8])
        );

        // Real Floss showcase pack locks intensity_rate_range to [1.0, 1.0].
        let floss_toml = include_str!(
            "../../../showcase/phase1-pocs/floss-emote/packs/backlot.poc.floss/manifest.toml"
        );
        let floss = parse_manifest_toml(floss_toml).expect("floss manifest must parse cleanly");
        assert_eq!(
            floss.scenes[0].intensity_rate_range,
            Some([1.0, 1.0]),
            "floss_dance scene must lock playback speed to [1.0, 1.0]"
        );

        // Invalid scene-level & node-level ranges must be rejected cleanly by manifest validation.
        let cases = [
            ("[1.5, 0.8]", "min rate must be <= max rate"),
            ("[0.0, 1.0]", "min rate must be >= 0.1"),
            ("[0.5, 4.5]", "max rate must be <= 4.0"),
            ("[nan, 1.0]", "values must be finite"),
            ("[1.0, inf]", "values must be finite"),
        ];
        for (range_lit, expected_reason) in cases {
            let bad_scene = format!(
                r#"
schema_version = 1
[pack]
id = "acme.bad-scene"
name = "Bad Scene"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "s"
display_name = "S"
entry_node = "n"
intensity_rate_range = {range_lit}
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a"
  anim_clip = "c"
  bone_mask = "full"
"#
            );
            let err = parse_manifest_toml(&bad_scene)
                .expect_err(&format!("scene intensity_rate_range = {range_lit} must fail"));
            assert!(
                matches!(
                    err,
                    ManifestParseError::InvalidIntensityRateRange { ref field, reason, .. }
                        if field == "scenes[0].intensity_rate_range" && reason == expected_reason
                ),
                "unexpected error for scene {range_lit}: {err}"
            );

            let bad_node = format!(
                r#"
schema_version = 1
[pack]
id = "acme.bad-node"
name = "Bad Node"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "s"
display_name = "S"
entry_node = "n"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n"
duration_sec = 1.0
intensity_rate_range = {range_lit}
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a"
  anim_clip = "c"
  bone_mask = "full"
"#
            );
            let err = parse_manifest_toml(&bad_node)
                .expect_err(&format!("node intensity_rate_range = {range_lit} must fail"));
            assert!(
                matches!(
                    err,
                    ManifestParseError::InvalidIntensityRateRange { ref field, reason, .. }
                        if field == "scenes[0].nodes[0].intensity_rate_range" && reason == expected_reason
                ),
                "unexpected error for node {range_lit}: {err}"
            );
        }

        // Programmatic NaN mutation caught by `PackManifest::validate()`.
        let mut mutated = parsed;
        mutated.scenes[0].intensity_rate_range = Some([f32::NAN, 1.0]);
        assert!(matches!(
            mutated.validate(),
            Err(ManifestParseError::InvalidIntensityRateRange { .. })
        ));
    }

    #[test]
    fn parses_corridor_socket_approach_segments_bend_cone_range_and_waypoint_smoothing() {
        let toml = r#"
schema_version = 1

[pack]
id = "acme.corridor-v2"
name = "Corridor V2 Socket Fields"
version = "1.0.0"

[sockets.corridor_a]
parent_bone = "SKEL_Pelvis"
kind = "corridor"
entry_radius_m = 0.04
max_depth_m = 0.20
hold_aim_angle_deg = 36.0
approach_angle_deg = 105.0
segment_lengths_m = [0.06, 0.06, 0.06]
bend_cone_range_deg = 18.0

  [[sockets.corridor_a.depth_waypoints]]
  depth_m = 0.10
  offset_local = [0.0, 0.0, 0.02]
  radius_m = 0.032
  corner_smoothing = 1.35
"#;
        let parsed = parse_manifest_toml(toml).expect("extended socket fields must parse");
        let sock = parsed.sockets.get("corridor_a").expect("socket present");
        assert_eq!(sock.approach_angle_deg, Some(105.0));
        assert_eq!(sock.segment_lengths_m, vec![0.06, 0.06, 0.06]);
        assert_eq!(sock.bend_cone_range_deg, Some(18.0));
        assert_eq!(sock.depth_waypoints.len(), 1);
        assert_eq!(sock.depth_waypoints[0].corner_smoothing, Some(1.35));
        assert!(!sock.depth_waypoints[0].pre_resolved_corridor_local);
        assert_eq!(sock.anchor_landmark, None);
        assert_eq!(sock.grasp_archetype, None);
    }

    #[test]
    fn parses_socket_anchor_landmark_and_grasp_archetype() {
        let toml = r#"
schema_version = 1

[pack]
id = "acme.grasp-landmark"
name = "Grasp & Landmark Fields"
version = "1.0.0"

[sockets.mouth_corridor]
parent_bone = "SKEL_Head"
kind = "corridor"
anchor_landmark = "face.mouth_center"
entry_radius_m = 0.036
max_depth_m = 0.11

[sockets.hand_flask]
parent_bone = "SKEL_R_Hand"
kind = "point"
anchor_landmark = "hand.prop_socket_r"
grasp_archetype = "cylinder_wrap"
"#;
        let parsed = parse_manifest_toml(toml).expect("anchor_landmark & grasp_archetype must parse");
        let mouth = parsed.sockets.get("mouth_corridor").expect("mouth socket");
        assert_eq!(mouth.anchor_landmark.as_deref(), Some("face.mouth_center"));
        assert_eq!(mouth.grasp_archetype, None);

        let hand = parsed.sockets.get("hand_flask").expect("hand socket");
        assert_eq!(hand.anchor_landmark.as_deref(), Some("hand.prop_socket_r"));
        assert_eq!(
            hand.grasp_archetype,
            Some(backlot_bridge::GraspArchetype::CylinderWrap)
        );
    }
}
