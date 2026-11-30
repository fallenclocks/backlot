use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    contact_driver::ContactDriverSpec,
    garment::{GarmentRuleSpec, GarmentSlot, GarmentState},
    ik::EffectorAlignMode,
    pose_match::EntryMatchMode,
    spring_bones::SpringBoneSpec,
};

#[derive(Debug, Error)]
pub enum ManifestParseError {
    #[error("failed to parse manifest.toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unsupported schema_version {0} (expected 1)")]
    UnsupportedSchemaVersion(u32),
    #[error("invalid manifest include `{path}`: {reason}")]
    InvalidInclude { path: String, reason: String },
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
    pub include: Vec<String>,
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
    pub effects: BTreeMap<String, EffectBundleSpec>,
    #[serde(default)]
    pub actions: BTreeMap<String, ActionSpec>,
    #[serde(default)]
    pub sequences: Vec<SequenceSpec>,
    #[serde(default)]
    pub patches: Vec<ManifestPatchSpec>,
    #[serde(default)]
    pub anchor_models: Vec<AnchorModelSpec>,
}

/// Declarative stat-modifier entry bundled inside `[effects.<id>]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectStatModSpec {
    pub stat: String,
    #[serde(default = "default_mul_op")]
    pub op: String,
    pub value: f32,
}

fn default_mul_op() -> String {
    "mul".into()
}

/// Declarative meter-delta entry bundled inside `[effects.<id>]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectMeterDeltaSpec {
    pub meter: String,
    pub delta: f32,
}

/// GAS-style declarative effect bundle combining dotted `Status.*` tags, stat modifiers,
/// meter deltas, and optional screen FX under one TTL & stacking rule.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectBundleSpec {
    #[serde(default)]
    pub status_tags: Vec<String>,
    #[serde(default)]
    pub stat_modifiers: Vec<EffectStatModSpec>,
    #[serde(default)]
    pub meter_deltas: Vec<EffectMeterDeltaSpec>,
    #[serde(default)]
    pub screen_fx: Option<String>,
    #[serde(default)]
    pub ttl_sec: Option<f64>,
    #[serde(default)]
    pub stack_mode: Option<String>,
}

/// Partial manifest fragment loaded via `include = ["generated.scenes.toml", ...]`,
/// protecting hand-authored `manifest.toml` gameplay logic from Blender re-export overwrites.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFragment {
    #[serde(default)]
    pub include: Vec<String>,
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
    pub effects: BTreeMap<String, EffectBundleSpec>,
    #[serde(default)]
    pub actions: BTreeMap<String, ActionSpec>,
    #[serde(default)]
    pub sequences: Vec<SequenceSpec>,
    #[serde(default)]
    pub patches: Vec<ManifestPatchSpec>,
    #[serde(default)]
    pub anchor_models: Vec<AnchorModelSpec>,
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

/// Named mesh/bone socket declared in `[sockets.<name>]` for anatomical or prop contact targeting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    pub min_depth_m: Option<f32>,
    #[serde(default)]
    pub max_depth_m: Option<f32>,
    #[serde(default)]
    pub curve_bend_deg: Option<[f32; 2]>,
    /// Optional multi-waypoint centerline spline in corridor-local coordinates (`Corridor v2`).
    #[serde(default)]
    pub waypoints_local: Vec<[f32; 3]>,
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
    #[serde(default)]
    pub offset_local: [f32; 3],
    #[serde(default)]
    pub max_cone_deg: Option<f32>,
    #[serde(default)]
    pub min_depth_m: Option<f32>,
    #[serde(default)]
    pub max_depth_m: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeSpec {
    pub id: String,
    pub duration_sec: f32,
    #[serde(default)]
    pub looping: bool,
    #[serde(default)]
    pub posture_in: Option<PostureState>,
    #[serde(default)]
    pub posture_out: Option<PostureState>,
    #[serde(default)]
    pub euphoria_stiffness: BTreeMap<String, f32>,
    #[serde(default)]
    pub contact_anchor: Option<ContactAnchorSpec>,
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
    pub tags: Vec<String>,
    #[serde(default)]
    pub actions: BTreeMap<String, ActionSpec>,
    #[serde(default)]
    pub auto_transitions: Vec<AutoTransitionSpec>,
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
    /// Optional reverse-edge injection target (`"<pack_id>:<scene_id>"`), injecting this edge
    /// into another pack's scene graph without editing that pack.
    #[serde(default)]
    pub origin: Option<String>,
    /// Soft cross-pack reference: silently skipped if `origin` scene is not installed.
    #[serde(default)]
    pub soft: bool,
}

/// 3-role semantic action annotation (`actor` / `target` / `performer` + extensible `meta`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionSpec {
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub performer: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub meta: BTreeMap<String, String>,
}

/// Timed/weighted automatic node transition (can be stalled via `stall_scene_transition`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoTransitionSpec {
    pub to_node: String,
    #[serde(default)]
    pub after_sec: f32,
    #[serde(default)]
    pub condition_tag: Option<String>,
    #[serde(default = "default_one_f32")]
    pub weight: f32,
}

