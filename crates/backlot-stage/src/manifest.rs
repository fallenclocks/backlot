use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ManifestParseError {
    #[error("failed to parse manifest.toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unsupported schema_version {0} (expected 1)")]
    UnsupportedSchemaVersion(u32),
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
    pub bone_masks: BTreeMap<String, BoneMaskSpec>,
    #[serde(default)]
    pub scenes: Vec<SceneSpec>,
    #[serde(default)]
    pub overrides: Vec<PartialOverrideSpec>,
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
}

impl Default for ApproachSpec {
    fn default() -> Self {
        Self {
            capture_radius_m: None,
            move_speed: ApproachSpeed::Walk,
            timeout_sec: default_approach_timeout_sec(),
            max_slope_deg: default_max_slope_deg(),
            clearance_radius_m: default_clearance_radius_m(),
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneSpec {
    pub id: String,
    pub display_name: String,
    pub entry_node: String,
    #[serde(default = "default_priority")]
    pub priority: u8,
    #[serde(default)]
    pub visibility_tags: Vec<String>,
    #[serde(default)]
    pub wanted_escalation: WantedEscalation,
    #[serde(default = "default_anchors")]
    pub allowed_anchors: Vec<String>,
    #[serde(default)]
    pub camera_hint: Option<String>,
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
    pub clips: Vec<ClipSpec>,
    #[serde(default)]
    pub ik_pins: Vec<IkPinSpec>,
    #[serde(default)]
    pub windows: Vec<ActionWindowSpec>,
    #[serde(default)]
    pub keyframes: Vec<KeyframeSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipSpec {
    pub role: String,
    pub anim_dict: String,
    pub anim_clip: String,
    pub bone_mask: String,
    #[serde(default = "default_blend_sec")]
    pub blend_in_sec: f32,
    #[serde(default = "default_blend_sec")]
    pub blend_out_sec: f32,
    #[serde(default = "default_rate")]
    pub rate: f32,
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyframeSpec {
    pub time_sec: f32,
    pub kind: KeyframeKind,
    pub role: String,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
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
    #[serde(default = "default_crossfade_sec")]
    pub crossfade_sec: f32,
    #[serde(default)]
    pub conditions: Vec<ConditionSpec>,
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

pub fn parse_manifest_toml(input: &str) -> Result<PackManifest, ManifestParseError> {
    let manifest: PackManifest = toml::from_str(input)?;
    if manifest.schema_version != 1 {
        return Err(ManifestParseError::UnsupportedSchemaVersion(
            manifest.schema_version,
        ));
    }
    Ok(manifest)
}