/// Single step inside a multi-node [`SequenceSpec`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceStepSpec {
    pub node_id: String,
    #[serde(default)]
    pub duration_sec: Option<f32>,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Reusable choreographed node sequence (`[[sequences]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceSpec {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub target_scene: Option<String>,
    pub steps: Vec<SequenceStepSpec>,
}

/// Generic non-destructive cross-pack scene/node patch (`[[patches]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestPatchSpec {
    pub target_scene: String,
    #[serde(default)]
    pub target_node: Option<String>,
    #[serde(default)]
    pub add_tags: Vec<String>,
    #[serde(default)]
    pub remove_tags: Vec<String>,
    #[serde(default)]
    pub add_edges: Vec<EdgeSpec>,
    #[serde(default)]
    pub add_actions: BTreeMap<String, ActionSpec>,
    #[serde(default = "default_true")]
    pub soft: bool,
}

/// Individual seating/alignment slot on a multi-slot furniture model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorSlotSpec {
    pub slot_id: String,
    #[serde(default)]
    pub offset_xyz: [f32; 3],
    #[serde(default)]
    pub yaw_deg: f32,
    #[serde(default)]
    pub allowed_postures: Vec<PostureState>,
}

/// Multi-slot dotted-tag furniture / prop anchor definition (`[[anchor_models]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorModelSpec {
    pub id: String,
    #[serde(default)]
    pub model_hashes: Vec<u64>,
    #[serde(default)]
    pub model_names: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub slots: Vec<AnchorSlotSpec>,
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

pub fn parse_manifest_toml(input: &str) -> Result<PackManifest, ManifestParseError> {
    let manifest: PackManifest = toml::from_str(input)?;
    if manifest.schema_version != 1 {
        return Err(ManifestParseError::UnsupportedSchemaVersion(
            manifest.schema_version,
        ));
    }
    Ok(manifest)
}

const MAX_INCLUDE_DEPTH: usize = 4;

fn validate_safe_rel_include(rel: &str) -> Result<PathBuf, ManifestParseError> {
    let p = Path::new(rel);
    if rel.trim().is_empty() || p.is_absolute() {
        return Err(ManifestParseError::InvalidInclude {
            path: rel.to_string(),
            reason: "include path must be a non-empty relative path".into(),
        });
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            _ => {
                return Err(ManifestParseError::InvalidInclude {
                    path: rel.to_string(),
                    reason: "parent traversal (`..`) and root prefixes are disallowed".into(),
                });
            }
        }
    }
    Ok(p.to_path_buf())
}

fn merge_fragment_into(manifest: &mut PackManifest, frag: ManifestFragment) {
    // Included fragments provide base/generated items; primary manifest entries take precedence on map keys.
    for (k, v) in frag.bone_masks {
        manifest.bone_masks.entry(k).or_insert(v);
    }
    for (k, v) in frag.sockets {
        manifest.sockets.entry(k).or_insert(v);
    }
    for (k, v) in frag.contact_profiles {
        manifest.contact_profiles.entry(k).or_insert(v);
    }
    for (k, v) in frag.garment_states {
        manifest.garment_states.entry(k).or_insert(v);
    }
    for (k, v) in frag.effects {
        manifest.effects.entry(k).or_insert(v);
    }
    for (k, v) in frag.actions {
        manifest.actions.entry(k).or_insert(v);
    }
    manifest.scenes.extend(frag.scenes);
    manifest.overrides.extend(frag.overrides);
    manifest.distributions.extend(frag.distributions);
    manifest.anim_layers.extend(frag.anim_layers);
    manifest.contact_drivers.extend(frag.contact_drivers);
    manifest.spring_bones.extend(frag.spring_bones);
    manifest.sequences.extend(frag.sequences);
    manifest.patches.extend(frag.patches);
    manifest.anchor_models.extend(frag.anchor_models);
}

fn resolve_includes_rec(
    base_dir: &Path,
    includes: &[String],
    depth: usize,
    visited: &mut BTreeSet<PathBuf>,
    manifest: &mut PackManifest,
) -> Result<(), ManifestParseError> {
    if depth > MAX_INCLUDE_DEPTH {
        return Err(ManifestParseError::InvalidInclude {
            path: includes.first().cloned().unwrap_or_default(),
            reason: format!("exceeded maximum include depth ({MAX_INCLUDE_DEPTH})"),
        });
    }
    for rel in includes {
        let rel_path = validate_safe_rel_include(rel)?;
        let full = base_dir.join(&rel_path);
        let canon = std::fs::canonicalize(&full).map_err(|e| ManifestParseError::InvalidInclude {
            path: rel.clone(),
            reason: format!("failed to locate include file: {e}"),
        })?;
        if !visited.insert(canon.clone()) {
            return Err(ManifestParseError::InvalidInclude {
                path: rel.clone(),
                reason: "circular include detected".into(),
            });
        }
        let text = std::fs::read_to_string(&canon).map_err(|e| ManifestParseError::InvalidInclude {
            path: rel.clone(),
            reason: format!("failed to read include file: {e}"),
        })?;
        let frag: ManifestFragment = toml::from_str(&text)?;
        let nested = frag.include.clone();
        let nested_base = canon.parent().unwrap_or(base_dir);
        merge_fragment_into(manifest, frag);
        if !nested.is_empty() {
            resolve_includes_rec(nested_base, &nested, depth + 1, visited, manifest)?;
        }
    }
    Ok(())
}

/// Parse a `manifest.toml` from `input` and resolve any relative `include = [...]` fragments
/// anchored at `manifest_path`'s parent directory.
pub fn parse_manifest_toml_with_base_dir(
    input: &str,
    base_dir: &Path,
) -> Result<PackManifest, ManifestParseError> {
    let mut manifest = parse_manifest_toml(input)?;
    if !manifest.include.is_empty() {
        let includes = manifest.include.clone();
        let mut visited = BTreeSet::new();
        resolve_includes_rec(base_dir, &includes, 1, &mut visited, &mut manifest)?;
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
}
