mod release;
mod trace;
#[cfg(test)]
mod contact_matrix;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
};

use backlot_bridge::{
    bones::{
        PH_L_HAND, PH_R_HAND, SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND,
        SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_FOOT, SKEL_R_FOREARM,
        SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE3,
    },
    resolve_bone_id, BodyBuild, EntityHandle, GameBridge, LimbSlot, MockBridge, SceneCommand,
    SkeletonMetrics, StampedCommand, TickId, TransformPod, WorldSnapshot,
};
mod motion;
pub use motion::{MotionCheck, MotionExcess, MotionExpectations};

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    bclip::{retarget_tpose_overrides_to_default_biped, BclipFlags, BclipLibrary},
    body_proxy::{
        apply_contact_rules_to_expected, capsule_vs_capsule, capsule_vs_ellipsoid,
        check_actor_pair_penetrations, ground_penetration_mm, limb_part_names,
        resolve_node_contact_rules, target_bone_or_socket_to_proxy_parts, ActorBodyVolume,
        ExpectedContact, PenetrationSample,
    },
    grasp::{
        build_prop_geometry_for_socket, compute_palm_seated_prop_pose_with_station,
        resolve_ph_pos_in_hand, resolve_ph_rot_in_hand, synthesize_grasp_with_station,
        GraspRequest,
    },
    ik::{EffectorAlignMode, EffectorTarget},
    manifest::{
        ActionWindowKind, ContactAnchorKind, IkLimb, IkTargetKind, KeyframeKind, NodeSpec,
        PackManifest, PostureState, SceneSpec,
    },
    pose_eval::{
        evaluate_pose_layer_stack_into, retarget_pre_expr_ik_overrides_to_default_biped,
        ActorRigPose, EvaluatedIkPin, FacialArbitrationState, PoseEvalScratch,
        PoseLayerStackInput, PoseOverrideLayer,
    },
    runner::{ActiveWindow, ScenePhase, SceneRunner},
    snapshot::{ManifestManager, ManifestSnapshot},
    subtle_contact::HandSide,
    ActorContextView, CoreMeter, RelMetric, WillingnessResult,
};

/// High-level scene archetype used to configure audit contact allowlists & approach spacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditSceneProfile {
    #[default]
    Auto,
    Standoff,
    Strike,
    Grapple,
    Hug,
    Seated,
    Prone,
}

/// Matrix coverage preset for multi-build body/height stress testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditMatrixMode {
    /// 7 canonical extreme height/build combinations.
    #[default]
    Fast,
    /// Full 5x5 = 25 Cartesian combinations across all canonical builds.
    Full,
}

/// Biomechanical & collision pass/fail thresholds for scene auditing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuditBudgets {
    pub max_unexpected_penetration_mm: f32,
    pub max_expected_contact_squish_mm: f32,
    pub max_hovering_pin_gap_mm: f32,
    pub max_foot_ground_penetration_mm: f32,
    pub max_ik_error_mm: f32,
    pub max_angular_velocity_deg_s: f32,
    pub max_loop_seam_deg: f32,
    pub max_loop_seam_mm: f32,
    pub max_foot_skate_mm_s: f32,
    pub min_elbow_flex_deg: f32,
    pub max_elbow_flex_deg: f32,
    pub min_knee_flex_deg: f32,
    pub max_knee_flex_cap_deg: f32,
    pub max_shoulder_angle_deg: f32,
    pub max_spine_bend_deg: f32,
    pub allow_pole_flips: bool,
}

impl Default for AuditBudgets {
    fn default() -> Self {
        Self {
            max_unexpected_penetration_mm: 15.0,
            max_expected_contact_squish_mm: 45.0,
            max_hovering_pin_gap_mm: 65.0,
            max_foot_ground_penetration_mm: 5.0,
            max_ik_error_mm: 35.0,
            max_angular_velocity_deg_s: 720.0,
            max_loop_seam_deg: 20.0,
            max_loop_seam_mm: 25.0,
            max_foot_skate_mm_s: 85.0,
            min_elbow_flex_deg: 0.0,
            max_elbow_flex_deg: 155.0,
            min_knee_flex_deg: 0.0,
            max_knee_flex_cap_deg: 145.0,
            max_shoulder_angle_deg: 175.0,
            max_spine_bend_deg: 95.0,
            allow_pole_flips: false,
        }
    }
}

/// Canonical skeleton build preset participating in the audit stress matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildPreset {
    pub label: String,
    pub build: BodyBuild,
    pub skeleton: SkeletonMetrics,
}

/// Return the 5 canonical body/height presets (`5'0" Skinny`, `5'10" Average`, `6'2" Muscular`,
/// `5'11" Heavy`, `6'5" Average`) used by `AuditMatrixMode`.
pub fn canonical_audit_builds() -> [BuildPreset; 5] {
    [
        BuildPreset {
            label: "5'0\" Skinny".to_string(),
            build: BodyBuild::Skinny,
            skeleton: SkeletonMetrics::preset_5ft0().with_body_build(BodyBuild::Skinny),
        },
        BuildPreset {
            label: "5'10\" Average".to_string(),
            build: BodyBuild::Average,
            skeleton: SkeletonMetrics::preset_average(),
        },
        BuildPreset {
            label: "6'2\" Muscular".to_string(),
            build: BodyBuild::Muscular,
            skeleton: SkeletonMetrics::preset_muscular(),
        },
        BuildPreset {
            label: "5'11\" Heavy".to_string(),
            build: BodyBuild::Heavy,
            skeleton: SkeletonMetrics::preset_heavy(),
        },
        BuildPreset {
            label: "6'5\" Average".to_string(),
            build: BodyBuild::Average,
            skeleton: SkeletonMetrics::preset_6ft5(),
        },
    ]
}

/// Return `(initiator_index, target_index)` pairs into [`canonical_audit_builds`] for `mode`.
///
/// - `Fast` = 7 extreme height/build combinations.
/// - `Full` = all 25 Cartesian pairs.
pub fn build_matrix_pairs(mode: AuditMatrixMode) -> Vec<(usize, usize)> {
    match mode {
        AuditMatrixMode::Fast => vec![
            (4, 0), // 6'5" Average -> 5'0" Skinny
            (0, 4), // 5'0" Skinny -> 6'5" Average
            (2, 0), // 6'2" Muscular -> 5'0" Skinny
            (3, 0), // 5'11" Heavy -> 5'0" Skinny
            (0, 3), // 5'0" Skinny -> 5'11" Heavy
            (3, 3), // 5'11" Heavy -> 5'11" Heavy
            (1, 1), // 5'10" Average -> 5'10" Average
        ],
        AuditMatrixMode::Full => {
            let mut pairs = Vec::with_capacity(25);
            for i in 0..5 {
                for j in 0..5 {
                    pairs.push((i, j));
                }
            }
            pairs
        }
    }
}

/// Anatomical Range-of-Motion violation observed on a specific joint and tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RomViolation {
    pub tick: TickId,
    pub role: String,
    pub joint: String,
    pub angle_deg: f32,
    pub min_deg: f32,
    pub max_deg: f32,
}

/// Classification tag for highlighted simulation ticks in an [`AuditPairResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditFlagKind {
    WorstPenetration,
    FirstUnexpectedPenetrationOverBudget,
    WorstIkError,
    PeakContactOrHit,
    WorstVelocitySpike,
    WorstGroundPenetration,
    PoleFlip,
    RomViolation,
}

/// Summary marker pointing to a critical or worst-case tick inside a simulated run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlaggedTick {
    pub kind: AuditFlagKind,
    pub tick: TickId,
    pub time_sec: f32,
    pub node_id: String,
    pub value: f32,
    pub detail: String,
}

/// Full 3D snapshot captured at a flagged or sampled simulation tick for Studio / `--render-sheet`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditKeyFrame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_time_sec: Option<f32>,
    #[cfg(test)]
    #[serde(skip)]
    effector_weights: BTreeMap<(EntityHandle, u16), f32>,
    #[cfg(test)]
    #[serde(skip)]
    judged_gaps_mm: BTreeMap<(EntityHandle, u16), f32>,
    pub tick: TickId,
    pub time_sec: f32,
    pub node_id: String,
    pub reason: String,
    pub poses: Vec<ActorRigPose>,
    pub volumes: Vec<ActorBodyVolume>,
    pub penetrations: Vec<PenetrationSample>,
}

/// Immediate paired solve measurements, independent of final pose checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedFitWorst {
    pub clip_time_sec: f32,
    pub initial_gap_mm: f32,
    pub residual_mm: f32,
    /// Each arm requests half of the uncorrected marker separation.
    pub requested_mm: f32,
    /// Arrays follow the manifest's role, other_role order.
    pub actual_mm: [f32; 2],
    pub reach_limited: [bool; 2],
    pub capped: bool,
    pub reason: String,
}

/// Counts refer only to the inclusive hold interval, excluding blend ramps.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedFitSummary {
    pub role: String,
    pub other_role: String,
    pub limit_mm: f32,
    pub hold_samples: u32,
    pub cap_samples: u32,
    pub reach_samples: u32,
    pub skipped_layer: u32,
    pub skipped_pose: u32,
    pub skipped_solve: u32,
    pub worst: Option<PairedFitWorst>,
}

impl PairedFitSummary {
    fn observe(&mut self, sample: crate::shared_fit::FitSample) {
        use crate::shared_fit::FitStatus;
        self.hold_samples += 1;
        match sample.status {
            FitStatus::LayerUnavailable => self.skipped_layer += 1,
            FitStatus::InvalidPose => self.skipped_pose += 1,
            FitStatus::SolveFailed => self.skipped_solve += 1,
            FitStatus::Applied { initial_gap_mm, residual_mm, actual_mm, reach_limited, capped } => {
                let reach = reach_limited.contains(&true);
                self.cap_samples += u32::from(capped);
                self.reach_samples += u32::from(reach);
                if self.worst.as_ref().is_none_or(|w| residual_mm > w.residual_mm) {
                    let reason = match (capped, reach) {
                        (true, true) => "cap_and_reach",
                        (true, false) => "cap",
                        (false, true) => "reach",
                        _ if residual_mm <= 0.001 => "matched",
                        _ => "residual",
                    };
                    self.worst = Some(PairedFitWorst {
                        clip_time_sec: sample.time,
                        initial_gap_mm,
                        residual_mm,
                        requested_mm: initial_gap_mm * 0.5,
                        actual_mm,
                        reach_limited,
                        capped,
                        reason: reason.into(),
                    });
                }
            }
        }
    }
}

/// Audit metrics and flagged keyframes for a single `(scene, initiator_build, target_build)` run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditPairResult {
    /// Complete unrounded poses for an explicitly selected pair, never serialized.
    /// Empty if capture was disabled or the take was incomplete.
    #[serde(skip)]
    pub solved_take: Vec<AuditKeyFrame>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_fit: Option<PairedFitSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motion_checks: Vec<MotionCheck>,
    /// Opt-in per-command measurements. Kept out of legacy audit reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_trace: Option<crate::contact_diagnostics::Trace>,
    pub initiator_build: String,
    pub target_build: String,
    pub passed: bool,
    pub ticks_simulated: u64,
    pub max_unexpected_penetration_mm: f32,
    pub max_expected_contact_squish_mm: f32,
    pub max_hovering_pin_gap_mm: f32,
    pub max_foot_ground_penetration_mm: f32,
    pub max_ik_error_mm: f32,
    /// Pin observations that contributed to max_ik_error_mm. Zero means no tracking evidence.
    #[serde(default)]
    pub judged_ik_pin_samples: u64,
    pub pole_flips: u32,
    pub max_angular_velocity_deg_s: f32,
    pub max_loop_seam_deg: f32,
    pub max_loop_seam_mm: f32,
    pub max_foot_skate_mm_s: f32,
    pub rom_violations: Vec<RomViolation>,
    pub rom_violation_count: usize,
    pub flagged_ticks: Vec<FlaggedTick>,
    pub keyframes: Vec<AuditKeyFrame>,
    pub issues: Vec<String>,
    /// Smallest distance (mm) the hand holding a corridor probe kept in front of the opening's
    /// entry plane on the solved pose (`None` when no held probe engaged). Negative means the
    /// hand entered the opening.
    #[serde(default)]
    pub min_hand_to_entry_clearance_mm: Option<f32>,
    /// A held probe was too short for its contact's depth range, so its max depth was capped to
    /// keep the hand clear.
    #[serde(default)]
    pub hand_clearance_depth_clamped: bool,
}

/// Aggregated audit summary across all tested `(initiator, target)` build pairs for one scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditSceneResult {
    /// Absent when the scene does not use shared-origin playback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_ablation: Option<crate::contact_diagnostics::EntryAblation>,
    pub pack_id: String,
    pub scene_id: String,
    pub profile: AuditSceneProfile,
    pub passed: bool,
    pub total_pairs: usize,
    pub passed_pairs: usize,
    pub worst_unexpected_penetration_mm: f32,
    pub worst_expected_contact_squish_mm: f32,
    pub worst_hovering_pin_gap_mm: f32,
    pub worst_foot_ground_penetration_mm: f32,
    pub worst_ik_error_mm: f32,
    pub worst_angular_velocity_deg_s: f32,
    pub worst_loop_seam_deg: f32,
    pub worst_foot_skate_mm_s: f32,
    pub total_pole_flips: u32,
    pub total_rom_violations: usize,
    pub pairs: Vec<AuditPairResult>,
    /// Smallest [`AuditPairResult::min_hand_to_entry_clearance_mm`] across pairs.
    #[serde(default)]
    pub min_hand_to_entry_clearance_mm: Option<f32>,
    /// Evaluated with [`AuditConfig::stage1_ik_layer`] on.
    #[serde(default)]
    pub stage1_ik_layer: bool,
    /// Opt in to canonical posture and clip translation for Stage 1 leg pins.
    /// This models offline layer composition only.
    #[serde(default)]
    pub canonical_pelvis: bool,
    /// Preview clearance correction on the recomposed offline Stage 1 arm.
    #[serde(default)]
    pub blend_clearance: bool,
}

/// Top-level biomechanical & collision audit report across a pack set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditReport {
    /// Requested diagnostic variant, including when all scenes ignored it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_ablation: Option<crate::contact_diagnostics::EntryAblation>,
    pub mode: AuditMatrixMode,
    pub budgets: AuditBudgets,
    pub passed: bool,
    pub total_scenes: usize,
    pub total_pairs: usize,
    pub passed_pairs: usize,
    pub failed_pairs: usize,
    pub scenes: Vec<AuditSceneResult>,
    /// Evaluated with [`AuditConfig::stage1_ik_layer`] on.
    #[serde(default)]
    pub stage1_ik_layer: bool,
    /// Opt in to canonical posture and clip translation for Stage 1 leg pins.
    /// This models offline layer composition only.
    #[serde(default)]
    pub canonical_pelvis: bool,
    /// Preview clearance correction on the recomposed offline Stage 1 arm.
    #[serde(default)]
    pub blend_clearance: bool,
}

/// Configuration for [`audit_scene`] and [`audit_pack_set`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuditConfig {
    #[serde(skip)]
    pub motion: Option<MotionExpectations>,
    pub contact_trace: bool,
    pub entry_ablation: Option<crate::contact_diagnostics::EntryAblation>,
    pub mode: AuditMatrixMode,
    pub profile: AuditSceneProfile,
    pub budgets: AuditBudgets,
    pub fps: u32,
    pub initial_separation_m: f32,
    pub max_ticks: u64,
    pub capture_keyframes: bool,
    #[serde(skip)]
    pub review_frames: bool,
    /// One-based ordered matrix pair to capture for external motion export.
    #[serde(skip)]
    pub solved_pair: Option<usize>,
    pub sample_stride_ticks: u64,
    pub pack_base_dirs: BTreeMap<String, PathBuf>,
    /// Opt-in Stage-1 mode: evaluate the `PRE_EXPR_IK` island-solver layer the way the live game
    /// composes it (base/partial layers, then the layer, then additive layers), suppress the
    /// audit's own pin/effector solve for limbs the layer wrote, measure those pins on the
    /// layer-driven pose (tracking error judged only at pin weight >= 0.999), and use the
    /// grip-point hand-entry clearance gate. Off (default) drops the layer and solves pins and
    /// effectors offline as before.
    ///
    /// Known limitation: offline, an arm with no full-weight clip track gets its base hand
    /// orientation in the mock bridge's rest basis rather than the live canonical basis, so hand
    /// orientation and angular velocity during blend-in are unreliable in this mode; positions at
    /// full weight are not affected.
    pub stage1_ik_layer: bool,
    /// Opt in to canonical posture and clip translation for Stage 1 leg pins.
    /// This models offline layer composition only.
    #[serde(default)]
    pub canonical_pelvis: bool,
    /// Preview clearance correction on the recomposed offline Stage 1 arm.
    #[serde(default)]
    pub blend_clearance: bool,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            motion: None,
            contact_trace: false,
            entry_ablation: None,
            mode: AuditMatrixMode::Fast,
            profile: AuditSceneProfile::Auto,
            budgets: AuditBudgets::default(),
            fps: 60,
            initial_separation_m: 1.15,
            max_ticks: 600,
            capture_keyframes: true,
            review_frames: false,
            solved_pair: None,
            sample_stride_ticks: 20,
            pack_base_dirs: BTreeMap::new(),
            stage1_ik_layer: false,
            canonical_pelvis: false,
            blend_clearance: false,
        }
    }
}

struct AuditActorContext;

impl ActorContextView for AuditActorContext {
    fn tick(&self) -> TickId {
        0
    }
    fn core_meter(&self, _: EntityHandle, meter: CoreMeter) -> Option<f32> {
        Some(match meter {
            CoreMeter::Stamina => 0.95,
            CoreMeter::Comfort => 0.85,
            CoreMeter::Stress => 0.10,
            CoreMeter::Engagement => 0.85,
        })
    }
    fn custom_meter(&self, _: EntityHandle, _: u64) -> Option<f32> {
        Some(0.5)
    }
    fn has_status_tag(&self, _: EntityHandle, _: u64) -> bool {
        false
    }
    fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
        0.5
    }
    fn evaluate_willingness(
        &self,
        _: EntityHandle,
        _: &[EntityHandle],
        _: &[u64],
    ) -> WillingnessResult {
        WillingnessResult {
            accepted: true,
            score: 1.0,
            reason_tag: 0,
        }
    }
}

/// Infer [`AuditSceneProfile`] from scene nodes, contact anchors, action windows, and tags
/// when `requested == AuditSceneProfile::Auto`.
pub fn resolve_scene_profile(
    scene: &SceneSpec,
    requested: AuditSceneProfile,
) -> AuditSceneProfile {
    if requested != AuditSceneProfile::Auto {
        return requested;
    }
    let has_posture = |p: PostureState| {
        scene.nodes.iter().any(|n| {
            n.posture_in == Some(p)
                || n.posture_out == Some(p)
                || n.postures.values().any(|rp| rp.posture == p)
        })
    };
    if has_posture(PostureState::Prone)
        || has_posture(PostureState::Supine)
        || has_posture(PostureState::SideLying)
        || has_posture(PostureState::AllFours)
    {
        return AuditSceneProfile::Prone;
    }
    if has_posture(PostureState::Seated) {
        return AuditSceneProfile::Seated;
    }
    if let Some(anchor) = scene
        .nodes
        .iter()
        .find_map(|n| n.all_contact_anchors().next())
    {
        return match anchor.kind {
            ContactAnchorKind::ChestToChest => AuditSceneProfile::Hug,
            _ => AuditSceneProfile::Grapple,
        };
    }
    let id_lower = scene.id.to_ascii_lowercase();
    let has_tag = |words: &[&str]| {
        words.iter().any(|w| {
            id_lower.contains(w)
                || scene
                    .tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(w))
        })
    };
    if scene
        .nodes
        .iter()
        .any(|n| n.windows.iter().any(|w| w.kind == ActionWindowKind::Hit))
        || has_tag(&["punch", "strike", "jab", "kick", "combo", "boxing"])
    {
        return AuditSceneProfile::Strike;
    }
    if scene.nodes.iter().any(|n| !n.ik_pins.is_empty())
        || has_posture(PostureState::Wall)
        || has_tag(&["grapple", "pin", "grab", "takedown"])
    {
        return AuditSceneProfile::Grapple;
    }
    if has_tag(&["hug", "embrace", "cuddle"]) {
        return AuditSceneProfile::Hug;
    }
    AuditSceneProfile::Standoff
}

fn ik_limb_to_slot(limb: IkLimb) -> LimbSlot {
    match limb {
        IkLimb::LeftHand => LimbSlot::LeftHand,
        IkLimb::RightHand => LimbSlot::RightHand,
        IkLimb::LeftFoot => LimbSlot::LeftFoot,
        IkLimb::RightFoot => LimbSlot::RightFoot,
    }
}

fn compute_dynamic_tick_cap(scene: &SceneSpec, fps: u32, initial_sep_m: f32, max_ticks: u64) -> u64 {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(scene.entry_node.as_str());
    let mut scene_sec = 0.0f32;

    while let Some(nid) = queue.pop_front() {
        if !visited.insert(nid) {
            continue;
        }
        let Some(node) = scene.nodes.iter().find(|n| n.id == nid) else {
            continue;
        };
        let dur = if node.duration_sec.is_finite() {
            node.duration_sec.max(0.1)
        } else {
            1.0
        };
        if node.looping {
            scene_sec += dur.clamp(0.5, 2.5);
        } else {
            scene_sec += dur;
        }
        for edge in &scene.edges {
            if edge.from == nid {
                queue.push_back(edge.to.as_str());
            }
        }
    }

    let move_speed = scene.approach.move_speed.speed_mps().max(0.5);
    let approach_sec = ((initial_sep_m - 0.35).max(0.0) / move_speed) + 0.5;
    let total_sec = scene_sec.max(0.5) + approach_sec + 0.25;
    let ticks = (total_sec * fps as f32).ceil() as u64;
    ticks.clamp(60, max_ticks.max(60))
}

type ActiveIkPinTuple = (LimbSlot, [f32; 3], [f32; 3], f32);
type ActiveActorIkMap = BTreeMap<EntityHandle, BTreeMap<u32, ActiveIkPinTuple>>;

#[allow(clippy::too_many_arguments)]
fn build_expected_contacts(
    node: Option<&NodeSpec>,
    snapshot: &ManifestSnapshot,
    pack_id: &str,
    active_windows: &[ActiveWindow],
    profile: AuditSceneProfile,
    roles_order: &[String],
    active_pins: &ActiveActorIkMap,
    role_handles: &BTreeMap<String, EntityHandle>,
    max_squish_mm: f32,
) -> Vec<ExpectedContact> {
    let mut out = Vec::new();
    let mut push = |ra: &str, pa: &str, rb: &str, pb: &str, reason: &str| {
        out.push(ExpectedContact {
            role_a: ra.to_string(),
            part_a: pa.to_string(),
            role_b: rb.to_string(),
            part_b: pb.to_string(),
            max_squish_mm,
            allow_overlap: false,
            reason: reason.to_string(),
        });
    };

    if let Some(n) = node {
        for pin in &n.ik_pins {
            if pin.target_kind != IkTargetKind::RoleBone {
                continue;
            }
            let Some(dst_role) = pin.target_role.as_deref() else {
                continue;
            };
            let slot = ik_limb_to_slot(pin.limb);
            let is_active = role_handles
                .get(&pin.source_role)
                .and_then(|h| active_pins.get(h))
                .and_then(|m| m.get(&(slot as u32)))
                .is_some_and(|&(_, _, _, w)| w > 0.1);
            if !is_active {
                continue;
            }
            let (end_part, mid_part) = limb_part_names(slot);
            for &dst_part in target_bone_or_socket_to_proxy_parts(
                pin.target_bone.as_deref(),
                pack_id,
                Some(snapshot),
            ) {
                push(&pin.source_role, end_part, dst_role, dst_part, "ik_pin");
                if matches!(profile, AuditSceneProfile::Grapple | AuditSceneProfile::Hug) {
                    push(
                        &pin.source_role,
                        mid_part,
                        dst_role,
                        dst_part,
                        "ik_pin_wrap",
                    );
                }
            }
        }

        for anchor in n.all_contact_anchors() {
            match anchor.kind {
                ContactAnchorKind::ChestToChest => {
                    push(
                        &anchor.source_role,
                        "chest",
                        &anchor.target_role,
                        "chest",
                        "contact_anchor_chest",
                    );
                    if profile == AuditSceneProfile::Hug {
                        push(
                            &anchor.source_role,
                            "belly",
                            &anchor.target_role,
                            "belly",
                            "contact_anchor_hug_belly",
                        );
                    }
                }
                ContactAnchorKind::PelvisToPelvis => {
                    push(
                        &anchor.source_role,
                        "pelvis",
                        &anchor.target_role,
                        "pelvis",
                        "contact_anchor_pelvis",
                    );
                }
                ContactAnchorKind::PelvisToThigh => {
                    push(
                        &anchor.source_role,
                        "pelvis",
                        &anchor.target_role,
                        "l_thigh",
                        "contact_anchor_pelvis_thigh",
                    );
                    push(
                        &anchor.source_role,
                        "pelvis",
                        &anchor.target_role,
                        "r_thigh",
                        "contact_anchor_pelvis_thigh",
                    );
                }
                ContactAnchorKind::BoneToBone | ContactAnchorKind::CorridorAlign => {
                    let src_parts = target_bone_or_socket_to_proxy_parts(
                        anchor.source_bone.as_deref(),
                        pack_id,
                        Some(snapshot),
                    );
                    let candidates = anchor.resolved_target_candidates();
                    let target_refs: Vec<Option<&str>> = if candidates.is_empty() {
                        vec![anchor.target_bone.as_deref()]
                    } else {
                        candidates.into_iter().map(Some).collect()
                    };
                    for target_ref in target_refs {
                        let dst_parts = target_bone_or_socket_to_proxy_parts(
                            target_ref,
                            pack_id,
                            Some(snapshot),
                        );
                        for &sp in src_parts {
                            for &dp in dst_parts {
                                push(
                                    &anchor.source_role,
                                    sp,
                                    &anchor.target_role,
                                    dp,
                                    "contact_anchor_bone_to_bone",
                                );
                            }
                        }
                        if anchor.kind == ContactAnchorKind::CorridorAlign
                            && src_parts.contains(&"pelvis")
                            && dst_parts.contains(&"pelvis")
                        {
                            for thigh in ["l_thigh", "r_thigh"] {
                                push(
                                    &anchor.source_role,
                                    "pelvis",
                                    &anchor.target_role,
                                    thigh,
                                    "contact_anchor_pelvis_embrace",
                                );
                                push(
                                    &anchor.target_role,
                                    "pelvis",
                                    &anchor.source_role,
                                    thigh,
                                    "contact_anchor_pelvis_embrace",
                                );
                            }
                            for t_src in ["l_thigh", "r_thigh"] {
                                for t_dst in ["l_thigh", "r_thigh"] {
                                    push(
                                        &anchor.source_role,
                                        t_src,
                                        &anchor.target_role,
                                        t_dst,
                                        "contact_anchor_pelvis_embrace",
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if roles_order.len() >= 2 {
        let r0 = &roles_order[0];
        let r1 = &roles_order[1];
        for win in active_windows {
            if win.kind == ActionWindowKind::Hit {
                let target_role = if &win.role == r0 { r1 } else { r0 };
                for limb in ["l_hand", "r_hand", "l_forearm", "r_forearm", "l_foot", "r_foot"] {
                    for target_part in ["head", "chest", "belly", "l_upper_arm", "r_upper_arm"] {
                        push(&win.role, limb, target_role, target_part, "hit_window");
                    }
                }
            }
        }
        if profile == AuditSceneProfile::Hug {
            push(r0, "chest", r1, "chest", "hug_profile");
            for arm in ["l_hand", "r_hand", "l_forearm", "r_forearm"] {
                for torso in ["chest", "belly", "l_upper_arm", "r_upper_arm"] {
                    push(r0, arm, r1, torso, "hug_arm_wrap");
                    push(r1, arm, r0, torso, "hug_arm_wrap");
                }
            }
        }
    }

    if let Some(n) = node {
        let rules = resolve_node_contact_rules(n, &snapshot.contact_profiles, Some(pack_id));
        if !rules.is_empty() {
            for i in 0..roles_order.len() {
                for j in (i + 1)..roles_order.len() {
                    apply_contact_rules_to_expected(
                        &rules,
                        &roles_order[i],
                        &roles_order[j],
                        &mut out,
                    );
                }
            }
        }
    }

    out
}

fn bone_pos(bones: &[(u16, TransformPod)], id: u16) -> Option<Vec3> {
    bones
        .iter()
        .find_map(|&(bid, tf)| (bid == id).then_some(tf.position_vec3()))
}

/// Pin weight at which a Stage-1 (`PRE_EXPR_IK`) layer-driven pin's tracking error is judged
/// ([`AuditConfig::stage1_ik_layer`] only; such pins never exist in default mode).
const STAGE1_PIN_FULL_WEIGHT: f32 = 0.999;
/// Pin weight at which an offline-solved pin's tracking error is judged.
const SOLVED_PIN_CONTACT_WEIGHT: f32 = 0.85;

/// Whether `pin`'s tracking error counts toward the IK budget on this tick. An offline-solved pin
/// is judged once its weight curve reaches contact. A pin the Stage-1 layer drove is measured on
/// the blended pose: below full weight the layer is deliberately part-way between the animation
/// and the island solve, so its distance to the target is blend shortfall, not solver error, and
/// it is judged only at full weight. (The peak-contact statistic keeps the 0.85 gate for both.)
fn pin_tracking_error_judged(pin: &EvaluatedIkPin) -> bool {
    let gate = if pin.pre_expr_ik {
        STAGE1_PIN_FULL_WEIGHT
    } else {
        SOLVED_PIN_CONTACT_WEIGHT
    };
    pin.weight >= gate
}

/// Unit normal of `limb`'s bend plane (`upper -> mid` x `mid -> end`), or `None` while the limb is
/// too straight (< ~11.5 deg) for the bend side to be meaningful.
fn layer_limb_bend_normal(bones: &[(u16, TransformPod)], limb: LimbSlot) -> Option<Vec3> {
    let (upper, mid, end) = backlot_bridge::limb_chain_bone_ids(limb);
    let (p_u, p_m, p_e) = (bone_pos(bones, upper)?, bone_pos(bones, mid)?, bone_pos(bones, end)?);
    let (a, b) = (p_m - p_u, p_e - p_m);
    let n = a.cross(b);
    let scale = a.length() * b.length();
    (scale > 1e-8 && n.length() > 0.2 * scale).then(|| n.normalize())
}

fn bone_rot(bones: &[(u16, TransformPod)], id: u16) -> Option<Quat> {
    bones
        .iter()
        .find_map(|&(bid, tf)| (bid == id).then_some(tf.rotation_quat()))
}

fn evaluate_pose_rom(
    tick: TickId,
    pose: &ActorRigPose,
    role_max_knee_flex_deg: f32,
    budgets: &AuditBudgets,
    violations_out: &mut Vec<RomViolation>,
    violation_count: &mut usize,
) {
    let mut record = |joint: &str, angle_deg: f32, min_deg: f32, max_deg: f32| {
        if !angle_deg.is_finite() {
            return;
        }
        if angle_deg < min_deg - 0.1 || angle_deg > max_deg + 0.1 {
            *violation_count += 1;
            if violations_out.len() < 64 {
                violations_out.push(RomViolation {
                    tick,
                    role: pose.role.clone(),
                    joint: joint.to_string(),
                    angle_deg,
                    min_deg,
                    max_deg,
                });
            }
        }
    };

    // Elbows [0, 155]
    if let (Some(u), Some(m), Some(e)) = (
        bone_pos(&pose.bones, SKEL_L_UPPER_ARM),
        bone_pos(&pose.bones, SKEL_L_FOREARM),
        bone_pos(&pose.bones, SKEL_L_HAND),
    ) {
        let deg = (m - u)
            .normalize_or(Vec3::NEG_Z)
            .angle_between((e - m).normalize_or(Vec3::NEG_Z))
            .to_degrees();
        record("left_elbow", deg, budgets.min_elbow_flex_deg, budgets.max_elbow_flex_deg);
    }
    if let (Some(u), Some(m), Some(e)) = (
        bone_pos(&pose.bones, SKEL_R_UPPER_ARM),
        bone_pos(&pose.bones, SKEL_R_FOREARM),
        bone_pos(&pose.bones, SKEL_R_HAND),
    ) {
        let deg = (m - u)
            .normalize_or(Vec3::NEG_Z)
            .angle_between((e - m).normalize_or(Vec3::NEG_Z))
            .to_degrees();
        record("right_elbow", deg, budgets.min_elbow_flex_deg, budgets.max_elbow_flex_deg);
    }

    // Knees [0, min(145, max_knee_flex + 1)] for standing/wall/elevated; full cap for kneeling/seated/lying/all-fours.
    let knee_max = if matches!(
        pose.posture,
        PostureState::Seated
            | PostureState::Kneeling
            | PostureState::Prone
            | PostureState::Supine
            | PostureState::AllFours
            | PostureState::SideLying
    ) {
        budgets.max_knee_flex_cap_deg
    } else {
        budgets
            .max_knee_flex_cap_deg
            .min(role_max_knee_flex_deg + 1.0)
    };
    if let (Some(u), Some(m), Some(e)) = (
        bone_pos(&pose.bones, SKEL_L_THIGH),
        bone_pos(&pose.bones, SKEL_L_CALF),
        bone_pos(&pose.bones, SKEL_L_FOOT),
    ) {
        let deg = (m - u)
            .normalize_or(Vec3::NEG_Z)
            .angle_between((e - m).normalize_or(Vec3::NEG_Z))
            .to_degrees();
        record("left_knee", deg, budgets.min_knee_flex_deg, knee_max);
    }
    if let (Some(u), Some(m), Some(e)) = (
        bone_pos(&pose.bones, SKEL_R_THIGH),
        bone_pos(&pose.bones, SKEL_R_CALF),
        bone_pos(&pose.bones, SKEL_R_FOOT),
    ) {
        let deg = (m - u)
            .normalize_or(Vec3::NEG_Z)
            .angle_between((e - m).normalize_or(Vec3::NEG_Z))
            .to_degrees();
        record("right_knee", deg, budgets.min_knee_flex_deg, knee_max);
    }

    // Shoulders & Spine.
    if let (Some(r_pelvis), Some(r_spine3)) = (
        bone_rot(&pose.bones, SKEL_PELVIS),
        bone_rot(&pose.bones, SKEL_SPINE3),
    ) {
        let spine_deg = r_pelvis.angle_between(r_spine3).to_degrees();
        record("spine", spine_deg, 0.0, budgets.max_spine_bend_deg);

        let down = r_spine3 * Vec3::NEG_Z;
        if let (Some(u), Some(m)) = (
            bone_pos(&pose.bones, SKEL_L_UPPER_ARM),
            bone_pos(&pose.bones, SKEL_L_FOREARM),
        ) {
            let deg = down
                .normalize_or(Vec3::NEG_Z)
                .angle_between((m - u).normalize_or(Vec3::NEG_Z))
                .to_degrees();
            record("left_shoulder", deg, 0.0, budgets.max_shoulder_angle_deg);
        }
        if let (Some(u), Some(m)) = (
            bone_pos(&pose.bones, SKEL_R_UPPER_ARM),
            bone_pos(&pose.bones, SKEL_R_FOREARM),
        ) {
            let deg = down
                .normalize_or(Vec3::NEG_Z)
                .angle_between((m - u).normalize_or(Vec3::NEG_Z))
                .to_degrees();
            record("right_shoulder", deg, 0.0, budgets.max_shoulder_angle_deg);
        }
    }
}

fn check_static_bclip_loop_seams(
    pack_id: &str,
    scene: &SceneSpec,
    clips: Option<&BclipLibrary>,
) -> (f32, f32) {
    let Some(lib) = clips else {
        return (0.0, 0.0);
    };
    let mut max_deg = 0.0f32;
    let mut max_mm = 0.0f32;
    for node in &scene.nodes {
        if !node.looping {
            continue;
        }
        for clip_spec in &node.clips {
            let Some(path) = clip_spec.bclip_path.as_deref() else {
                continue;
            };
            let Some(bclip) = lib.get_for_pack(Some(pack_id), path) else {
                continue;
            };
            if bclip.header.frame_count < 2
                && !bclip.header.flags.contains(BclipFlags::LOOPING)
            {
                continue;
            }
            for tr in &bclip.tracks {
                if let Some(rots) = &tr.rotations {
                    if let (Some(r0), Some(rn)) = (rots.first(), rots.last()) {
                        let q0 = Quat::from_xyzw(r0[0], r0[1], r0[2], r0[3]).normalize();
                        let qn = Quat::from_xyzw(rn[0], rn[1], rn[2], rn[3]).normalize();
                        let deg = q0.angle_between(qn).to_degrees();
                        if deg.is_finite() {
                            max_deg = max_deg.max(deg);
                        }
                    }
                }
                if let Some(ts) = &tr.translations {
                    if let (Some(t0), Some(tn)) = (ts.first(), ts.last()) {
                        let mm = (Vec3::from_array(*t0) - Vec3::from_array(*tn)).length() * 1000.0;
                        if mm.is_finite() {
                            max_mm = max_mm.max(mm);
                        }
                    }
                }
            }
        }
    }
    (max_deg, max_mm)
}

fn pin_hover_gap_mm(
    src_vol: &ActorBodyVolume,
    dst_vol: &ActorBodyVolume,
    limb: LimbSlot,
    target_bone: Option<&str>,
    pack_id: &str,
    snapshot: &ManifestSnapshot,
) -> f32 {
    let (end_part, _) = limb_part_names(limb);
    let Some(cap) = src_vol.capsule_by_name(end_part) else {
        return 0.0;
    };
    let mut best_gap = f32::INFINITY;
    for &dst_part in target_bone_or_socket_to_proxy_parts(target_bone, pack_id, Some(snapshot)) {
        if let Some(ell) = dst_vol.ellipsoid_by_name(dst_part) {
            best_gap = best_gap.min(capsule_vs_ellipsoid(cap, ell).signed_distance_m.max(0.0) * 1000.0);
        } else if let Some(dcap) = dst_vol.capsule_by_name(dst_part) {
            best_gap = best_gap.min(capsule_vs_capsule(cap, dcap).signed_distance_m.max(0.0) * 1000.0);
        }
    }
    if best_gap.is_finite() { best_gap } else { 0.0 }
}

fn build_missing_scene_pair_result(
    init_label: &str,
    targ_label: &str,
    msg: String,
) -> AuditPairResult {
    AuditPairResult {
        solved_take: Vec::new(),
        paired_fit: None,
        motion_checks: Vec::new(),
        contact_trace: None,
        initiator_build: init_label.to_string(),
        target_build: targ_label.to_string(),
        passed: false,
        ticks_simulated: 0,
        max_unexpected_penetration_mm: 0.0,
        max_expected_contact_squish_mm: 0.0,
        max_hovering_pin_gap_mm: 0.0,
        max_foot_ground_penetration_mm: 0.0,
        max_ik_error_mm: 0.0,
        judged_ik_pin_samples: 0,
        pole_flips: 0,
        max_angular_velocity_deg_s: 0.0,
        max_loop_seam_deg: 0.0,
        max_loop_seam_mm: 0.0,
        max_foot_skate_mm_s: 0.0,
        rom_violations: Vec::new(),
        rom_violation_count: 0,
        flagged_ticks: Vec::new(),
        keyframes: Vec::new(),
        issues: vec![msg],
        min_hand_to_entry_clearance_mm: None,
        hand_clearance_depth_clamped: false,
    }
}

#[derive(Default)]
struct SharedPlayback {
    half_open: bool,
    previous: f32,
    completed: bool,
    first_gap: Option<TickId>,
}

impl SharedPlayback {
    fn observe(&mut self, tick: TickId, elapsed: Option<f32>, duration: f32, step: f32,
               looping: bool, fresh_pair: bool) {
        let Some(now) = elapsed.filter(|v| v.is_finite() && *v >= 0.0) else {
            self.first_gap.get_or_insert(tick);
            return;
        };
        // Alignment holds the clock at zero. A zero blend-in can still emit full weight.
        if self.previous == 0.0 && now == 0.0 && !self.completed {
            return;
        }
        let expected = self.previous + step;
        let wrapped = looping && expected >= duration;
        let next = if wrapped { expected % duration } else { expected.min(duration) };
        if !fresh_pair || (now - next).abs() > 1e-5 {
            self.first_gap.get_or_insert(tick);
        }
        self.completed |= wrapped || (!looping && now == duration && fresh_pair);
        self.previous = now;
    }
}

#[allow(clippy::too_many_arguments)]
fn audit_single_pair(
    packs: &[PackManifest],
    pack_id: &str,
    scene: &SceneSpec,
    profile: AuditSceneProfile,
    clips: Option<&BclipLibrary>,
    init_build: &BuildPreset,
    targ_build: Option<&BuildPreset>,
    capture_take: bool,
    config: &AuditConfig,
) -> AuditPairResult {
    let fps = config.fps.max(1);
    let dt = 1.0 / fps as f32;
    let init_sep = if config.initial_separation_m.is_finite() {
        config.initial_separation_m.clamp(0.25, 4.0)
    } else {
        1.15
    };
    let targ_label = targ_build.map_or("(solo)", |b| b.label.as_str());

    let mut bridge = MockBridge::new(dt);
    let mut role_order: Vec<String> = Vec::new();
    let mut role_handles: BTreeMap<String, EntityHandle> = BTreeMap::new();
    let mut role_skels: BTreeMap<EntityHandle, SkeletonMetrics> = BTreeMap::new();
    let mut role_max_knee: BTreeMap<String, f32> = BTreeMap::new();

    for (idx, role_spec) in scene.roles.iter().enumerate() {
        let skel = match idx {
            0 => init_build.skeleton,
            1 => targ_build.map_or(init_build.skeleton, |b| b.skeleton),
            _ => SkeletonMetrics::preset_average(),
        };
        let root = match idx {
            0 => {
                // Initiator faces +Y toward target at (0, init_sep, 0) in canonical -Y forward space.
                let rot = if scene.roles.len() > 1 {
                    Quat::from_rotation_z(std::f32::consts::PI)
                } else {
                    Quat::IDENTITY
                };
                TransformPod::from_glam(Vec3::ZERO, rot)
            }
            1 => TransformPod::from_glam(Vec3::new(0.0, init_sep, 0.0), Quat::IDENTITY),
            _ => {
                let side = if idx % 2 == 0 { 0.85 } else { -0.85 };
                TransformPod::from_glam(Vec3::new(side, init_sep * 0.5, 0.0), Quat::IDENTITY)
            }
        };
        let handle = bridge.spawn_actor(100 + idx as u64, root, skel, idx == 0);
        role_order.push(role_spec.slot.clone());
        role_handles.insert(role_spec.slot.clone(), handle);
        role_skels.insert(handle, skel);
        role_max_knee.insert(role_spec.slot.clone(), role_spec.max_knee_flex_deg);
    }

    if role_handles.is_empty() {
        return build_missing_scene_pair_result(
            &init_build.label,
            targ_label,
            format!("scene `{}` defines no roles", scene.id),
        );
    }

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(packs, &mut init_cmds);
    let snapshot = manager.current();
    let mut runner = SceneRunner::default();
    if scene.shared_origin() && (config.contact_trace || config.entry_ablation.is_some()) {
        runner.entry_probe = Some(Box::new(crate::contact_diagnostics::EntryProbe {
            ablation: config.entry_ablation,
            capture: config.contact_trace,
            ..Default::default()
        }));
    }
    runner.set_canonical_pelvis(config.stage1_ik_layer && config.canonical_pelvis);
    let ctx = AuditActorContext;

    let scene_full_id = format!("{pack_id}:{}", scene.id);
    let scene_hash = backlot_bridge::hash_canonical_str(&scene_full_id);
    let Some(scene_id) = runner.start_scene(
        &mut manager,
        scene_hash,
        role_handles.clone(),
        None,
        &mut init_cmds,
    ) else {
        return build_missing_scene_pair_result(
            &init_build.label,
            targ_label,
            format!("failed to start scene `{scene_full_id}`"),
        );
    };

    let init_stamped: Vec<StampedCommand> = init_cmds
        .into_iter()
        .map(|command| StampedCommand {
            issued_tick: 0,
            command,
        })
        .collect();
    bridge.execute_commands(0, &init_stamped);

    let mut total_ticks = compute_dynamic_tick_cap(scene, fps, init_sep, config.max_ticks);
    let mut snap = WorldSnapshot::with_capacity(role_handles.len() + 2, 128, 4, 4);

    let mut active_pelvis: BTreeMap<EntityHandle, [f32; 3]> = BTreeMap::new();
    let mut active_ik: ActiveActorIkMap = BTreeMap::new();
    let mut active_effectors: BTreeMap<EntityHandle, BTreeMap<u16, EffectorTarget>> =
        BTreeMap::new();
    let mut active_layers: BTreeMap<EntityHandle, BTreeMap<u64, PoseOverrideLayer>> = BTreeMap::new();
    // Stage-1 island-solver `PRE_EXPR_IK` layer per actor, already retargeted onto the evaluator's
    // rest basis. Kept apart from `active_layers` so it composes in the live order.
    let mut active_pre_expr_ik: BTreeMap<EntityHandle, PoseOverrideLayer> = BTreeMap::new();
    // Last bend-plane normal (root-local) per `(actor, limb)` for layer-driven pins.
    let mut prev_pre_expr_bend: BTreeMap<(EntityHandle, u32), Vec3> = BTreeMap::new();
    let mut pose_scratch = PoseEvalScratch::default();

    let (mut max_loop_seam_deg, mut max_loop_seam_mm) =
        check_static_bclip_loop_seams(pack_id, scene, clips);
    let mut max_unexpected_pen_mm = 0.0f32;
    let mut max_expected_squish_mm = 0.0f32;
    let mut max_rule_squish_excess: Option<(String, f32, f32)> = None;
    let mut max_hover_gap_mm = 0.0f32;
    let mut max_ground_pen_mm = 0.0f32;
    let mut max_ik_err_mm = 0.0f32;
    let mut judged_ik_pin_samples = 0;
    let mut pole_flips = 0u32;
    let mut max_ang_vel_deg_s = 0.0f32;
    let mut max_foot_skate_mm_s = 0.0f32;
    let mut rom_violations = Vec::new();
    let mut rom_violation_count = 0usize;
    let mut min_hand_entry_clearance_mm: Option<f32> = None;
    let mut hand_clearance_depth_clamped = false;

    let mut first_over_budget = None;
    let mut worst_was_expected = true;
    let mut worst_pen_frame: Option<(FlaggedTick, AuditKeyFrame)> = None;
    let mut worst_ik_frame: Option<(FlaggedTick, AuditKeyFrame)> = None;
    let mut peak_contact_frame: Option<(FlaggedTick, AuditKeyFrame)> = None;
    let mut worst_vel_frame: Option<(FlaggedTick, AuditKeyFrame)> = None;
    let mut worst_ground_frame: Option<(FlaggedTick, AuditKeyFrame)> = None;
    let mut sampled_frames: Vec<AuditKeyFrame> = Vec::new();

    let mut prev_poses: BTreeMap<EntityHandle, (String, PostureState, f32, ActorRigPose)> =
        BTreeMap::new();
    let mut prev_root_warped: BTreeSet<EntityHandle> = BTreeSet::new();
    let mut role_node_is_kneeling: BTreeMap<(String, String), bool> = BTreeMap::new();
    let mut tpose_clip_hashes: BTreeSet<u64> = BTreeSet::new();
    if let Some(clip_lib) = clips {
        for n in &scene.nodes {
            for c in &n.clips {
                if let Some(path) = c.bclip_path.as_deref() {
                    if let Some(bclip) = clip_lib.get_for_pack(Some(pack_id), path) {
                        if bclip.header.flags.contains(BclipFlags::TPOSE_REFERENCE) {
                            let clip_hash = if c.anim_clip.is_empty() {
                                backlot_bridge::hash_canonical_str(path)
                            } else {
                                backlot_bridge::joaat(&c.anim_clip) as u64
                            };
                            tpose_clip_hashes.insert(clip_hash);
                        }
                        let skel = role_handles
                            .get(&c.role)
                            .and_then(|h| role_skels.get(h))
                            .copied()
                            .unwrap_or_else(SkeletonMetrics::preset_average);
                        if crate::grounding::is_bclip_kneeling(bclip, skel) {
                            role_node_is_kneeling.insert((n.id.clone(), c.role.clone()), true);
                        }
                    }
                }
            }
        }
    }
    let mut contact_trace = config.contact_trace.then(|| crate::contact_diagnostics::Trace {
        fps,
        ..Default::default()
    });
    let mut ticks_simulated = 0u64;
    let mut entered_playing = false;
    let shared_take = scene.shared_origin().then(|| {
        scene.nodes.iter().find(|node| node.id == scene.entry_node)
    }).flatten();
    let hands = shared_take.and_then(|take| take.paired_hands.as_ref());
    let mut paired_fit = hands.map(|h| PairedFitSummary {
        role: h.role.clone(),
        other_role: h.other_role.clone(),
        limit_mm: h.max_correction_m * 1000.0,
        ..Default::default()
    });
    let mut motion = config.motion.as_ref().map(|m| m.start(pack_id, &scene.id));
    let mut review_started = false;
    let mut check_frames = BTreeMap::new();
    let ordinary_take = (motion.is_some() && !scene.shared_origin()).then(|| scene.nodes.first()).flatten();
    let checked_take = shared_take.or(ordinary_take);
    let mut shared_playback = SharedPlayback {
        half_open: ordinary_take.is_some(),
        ..Default::default()
    };
    let mut solved_take: Vec<AuditKeyFrame> = Vec::new();
    let mut capture_valid = capture_take && shared_take.is_some_and(|take| !take.looping);
    let shared_step = checked_take.map_or(dt, |take| {
        let range = take.intensity_rate_range.or(scene.intensity_rate_range)
            .unwrap_or(crate::manifest::DEFAULT_INTENSITY_RATE_RANGE);
        dt * crate::runner::intensity_rate_scale_for_range(0.5, range)
    });
    // The ordinary collision preview caps long loops at 2.5 s. Allow a complete
    // pass plus approach time for motion checks, respecting the audit tick cap.
    if let Some(take) = ordinary_take {
        let preview = if take.looping { take.duration_sec.clamp(0.5, 2.5) } else { take.duration_sec };
        let extra = (take.duration_sec / shared_step - preview * fps as f32).ceil() as u64;
        total_ticks = total_ticks.saturating_add(extra).min(config.max_ticks.max(60));
    }
    let mut releases = release::Releases::default();

    for tick in 1..=total_ticks {
        ticks_simulated = tick;
        bridge.capture_snapshot(tick, &mut snap);

        let mut tick_cmds = Vec::new();
        if let Some(probe) = &mut runner.entry_probe {
            probe.layers.clear();
            probe.clip_hashes.clear();
        }
        runner.tick_with_clips(&snap, &mut manager, &ctx, None, clips, &mut tick_cmds);

        if let (Some(summary), Some(hands), Some(sample)) =
            (&mut paired_fit, hands, runner.active_scene(scene_id).and_then(|s| s.paired_fit))
        {
            if (hands.from_sec - 1e-5..=hands.to_sec + 1e-5).contains(&sample.time) {
                summary.observe(sample);
            }
        }

        // Update tracked procedural state from commands emitted for this tick.
        let mut root_warped_this_tick: BTreeSet<EntityHandle> = BTreeSet::new();
        for cmd in &mut tick_cmds {
            match cmd {
                SceneCommand::SetActorRootTransform { actor, .. } => {
                    root_warped_this_tick.insert(*actor);
                }
                SceneCommand::SetPelvisOffset {
                    actor,
                    delta_world,
                    weight,
                } => {
                    if *weight > 1e-4 && weight.is_finite() {
                        let w = weight.clamp(0.0, 1.0);
                        active_pelvis.insert(
                            *actor,
                            [
                                delta_world[0] * w,
                                delta_world[1] * w,
                                delta_world[2] * w,
                            ],
                        );
                    } else {
                        active_pelvis.remove(actor);
                    }
                }
                SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world,
                    pole_world,
                    weight,
                } => {
                    let entry = active_ik.entry(*actor).or_default();
                    if *weight > 1e-4 && weight.is_finite() {
                        entry.insert(*limb as u32, (*limb, *target_world, *pole_world, *weight));
                    } else {
                        entry.remove(&(*limb as u32));
                    }
                }
                SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    source_offset_local,
                    source_rot_local,
                    target_world,
                    target_rot,
                    position_weight,
                    orientation_weight,
                    align_mode,
                } => {
                    let entry = active_effectors.entry(*actor).or_default();
                    let active = (position_weight.is_finite() && *position_weight > 1e-4)
                        || (orientation_weight.is_finite() && *orientation_weight > 1e-4);
                    if active {
                        entry.insert(
                            *source_bone_id,
                            EffectorTarget {
                                source_bone_id: *source_bone_id,
                                source_offset_local: Vec3::from_array(*source_offset_local),
                                source_rot_local: glam::Quat::from_array(*source_rot_local)
                                    .normalize(),
                                target_world: Vec3::from_array(*target_world),
                                target_rot: target_rot
                                    .map(|r| glam::Quat::from_array(r).normalize()),
                                position_weight: *position_weight,
                                orientation_weight: *orientation_weight,
                                align_mode: EffectorAlignMode::from_u8(*align_mode)
                                    .unwrap_or(EffectorAlignMode::PositionOnly),
                            },
                        );
                    } else {
                        entry.remove(source_bone_id);
                    }
                }
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    additive,
                    weight,
                    overrides,
                    ..
                } => {
                    // The island solver's Stage-1 layer is what places limbs in the live game:
                    // keep it (on its own, composed after the base layers) so the audit measures
                    // that solver rather than re-solving the limbs itself. Its locals are solved
                    // in the canonical T-pose limb basis, so they are mapped onto the evaluator's
                    // rest basis first (arms as `MockBridge` does, legs too). The command itself
                    // goes to the bridge unchanged.
                    // Default mode drops the layer and solves pins / effectors offline instead.
                    if backlot_bridge::is_pre_expr_ik_clip_hash(*clip_hash) {
                        if config.stage1_ik_layer
                            && !*additive
                            && *weight > 1e-4
                            && weight.is_finite()
                            && !overrides.is_empty()
                        {
                            let skel = role_skels
                                .get(actor)
                                .copied()
                                .unwrap_or_else(SkeletonMetrics::preset_average);
                            let mut stored = overrides.clone();
                            retarget_pre_expr_ik_overrides_to_default_biped(skel, &mut stored);
                            active_pre_expr_ik.insert(
                                *actor,
                                PoseOverrideLayer {
                                    additive: false,
                                    weight: *weight,
                                    overrides: stored,
                                },
                            );
                        } else {
                            active_pre_expr_ik.remove(actor);
                        }
                        continue;
                    }
                    // The shared stack maps both arms and legs from the canonical rest basis.
                    if !scene.shared_origin() && !*additive && tpose_clip_hashes.contains(clip_hash) && !overrides.is_empty() {
                        let skel = role_skels
                            .get(actor)
                            .copied()
                            .unwrap_or_else(SkeletonMetrics::preset_average);
                        retarget_tpose_overrides_to_default_biped(skel, overrides);
                    }
                    let entry = active_layers.entry(*actor).or_default();
                    if *weight > 1e-4 && weight.is_finite() && !overrides.is_empty() {
                        entry.insert(
                            *clip_hash,
                            PoseOverrideLayer {
                                additive: *additive,
                                weight: *weight,
                                overrides: overrides.clone(),
                            },
                        );
                    } else {
                        entry.remove(clip_hash);
                    }
                }
                SceneCommand::RestoreActorAppearance { actor, .. } => {
                    active_pelvis.remove(actor);
                    active_ik.remove(actor);
                    active_effectors.remove(actor);
                    active_layers.remove(actor);
                    active_pre_expr_ik.remove(actor);
                }
                _ => {}
            }
        }

        let phase = runner.scene_phase(scene_id).cloned();
        let stamped: Vec<StampedCommand> = tick_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: tick,
                command,
            })
            .collect();
        bridge.execute_commands(tick, &stamped);
        if shared_take.is_some() {
            crate::pose_eval::refresh_mock_pose_roots(&bridge, &mut snap);
        }

        let is_playing = matches!(phase, Some(ScenePhase::Playing));
        if is_playing {
            entered_playing = true;
        }
        if phase.is_none() && (entered_playing || scene.shared_origin()) {
            // Unlike shared_origin, the ordinary runner releases the scene on the
            // endpoint tick. The last observable pose is strictly before it.
            if let Some(take) = ordinary_take.filter(|t| !t.looping) {
                shared_playback.completed = shared_playback.previous + shared_step >= take.duration_sec;
            }
            break;
        }

        let node_id = match &phase {
            Some(ScenePhase::Approaching { .. }) => "stage1:approach".to_string(),
            Some(ScenePhase::Playing) => runner
                .current_node_id(scene_id)
                .unwrap_or(scene.entry_node.as_str())
                .to_string(),
            _ => "idle".to_string(),
        };
        let elapsed = runner.node_elapsed_sec(scene_id);
        let node_elapsed = elapsed.unwrap_or(0.0);
        let mut sample_time = None;
        if let Some(take) = checked_take.filter(|_| is_playing && (shared_take.is_some() || !shared_playback.completed)) {
            let clip_key = |role: &str| {
                let clip = take.clips.iter().find(|c| c.role == role)?;
                let hash = if clip.anim_clip.is_empty() {
                    backlot_bridge::hash_canonical_str(clip.bclip_path.as_deref()?)
                } else {
                    backlot_bridge::joaat(&clip.anim_clip) as u64
                };
                Some((hash, backlot_bridge::hash_canonical_str(&clip.bone_mask)))
            };
            let wrapping = take.looping && shared_playback.previous + shared_step >= take.duration_sec;
            let fresh_pair = role_handles.len() == 2 && role_handles.iter().all(|(role, handle)| {
                let Some((hash, mask)) = clip_key(role) else { return false };
                let layer = stamped.iter().find_map(|cmd| match &cmd.command {
                    SceneCommand::ApplyBonePoseOverrides {
                        actor, bone_mask, clip_hash, weight, overrides, additive: false,
                    } if actor == handle && *clip_hash == hash && *bone_mask == mask
                        && weight.is_finite() && *weight > 0.0 && (ordinary_take.is_some() || *weight > 1e-4) && !overrides.is_empty()
                        => Some(overrides),
                    _ => None,
                });
                if let (Some(checks), Some(overrides)) = (&mut motion, layer.filter(|_| !wrapping)) {
                    checks.verify_layer(tick, role, overrides);
                }
                layer.is_some()
            });
            // A zero blend-in emits a weighted pose at frame zero through alignment.
            // It is not a new clip sample. SharedPlayback still checks any clock reset.
            if fresh_pair && !wrapping && node_elapsed > 0.0 && (config.review_frames || motion.is_some() || capture_take) {
                for (role, &actor) in &role_handles {
                    let time = clip_key(role)
                        .and_then(|(hash, _)| runner.sampled_clip_time(scene_id, actor, hash))
                        .filter(|v| v.is_finite() && *v > 0.0);
                    if time.is_none() || (sample_time.is_some() && sample_time != time) {
                        sample_time = None;
                        break;
                    }
                    sample_time = time;
                }
                if sample_time.is_none() {
                    capture_valid = false;
                    if let Some(checks) = &mut motion {
                        checks.invalid = true;
                    }
                }
            }
            shared_playback.observe(tick, elapsed, take.duration_sec, shared_step, take.looping, fresh_pair);
        }
        let node_spec = if is_playing {
            scene.nodes.iter().find(|n| n.id == node_id)
        } else {
            None
        };
        let active_windows = runner.active_windows(scene_id).to_vec();
        let probe_grips = if is_playing {
            runner.probe_grip_clearances(scene_id)
        } else {
            Vec::new()
        };

        let mut entry_frames = Vec::new();
        let mut poses = Vec::with_capacity(role_order.len());
        let mut volumes = Vec::with_capacity(role_order.len());
        let mut tick_max_vel = 0.0f32;
        let mut tick_max_ground = 0.0f32;
        let mut tick_max_ik_err = 0.0f32;
        let mut tick_peak_contact = 0.0f32;
        #[cfg(test)]
        let mut judged_gaps_mm = BTreeMap::new();

        let expected_contacts = build_expected_contacts(
            node_spec,
            &snapshot,
            pack_id,
            &active_windows,
            profile,
            &role_order,
            &active_ik,
            &role_handles,
            config.budgets.max_expected_contact_squish_mm,
        );

        // The preview needs a same-tick partner chest even when the giver is
        // evaluated first. Only precompute targets of active probe contacts.
        let preview = config.stage1_ik_layer && config.blend_clearance;
        let mut partners = BTreeMap::new();
        let terminal = node_spec.filter(|n| preview && !n.looping
            && !scene.edges.iter().any(|edge| edge.from == n.id));
        releases.advance(tick);
        let targets = role_order.iter().filter(|role| {
            preview && probe_grips.iter().any(|((_, target, ..), grip)| {
                role_handles.get(*role) == Some(target) && grip.last_hand_entry_clearance_m.is_finite()
            })
        });
        for (role_name, prepass) in targets.map(|r| (r, true))
            .chain(role_order.iter().map(|r| (r, false)))
        {
            let Some(&actor_h) = role_handles.get(role_name) else {
                continue;
            };
            let Some(actor_snap) = snap.actors.iter().find(|a| a.handle == actor_h) else {
                continue;
            };
            let skel = *role_skels.get(&actor_h).unwrap_or(&actor_snap.skeleton);
            let posture = node_spec.map_or(PostureState::Standing, |node| {
                crate::runner::canonical_posture(node, role_name, node_elapsed)
            });
            // Stage-1 mode uses the live order: non-additive base / partial layers, then
            // `PRE_EXPR_IK`, then additive layers (`backlot-native` priorities 10 / 15, 18, 20).
            // Default mode keeps the historical clip-hash order with no `PRE_EXPR_IK` layer.
            let (base_layers, additive_layers): (Vec<PoseOverrideLayer>, Vec<PoseOverrideLayer>) =
                if config.stage1_ik_layer {
                    active_layers
                        .get(&actor_h)
                        .map(|m| m.values().cloned().partition(|l| !l.additive))
                        .unwrap_or_default()
                } else {
                    let all = active_layers
                        .get(&actor_h)
                        .map(|m| m.values().cloned().collect())
                        .unwrap_or_default();
                    (all, Vec::new())
                };
            let pre_expr_layer = active_pre_expr_ik.get(&actor_h);
            let pelvis_off = active_pelvis.get(&actor_h).copied().unwrap_or([0.0; 3]);
            let pins: Vec<(LimbSlot, [f32; 3], [f32; 3], f32)> = active_ik
                .get(&actor_h)
                .map(|m| m.values().copied().collect())
                .unwrap_or_default();
            let effectors: Vec<EffectorTarget> = active_effectors
                .get(&actor_h)
                .map(|m| m.values().copied().collect())
                .unwrap_or_default();

            let mut input = PoseLayerStackInput {
                role: role_name,
                actor: actor_h,
                root: actor_snap.root,
                skel,
                posture,
                base_layers: &base_layers,
                pre_expr_ik_layer: pre_expr_layer,
                additive_layers: &additive_layers,
                pelvis_offset_m: pelvis_off,
                ik_pins: &pins,
                effectors: &effectors,
                reactive_layers: &[],
                facial_state: FacialArbitrationState::default(),
                facial_layers: &[],
            };
            let evaluate = if scene.shared_origin() && !base_layers.is_empty() {
                crate::pose_eval::evaluate_shared_origin_stack_into
            } else {
                evaluate_pose_layer_stack_into
            };
            if prepass {
                let pose = evaluate(&mut pose_scratch, &input);
                partners.insert(actor_h, ActorBodyVolume::from_rig_pose(&pose, skel));
                continue;
            }
            // A single unambiguous, measured grasp can opt in. Keep the
            // correction local to this frame and judge it through normal FK.
            let mut plans = probe_grips.iter().filter(|(key, grip)| {
                key.0 == actor_h && (grip.last_hand_entry_clearance_m.is_finite()
                    || releases.returning(*key, grip.source_bone_id))
            });
            let plan = match (preview, plans.next(), plans.next()) {
                (true, Some((key, grip)), None) if role_handles.values().any(|h| *h == key.1) => {
                    Some((*key, grip))
                }
                _ => None,
            };
            let corrected = plan.and_then(|(key, grip)| {
                crate::blend_clearance::refine_blended_arm(
                    &input, grip.source_bone_id, partners.get(&key.1)?, &expected_contacts, Some(grip),
                )
            });
            if let Some(layer) = &corrected {
                input.pre_expr_ik_layer = Some(layer);
            }
            let mut pose = evaluate(&mut pose_scratch, &input);
            if let (Some(node), Some((key, grip))) = (terminal, plan) {
                if let Some(delta) = releases.correction(
                    key, grip.source_bone_id, node, node_elapsed, &input, &pose,
                ) {
                    let mut layers = additive_layers.clone();
                    layers.push(delta);
                    pose = evaluate(
                        &mut pose_scratch,
                        &PoseLayerStackInput {
                            additive_layers: &layers,
                            facial_state: input.facial_state.clone(),
                            ..input
                        },
                    );
                }
            }
            if let Some(trace) = contact_trace.as_mut().filter(|_| is_playing) {
                trace.record(scene_id, &node_id, tick, &runner, &pose, &input, &snap, config.stage1_ik_layer);
                if let Some((stages, index)) = runner.entry_probe.as_ref().and_then(|p| {
                    let hash = p.clip_hashes.get(&actor_h)?;
                    let index = active_layers.get(&actor_h)?.iter()
                        .filter(|(_, layer)| !config.stage1_ik_layer || !layer.additive)
                        .position(|(key, _)| key == hash)?;
                    Some((p.layers.get(&actor_h)?, index))
                }) {
                    if let Some(base) = input.base_layers.get(index) {
                        // Preserve all other active layers in the audit's clip-hash order.
                        let mut layers = input.base_layers.to_vec();
                        let frames = stages.iter().chain(std::iter::once(&base.overrides)).map(|layer| {
                            layers[index].overrides.clone_from(layer);
                            let intermediate = evaluate(&mut pose_scratch, &PoseLayerStackInput {
                                base_layers: &layers,
                                pre_expr_ik_layer: None,
                                additive_layers: &[],
                                ik_pins: &[],
                                effectors: &[],
                                facial_state: input.facial_state.clone(),
                                ..input
                            });
                            ActorBodyVolume::from_rig_pose(&intermediate, skel)
                        }).collect::<Vec<_>>();
                        entry_frames.push(frames);
                    }
                }
            }
            // Pole flips on limbs the island solver drove: the elbow / knee bend plane reversing
            // between consecutive poses (same node and posture, both clearly bent).
            let continuous = prev_poses.get(&actor_h).is_some_and(|(nid, p, _, _)| {
                *nid == node_id && *p == posture
            });
            let root_rot_inv = input.root.rotation_quat().normalize().conjugate();
            for pin in &mut pose.ik_pins_applied {
                if !pin.pre_expr_ik {
                    continue;
                }
                let key = (actor_h, pin.limb as u32);
                let normal = layer_limb_bend_normal(&pose.bones, pin.limb).map(|n| root_rot_inv * n);
                if let (Some(n), Some(prev)) = (normal, prev_pre_expr_bend.get(&key)) {
                    pin.pole_flip_detected = continuous && n.dot(*prev) < 0.0;
                }
                match normal {
                    Some(n) => {
                        prev_pre_expr_bend.insert(key, n);
                    }
                    None => {
                        prev_pre_expr_bend.remove(&key);
                    }
                }
            }
            prev_pre_expr_bend.retain(|&(a, limb), _| {
                a != actor_h
                    || pose
                        .ik_pins_applied
                        .iter()
                        .any(|p| p.pre_expr_ik && p.limb as u32 == limb)
            });
            let vol = ActorBodyVolume::from_rig_pose(&pose, skel);

            // Hand holding a corridor probe vs the opening's entry plane, on the solved pose.
            for ((src_h, ..), grip) in &probe_grips {
                hand_clearance_depth_clamped |= *src_h == actor_h && grip.depth_clamped;
                if *src_h != actor_h {
                    continue;
                }
                let Some(&(_, hand_tf)) =
                    pose.bones.iter().find(|(id, _)| *id == grip.source_bone_id)
                else {
                    continue;
                };
                // Like IK tracking error, only judged once the probe effector has blended in and
                // the solved hand tracks its commanded pose within the IK budget: otherwise the
                // animation or an out-of-reach arm, not the grasp, places the hand (that miss is
                // the IK check's to report). Only `Full6DoF` commands a whole hand pose; the
                // other modes leave the roll about the aligned axis free (the island solver uses
                // that freedom), so for them the commanded quantity is the grip point itself.
                let tracks = active_effectors
                    .get(&actor_h)
                    .and_then(|m| m.get(&grip.source_bone_id))
                    .is_some_and(|e| {
                        let hand_p = hand_tf.position_vec3();
                        // Default mode keeps the historical commanded-hand gate for every mode.
                        let miss_m = if !config.stage1_ik_layer
                            || e.align_mode == EffectorAlignMode::Full6DoF
                        {
                            let rot = (e.target_rot.unwrap_or(glam::Quat::IDENTITY)
                                * e.source_rot_local.conjugate())
                            .normalize();
                            (e.target_world - rot * e.source_offset_local).distance(hand_p)
                        } else {
                            (hand_p + hand_tf.rotation_quat() * e.source_offset_local)
                                .distance(e.target_world)
                        };
                        e.position_weight >= 0.85
                            && miss_m * 1000.0 <= config.budgets.max_ik_error_mm
                    });
                if !tracks {
                    continue;
                }
                if let Some(c) =
                    grip.clearance_for_hand_pose(hand_tf.position_vec3(), hand_tf.rotation_quat())
                {
                    let c_mm = c * 1000.0;
                    #[cfg(test)]
                    judged_gaps_mm.insert((actor_h, grip.source_bone_id), c_mm);
                    min_hand_entry_clearance_mm =
                        Some(min_hand_entry_clearance_mm.map_or(c_mm, |m: f32| m.min(c_mm)));
                }
            }

            let gp = ground_penetration_mm(&vol, 0.0);
            if gp > max_ground_pen_mm {
                max_ground_pen_mm = gp;
            }
            tick_max_ground = tick_max_ground.max(gp);

            if is_playing {
                for pin in &pose.ik_pins_applied {
                    // Only enforce strict pin tracking error once the weight curve reaches contact
                    // (ramp-in/ramp-out ticks intentionally blend away from the target).
                    if pin_tracking_error_judged(pin) {
                        judged_ik_pin_samples += 1;
                        tick_max_ik_err = tick_max_ik_err.max(pin.error_mm);
                        max_ik_err_mm = max_ik_err_mm.max(pin.error_mm);
                    }
                    tick_peak_contact = tick_peak_contact.max(pin.weight);
                    if pin.weight > 0.05 && pin.pole_flip_detected {
                        pole_flips += 1;
                    }
                }
                let max_knee = *role_max_knee.get(role_name).unwrap_or(&45.0);
                evaluate_pose_rom(
                    tick,
                    &pose,
                    max_knee,
                    &config.budgets,
                    &mut rom_violations,
                    &mut rom_violation_count,
                );

                // Velocity spikes, loop-seam discontinuity, and foot skate inside continuous node.
                if let Some((prev_nid, prev_posture, prev_el, prev_pose)) = prev_poses.get(&actor_h)
                {
                    let wrapped = node_spec.is_some_and(|n| n.looping)
                        && prev_nid == &node_id
                        && node_elapsed + 1e-4 < *prev_el;
                    if prev_nid == &node_id && *prev_posture == posture {
                        let mut frame_rot_diff_deg = 0.0f32;
                        let mut frame_pos_diff_mm = 0.0f32;
                        for (i, &(_, cur_tf)) in pose.bones.iter().enumerate() {
                            if let Some(&(_, prev_tf)) = prev_pose.bones.get(i) {
                                let ang_deg = prev_tf
                                    .rotation_quat()
                                    .angle_between(cur_tf.rotation_quat())
                                    .to_degrees();
                                let pos_mm = (cur_tf.position_vec3() - prev_tf.position_vec3())
                                    .length()
                                    * 1000.0;
                                if ang_deg.is_finite() {
                                    frame_rot_diff_deg = frame_rot_diff_deg.max(ang_deg);
                                }
                                if pos_mm.is_finite() {
                                    frame_pos_diff_mm = frame_pos_diff_mm.max(pos_mm);
                                }
                            }
                        }
                        if wrapped {
                            max_loop_seam_deg = max_loop_seam_deg.max(frame_rot_diff_deg);
                            max_loop_seam_mm = max_loop_seam_mm.max(frame_pos_diff_mm);
                        } else {
                            let vel = frame_rot_diff_deg / dt;
                            if vel.is_finite() {
                                tick_max_vel = tick_max_vel.max(vel);
                                max_ang_vel_deg_s = max_ang_vel_deg_s.max(vel);
                            }
                        }

                        let role_is_kneeling = role_node_is_kneeling
                            .get(&(node_id.clone(), role_name.clone()))
                            .copied()
                            .unwrap_or(false);
                        let root_was_warped = prev_root_warped.contains(&actor_h)
                            || root_warped_this_tick.contains(&actor_h);
                        if !wrapped
                            && !role_is_kneeling
                            && !root_was_warped
                            && matches!(
                                posture,
                                PostureState::Standing | PostureState::Wall | PostureState::Seated
                            )
                        {
                            let heel_m = skel.heel_offset_mm as f32 / 1000.0;
                            for foot_id in [SKEL_L_FOOT, SKEL_R_FOOT] {
                                if let (Some(p_now), Some(p_prev)) = (
                                    bone_pos(&pose.bones, foot_id),
                                    bone_pos(&prev_pose.bones, foot_id),
                                ) {
                                    if p_now.z <= heel_m + 0.035 && p_prev.z <= heel_m + 0.035 {
                                        let skate = (p_now.x - p_prev.x).hypot(p_now.y - p_prev.y)
                                            * 1000.0
                                            / dt;
                                        if skate.is_finite() {
                                            max_foot_skate_mm_s = max_foot_skate_mm_s.max(skate);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            prev_poses.insert(actor_h, (node_id.clone(), posture, node_elapsed, pose.clone()));
            poses.push(pose);
            volumes.push(vol);
        }
        if let (Some(trace), [va, vb]) =
            (contact_trace.as_mut().filter(|_| is_playing && shared_take.is_some()), volumes.as_slice())
        {
            if let [a, b] = entry_frames.as_slice() {
                for (i, stage) in ["sampled", "inertialized", "guard", "floor", "blend", "torso_guard", "paired"].iter().enumerate() {
                    trace.record_entry(tick, stage, &a[i], &b[i]);
                }
            }
            trace.record_entry(tick, "final", va, vb);
        }
        prev_root_warped = root_warped_this_tick;

        if let (Some(checks), Some(time)) = (&mut motion, sample_time) {
            let rate = checked_take.and_then(|n| n.clips.first()).map_or(1.0, |c| c.rate);
            checks.observe(tick, time, shared_step * rate, &poses);
        }

        // Export the exact poses observed above, independent of review stride,
        // collision geometry, sparse keyframes, or the audit verdict.
        if let Some(time) = sample_time.filter(|_| capture_valid) {
            if poses.len() != 2 || solved_take.last().is_some_and(|last| {
                last.tick + 1 != tick || last.clip_time_sec.is_none_or(|previous| time <= previous)
            }) {
                capture_valid = false;
            } else {
                solved_take.push(AuditKeyFrame {
                    #[cfg(test)]
                    effector_weights: BTreeMap::new(),
                    #[cfg(test)]
                    judged_gaps_mm: BTreeMap::new(),
                    tick,
                    clip_time_sec: Some(time),
                    time_sec: snap.sim_time_sec as f32,
                    node_id: node_id.clone(),
                    reason: String::new(),
                    poses: poses.clone(),
                    volumes: Vec::new(),
                    penetrations: Vec::new(),
                });
            }
        }

        // Pairwise body-volume penetrations and hovering pinned hands.
        let mut tick_penetrations: Vec<PenetrationSample> = Vec::new();
        for i in 0..volumes.len() {
            for j in (i + 1)..volumes.len() {
                tick_penetrations.extend(check_actor_pair_penetrations(
                    &volumes[i],
                    &volumes[j],
                    &expected_contacts,
                ));
            }
        }
        tick_penetrations.sort_by(|a, b| b.depth_mm.total_cmp(&a.depth_mm));

        for pen in &tick_penetrations {
            if pen.expected {
                if pen.allowed_squish_mm.is_finite() {
                    max_expected_squish_mm = max_expected_squish_mm.max(pen.depth_mm);
                    if pen.allowed_squish_mm < config.budgets.max_expected_contact_squish_mm
                        && pen.depth_mm > pen.allowed_squish_mm
                        && max_rule_squish_excess
                            .as_ref()
                            .is_none_or(|(_, prev_depth, _)| pen.depth_mm > *prev_depth)
                    {
                        max_rule_squish_excess = Some((
                            format!(
                                "{}.{} <-> {}.{}",
                                pen.role_a, pen.part_a, pen.role_b, pen.part_b
                            ),
                            pen.depth_mm,
                            pen.allowed_squish_mm,
                        ));
                    }
                }
                tick_peak_contact = tick_peak_contact.max(1.0 + pen.depth_mm * 0.01);
            } else {
                max_unexpected_pen_mm = max_unexpected_pen_mm.max(pen.depth_mm);
            }
        }

        if is_playing {
            if let Some(n) = node_spec {
                for pin in &n.ik_pins {
                    if pin.target_kind != IkTargetKind::RoleBone {
                        continue;
                    }
                    let slot = ik_limb_to_slot(pin.limb);
                    let active_w = role_handles
                        .get(&pin.source_role)
                        .and_then(|h| active_ik.get(h))
                        .and_then(|m| m.get(&(slot as u32)))
                        .map_or(0.0, |&(_, _, _, w)| w);
                    if active_w >= 0.80 {
                        if let (Some(sv), Some(dv)) = (
                            volumes.iter().find(|v| v.role == pin.source_role),
                            pin.target_role
                                .as_deref()
                                .and_then(|tr| volumes.iter().find(|v| v.role == tr)),
                        ) {
                            let gap = pin_hover_gap_mm(
                                sv,
                                dv,
                                slot,
                                pin.target_bone.as_deref(),
                                pack_id,
                                &snapshot,
                            );
                            max_hover_gap_mm = max_hover_gap_mm.max(gap);
                        }
                    }
                }
            }
            if active_windows.iter().any(|w| w.kind == ActionWindowKind::Hit) {
                tick_peak_contact = tick_peak_contact.max(1.5);
            }
        }

        if config.capture_keyframes {
            let make_kf = |reason: &str| AuditKeyFrame {
                #[cfg(test)]
                effector_weights: active_effectors
                    .iter()
                    .flat_map(|(&actor, targets)| {
                        targets.iter().map(move |(&id, e)| ((actor, id), e.position_weight))
                    })
                    .collect(),
                #[cfg(test)]
                judged_gaps_mm: judged_gaps_mm.clone(),
                tick,
                clip_time_sec: sample_time.filter(|_| config.review_frames),
                time_sec: snap.sim_time_sec as f32,
                node_id: node_id.clone(),
                reason: reason.to_string(),
                poses: poses.clone(),
                volumes: volumes.clone(),
                penetrations: tick_penetrations.clone(),
            };

            // Samples are depth-sorted. Score and label the same contact, and
            // only use a permitted one until an unexpected contact exists.
            let unexpected = tick_penetrations.iter().find(|p| !p.expected);
            if let Some(pen) = unexpected.or_else(|| tick_penetrations.first()) {
                let flag = |kind| FlaggedTick {
                    kind,
                    tick,
                    time_sec: snap.sim_time_sec as f32,
                    node_id: node_id.clone(),
                    value: pen.depth_mm,
                    detail: format!(
                        "{}.{} <-> {}.{}",
                        pen.role_a, pen.part_a, pen.role_b, pen.part_b
                    ),
                };
                if !pen.expected
                    && pen.depth_mm > config.budgets.max_unexpected_penetration_mm
                    && first_over_budget.is_none()
                {
                    first_over_budget = Some((
                        flag(AuditFlagKind::FirstUnexpectedPenetrationOverBudget),
                        make_kf("first_unexpected_penetration_over_budget"),
                    ));
                }
                let wins = match (worst_was_expected, pen.expected) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => worst_pen_frame.as_ref().is_none_or(|(f, _)| pen.depth_mm > f.value),
                };
                if pen.depth_mm > 0.0 && wins {
                    worst_was_expected = pen.expected;
                    worst_pen_frame = Some((
                        flag(AuditFlagKind::WorstPenetration),
                        make_kf("worst_penetration"),
                    ));
                }
            }

            if tick_max_ik_err > 0.0
                && worst_ik_frame
                    .as_ref()
                    .is_none_or(|(f, _)| tick_max_ik_err > f.value)
            {
                worst_ik_frame = Some((
                    FlaggedTick {
                        kind: AuditFlagKind::WorstIkError,
                        tick,
                        time_sec: snap.sim_time_sec as f32,
                        node_id: node_id.clone(),
                        value: tick_max_ik_err,
                        detail: format!("max IK error {tick_max_ik_err:.2} mm"),
                    },
                    make_kf("worst_ik_error"),
                ));
            }

            if tick_peak_contact > 0.0
                && peak_contact_frame
                    .as_ref()
                    .is_none_or(|(f, _)| tick_peak_contact > f.value)
            {
                peak_contact_frame = Some((
                    FlaggedTick {
                        kind: AuditFlagKind::PeakContactOrHit,
                        tick,
                        time_sec: snap.sim_time_sec as f32,
                        node_id: node_id.clone(),
                        value: tick_peak_contact,
                        detail: "peak IK contact / Hit window".to_string(),
                    },
                    make_kf("peak_contact_or_hit"),
                ));
            }

            if tick_max_vel > 0.0
                && worst_vel_frame
                    .as_ref()
                    .is_none_or(|(f, _)| tick_max_vel > f.value)
            {
                worst_vel_frame = Some((
                    FlaggedTick {
                        kind: AuditFlagKind::WorstVelocitySpike,
                        tick,
                        time_sec: snap.sim_time_sec as f32,
                        node_id: node_id.clone(),
                        value: tick_max_vel,
                        detail: format!("peak bone angular velocity {tick_max_vel:.1} deg/s"),
                    },
                    make_kf("worst_velocity_spike"),
                ));
            }

            if tick_max_ground > 0.0
                && worst_ground_frame
                    .as_ref()
                    .is_none_or(|(f, _)| tick_max_ground > f.value)
            {
                worst_ground_frame = Some((
                    FlaggedTick {
                        kind: AuditFlagKind::WorstGroundPenetration,
                        tick,
                        time_sec: snap.sim_time_sec as f32,
                        node_id: node_id.clone(),
                        value: tick_max_ground,
                        detail: format!("ground penetration {tick_max_ground:.2} mm"),
                    },
                    make_kf("worst_ground_penetration"),
                ));
            }

            let stride = config.sample_stride_ticks.max(1);
            let review_sample = config.review_frames && sample_time.is_some();
            let boundary = review_sample && (!review_started || shared_playback.completed);
            review_started |= review_sample;
            let sampled = tick == 1 || tick % stride == 0 || boundary;
            if sampled {
                sampled_frames.push(make_kf("sampled"));
            }
            // Preserve the first excess and the latest peak for each check. Share
            // frames between checks, and drop superseded peaks.
            if let Some(checks) = motion.as_ref().filter(|m| review_sample && m.references_tick(tick)) {
                check_frames.retain(|&t, _| checks.references_tick(t));
                if !sampled {
                    check_frames.insert(tick, make_kf("motion_check"));
                }
            }
        }
    }

    let b = &config.budgets;
    let mut issues = Vec::new();
    if let Some(tick) = shared_playback.first_gap {
        let alignment = if scene.shared_origin() { "shared_origin" } else { "paired playback" };
        issues.push(format!("{alignment} missing fresh paired poses or clock gap at tick {tick}"));
    }
    if scene.shared_origin() && !shared_playback.completed {
        if let Some(reason) = clips.and_then(|lib| crate::runner::check_shared_clips(lib, pack_id, scene).err()) {
            issues.push(reason.to_owned());
            if let (Some(lib), Some(take), Some(hands)) = (clips, shared_take, hands) {
                for binding in &take.clips {
                    let Some(path) = binding.bclip_path.as_deref() else { continue };
                    let Some((_, clip)) = lib.pin_scoped(pack_id, path) else { continue };
                    let Some((side, _)) = hands.marker(&binding.role) else { continue };
                    if let Some(id) = crate::shared_fit::invalid_track(&clip, side) {
                        let name = backlot_bridge::bones::bone_id_to_name(id).unwrap_or("unknown bone");
                        issues.push(format!("{} ({path}) missing or invalid rotation track for {name}", binding.role));
                    }
                }
            }
        }
        issues.push("shared_origin pair did not play both motion tracks through the take".to_string());
    }
    if max_unexpected_pen_mm > b.max_unexpected_penetration_mm {
        issues.push(format!(
            "unexpected penetration {max_unexpected_pen_mm:.1} mm > {:.1} mm",
            b.max_unexpected_penetration_mm
        ));
    }
    if max_expected_squish_mm > b.max_expected_contact_squish_mm {
        issues.push(format!(
            "expected contact squish {max_expected_squish_mm:.1} mm > {:.1} mm",
            b.max_expected_contact_squish_mm
        ));
    }
    if let Some((pair_desc, depth_mm, limit_mm)) = max_rule_squish_excess {
        issues.push(format!(
            "contact rule squish {pair_desc} = {depth_mm:.1} mm > {limit_mm:.1} mm"
        ));
    }
    if max_hover_gap_mm > b.max_hovering_pin_gap_mm {
        issues.push(format!(
            "hovering IK pin gap {max_hover_gap_mm:.1} mm > {:.1} mm",
            b.max_hovering_pin_gap_mm
        ));
    }
    if max_ground_pen_mm > b.max_foot_ground_penetration_mm {
        issues.push(format!(
            "ground penetration {max_ground_pen_mm:.1} mm > {:.1} mm",
            b.max_foot_ground_penetration_mm
        ));
    }
    if max_ik_err_mm > b.max_ik_error_mm {
        issues.push(format!(
            "IK tracking error {max_ik_err_mm:.1} mm > {:.1} mm",
            b.max_ik_error_mm
        ));
    }
    if !b.allow_pole_flips && pole_flips > 0 {
        issues.push(format!("{pole_flips} IK pole flip(s) detected"));
    }
    if max_ang_vel_deg_s > b.max_angular_velocity_deg_s {
        issues.push(format!(
            "angular velocity spike {max_ang_vel_deg_s:.1} deg/s > {:.1} deg/s",
            b.max_angular_velocity_deg_s
        ));
    }
    if max_loop_seam_deg > b.max_loop_seam_deg || max_loop_seam_mm > b.max_loop_seam_mm {
        issues.push(format!(
            "loop seam discontinuity ({max_loop_seam_deg:.1} deg, {max_loop_seam_mm:.1} mm)"
        ));
    }
    if max_foot_skate_mm_s > b.max_foot_skate_mm_s {
        issues.push(format!(
            "foot skate {max_foot_skate_mm_s:.1} mm/s > {:.1} mm/s",
            b.max_foot_skate_mm_s
        ));
    }
    if rom_violation_count > 0 {
        issues.push(format!("{rom_violation_count} joint ROM violation(s)"));
    }
    if let Some(c) = min_hand_entry_clearance_mm.filter(|c| *c < 0.0) {
        issues.push(format!(
            "hand holding the probe reaches {:.1} mm past the opening's entry plane",
            -c
        ));
    }

    let mut flagged_ticks = Vec::new();
    let mut keyframes = sampled_frames;
    keyframes.extend(check_frames.into_values());
    let mut seen_ticks: BTreeSet<TickId> = keyframes.iter().map(|k| k.tick).collect();

    for opt in [
        worst_pen_frame,
        worst_ik_frame,
        peak_contact_frame,
        worst_vel_frame,
        worst_ground_frame,
        first_over_budget,
    ]
    .into_iter()
    .flatten()
    {
        flagged_ticks.push(opt.0);
        if seen_ticks.insert(opt.1.tick) {
            keyframes.push(opt.1);
        }
    }
    keyframes.sort_by_key(|k| k.tick);

    if !capture_valid || !shared_playback.completed || shared_playback.first_gap.is_some() {
        solved_take.clear();
    }
    let motion_checks = motion.map(|m| m.finish(&shared_playback)).unwrap_or_default();
    issues.extend(motion_checks.iter().filter_map(|c| c.issue.clone()));
    AuditPairResult {
        solved_take,
        paired_fit,
        motion_checks,
        contact_trace,
        initiator_build: init_build.label.clone(),
        target_build: targ_label.to_string(),
        passed: issues.is_empty(),
        ticks_simulated,
        max_unexpected_penetration_mm: max_unexpected_pen_mm,
        max_expected_contact_squish_mm: max_expected_squish_mm,
        max_hovering_pin_gap_mm: max_hover_gap_mm,
        max_foot_ground_penetration_mm: max_ground_pen_mm,
        max_ik_error_mm: max_ik_err_mm,
        judged_ik_pin_samples,
        pole_flips,
        max_angular_velocity_deg_s: max_ang_vel_deg_s,
        max_loop_seam_deg,
        max_loop_seam_mm,
        max_foot_skate_mm_s,
        rom_violations,
        rom_violation_count,
        flagged_ticks,
        keyframes,
        issues,
        min_hand_to_entry_clearance_mm: min_hand_entry_clearance_mm,
        hand_clearance_depth_clamped,
    }
}

/// Audit a single [`SceneSpec`] across the height/build stress matrix defined by `config.mode`.
pub fn audit_scene(
    packs: &[PackManifest],
    pack_id: &str,
    scene: &SceneSpec,
    clips: Option<&BclipLibrary>,
    config: &AuditConfig,
) -> AuditSceneResult {
    let profile = resolve_scene_profile(scene, config.profile);
    let builds = canonical_audit_builds();
    let mut pairs = if scene.roles.len() <= 1 {
        let mut solo = Vec::new();
        for (i, b) in builds.iter().enumerate() {
            let _ = b;
            solo.push(audit_single_pair(
                packs,
                pack_id,
                scene,
                profile,
                clips,
                &builds[i],
                None,
                false,
                config,
            ));
        }
        solo
    } else {
        build_matrix_pairs(config.mode)
            .into_iter()
            .enumerate()
            .map(|(index, (i, j))| {
                audit_single_pair(
                    packs,
                    pack_id,
                    scene,
                    profile,
                    clips,
                    &builds[i],
                    Some(&builds[j]),
                    config.solved_pair == Some(index + 1),
                    config,
                )
            })
            .collect()
    };

    if config.entry_ablation.is_some() {
        // Preserve measured issues separately from diagnostic eligibility.
        for pair in &mut pairs {
            pair.passed = false;
        }
    }
    let total_pairs = pairs.len();
    let passed_pairs = pairs.iter().filter(|p| p.passed).count();
    let worst = |f: fn(&AuditPairResult) -> f32| -> f32 {
        pairs.iter().map(f).fold(0.0f32, f32::max)
    };

    AuditSceneResult {
        entry_ablation: config.entry_ablation.filter(|_| scene.shared_origin()),
        pack_id: pack_id.to_string(),
        scene_id: scene.id.clone(),
        profile,
        passed: config.entry_ablation.is_none() && passed_pairs == total_pairs,
        total_pairs,
        passed_pairs,
        worst_unexpected_penetration_mm: worst(|p| p.max_unexpected_penetration_mm),
        worst_expected_contact_squish_mm: worst(|p| p.max_expected_contact_squish_mm),
        worst_hovering_pin_gap_mm: worst(|p| p.max_hovering_pin_gap_mm),
        worst_foot_ground_penetration_mm: worst(|p| p.max_foot_ground_penetration_mm),
        worst_ik_error_mm: worst(|p| p.max_ik_error_mm),
        worst_angular_velocity_deg_s: worst(|p| p.max_angular_velocity_deg_s),
        worst_loop_seam_deg: worst(|p| p.max_loop_seam_deg),
        worst_foot_skate_mm_s: worst(|p| p.max_foot_skate_mm_s),
        total_pole_flips: pairs.iter().map(|p| p.pole_flips).sum(),
        total_rom_violations: pairs.iter().map(|p| p.rom_violation_count).sum(),
        min_hand_to_entry_clearance_mm: pairs
            .iter()
            .filter_map(|p| p.min_hand_to_entry_clearance_mm)
            .reduce(f32::min),
        pairs,
        stage1_ik_layer: config.stage1_ik_layer,
        canonical_pelvis: config.stage1_ik_layer && config.canonical_pelvis,
        blend_clearance: config.stage1_ik_layer && config.blend_clearance,
    }
}

/// Offline prop-socket / `prop_attach` consistency issue detected by [`audit_prop_contracts`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropContractIssue {
    pub pack_id: String,
    pub code: String,
    pub field: String,
    pub message: String,
    pub hint: String,
}

fn hand_side_from_bone_name(bone_name: &str) -> Option<HandSide> {
    let bid = resolve_bone_id(bone_name);
    if bid == SKEL_L_HAND || bid == PH_L_HAND {
        Some(HandSide::Left)
    } else if bid == SKEL_R_HAND || bid == PH_R_HAND {
        Some(HandSide::Right)
    } else {
        None
    }
}

fn point_to_line_dist_m(p: Vec3, line_origin: Vec3, line_dir_unit: Vec3) -> f32 {
    let d = p - line_origin;
    (d - line_dir_unit * d.dot(line_dir_unit)).length()
}

fn point_to_segment_dist_m(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq <= 1e-10 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn parse_kf_vec3(params: &BTreeMap<String, toml::Value>, key: &str) -> Option<[f32; 3]> {
    let arr = params.get(key)?.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let mut out = [0.0f32; 3];
    for (i, v) in arr.iter().enumerate() {
        let f = v.as_float().or_else(|| v.as_integer().map(|n| n as f64))? as f32;
        if !f.is_finite() {
            return None;
        }
        out[i] = f;
    }
    Some(out)
}

fn parse_kf_f32(params: &BTreeMap<String, toml::Value>, key: &str, default: f32) -> f32 {
    params
        .get(key)
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)))
        .map_or(default, |v| v as f32)
}

fn euler_xyz_deg_to_quat(deg: [f32; 3]) -> Quat {
    let [rx, ry, rz] = deg;
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return Quat::IDENTITY;
    }
    Quat::from_euler(EulerRot::XYZ, rx.to_radians(), ry.to_radians(), rz.to_radians()).normalize()
}

/// Audit prop-socket radius declarations and manual `offset_local` / `prop_attach` offsets
/// against calibrated `PH_{L,R}_Hand` / [`backlot_bridge::PropGeometry`] contracts.
pub fn audit_prop_contracts(packs: &[PackManifest]) -> Vec<PropContractIssue> {
    const MAX_RADIUS_DIFF_MM: f32 = 5.0;
    const MAX_AXIS_TO_PH_MM: f32 = 15.0;
    const MAX_GRIP_ERR_MM: f32 = 10.0;

    let mut issues = Vec::new();

    for pack in packs {
        let pack_id = &pack.pack.id;

        struct ExplicitPropAttach<'a> {
            scene_id: &'a str,
            node_id: &'a str,
            kf_idx: usize,
            prop: &'a str,
            bone_name: &'a str,
            offset: [f32; 3],
            rot_deg: [f32; 3],
            uses_sockets: Vec<String>,
        }

        let mut explicit_attaches: Vec<ExplicitPropAttach<'_>> = Vec::new();
        for scene in &pack.scenes {
            for node in &scene.nodes {
                for (kf_idx, kf) in node.keyframes.iter().enumerate() {
                    if kf.kind != KeyframeKind::PropAttach {
                        continue;
                    }
                    if kf.params.get("detach").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    let prop = kf
                        .params
                        .get("prop")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if prop.is_empty() {
                        continue;
                    }
                    let bone_name = kf
                        .params
                        .get("bone")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("SKEL_R_Hand");
                    let offset = parse_kf_vec3(&kf.params, "offset").unwrap_or([
                        parse_kf_f32(&kf.params, "offset_x", 0.0),
                        parse_kf_f32(&kf.params, "offset_y", 0.0),
                        parse_kf_f32(&kf.params, "offset_z", 0.0),
                    ]);
                    let rot_deg = parse_kf_vec3(&kf.params, "rot_deg").unwrap_or([0.0; 3]);
                    let has_manual_pose = Vec3::from_array(offset).length_squared() >= 1e-8
                        || rot_deg.iter().any(|a| a.is_finite() && a.abs() > 1e-3);
                    if !has_manual_pose {
                        continue;
                    }
                    let uses_sockets: Vec<String> = node
                        .all_contact_anchors()
                        .filter(|a| a.source_role == kf.role)
                        .filter_map(|a| a.source_bone.clone())
                        .collect();
                    explicit_attaches.push(ExplicitPropAttach {
                        scene_id: &scene.id,
                        node_id: &node.id,
                        kf_idx,
                        prop,
                        bone_name,
                        offset,
                        rot_deg,
                        uses_sockets,
                    });
                }
            }
        }

        for (sock_name, socket) in &pack.sockets {
            let has_prop_decl = socket.prop_model.is_some() || socket.grasp_archetype.is_some();
            if !has_prop_decl {
                continue;
            }
            let matching_attaches: Vec<&ExplicitPropAttach<'_>> = explicit_attaches
                .iter()
                .filter(|ea| {
                    ea.uses_sockets.iter().any(|s| s == sock_name)
                        || socket.prop_model.as_deref() == Some(ea.prop)
                })
                .collect();
            if socket.prop_dimensions_m.is_none() && matching_attaches.is_empty() {
                continue;
            }

            let prop_name = socket.prop_model.as_deref().unwrap_or(sock_name.as_str());
            let prop_geom = build_prop_geometry_for_socket(Some(socket), None, prop_name);

            // 1. Check base/grip station radius (segment_radii_m[0] if non-empty, else entry_radius_m)
            // against PropGeometry.radius_m when prop_dimensions_m is declared.
            if socket.prop_dimensions_m.is_some() {
                let authored = if let Some(&base_r) = socket.segment_radii_m.first() {
                    Some(("segment_radii_m[0]", base_r))
                } else {
                    socket.entry_radius_m.map(|r| ("entry_radius_m", r))
                };
                if let Some((rad_field, authored_r)) = authored {
                    if authored_r.is_finite() {
                        let diff_mm = (authored_r - prop_geom.radius_m).abs() * 1000.0;
                        if diff_mm > MAX_RADIUS_DIFF_MM {
                            issues.push(PropContractIssue {
                                pack_id: pack_id.clone(),
                                code: "E1008".to_string(),
                                field: format!("{pack_id}:sockets.{sock_name}.{rad_field}"),
                                message: format!(
                                    "socket `{sock_name}` {rad_field}={authored_r:.4}m disagrees with prop `{prop_name}` PropGeometry.radius_m={:.4}m by {diff_mm:.1}mm (> {MAX_RADIUS_DIFF_MM:.1}mm)",
                                    prop_geom.radius_m
                                ),
                                hint: "Align `segment_radii_m[0]` (or `entry_radius_m` when `segment_radii_m` is empty) with `prop_dimensions_m`.".to_string(),
                            });
                        }
                    }
                }
            }

            // 2. Check manual socket.offset_local and manual prop_attach.offset against palm-seated PH_{L,R}_Hand geometry.
            let Some(side) = hand_side_from_bone_name(&socket.parent_bone) else {
                continue;
            };
            let side_sign = if side == HandSide::Left { 1.0_f32 } else { -1.0_f32 };
            let req = GraspRequest {
                side,
                archetype: socket.grasp_archetype.unwrap_or(prop_geom.default_grasp),
                prop: prop_geom.clone(),
                hand_scale: 1.0,
                grip_pressure: 0.78,
                has_four_phalanx_fingers: true,
            };
            let (palm_origin_sock, palm_rot_sock) = compute_palm_seated_prop_pose_with_station(
                &req,
                &socket.segment_radii_m,
                None,
                socket.grip_station_fraction,
                socket.tip_station_m,
            );
            let grasp_out = synthesize_grasp_with_station(
                &req,
                None,
                &socket.segment_radii_m,
                None,
                socket.grip_station_fraction,
                socket.tip_station_m,
            );
            let ph_pos = resolve_ph_pos_in_hand(side_sign, 1.0, None);
            let ph_rot = resolve_ph_rot_in_hand(None);
            let palm_origin_hand = ph_pos + ph_rot * Vec3::from_array(palm_origin_sock);
            let palm_rot_hand = (ph_rot * palm_rot_sock).normalize();
            let palm_centroid_hand =
                palm_origin_hand + palm_rot_hand * Vec3::from_array(prop_geom.pivot_offset_local);
            let palm_axis_hand = (palm_rot_hand * Vec3::from_array(prop_geom.principal_axis_local))
                .normalize_or(Vec3::NEG_Y);
            let palm_tip_hand = Vec3::from_array(grasp_out.prop_tip_offset_in_hand_m);
            let grip_station_r = socket
                .segment_radii_m
                .first()
                .copied()
                .filter(|r| r.is_finite() && *r > 1e-4)
                .unwrap_or(prop_geom.radius_m);
            let grip_frac = socket.grip_station_fraction.unwrap_or(0.42).clamp(0.0, 1.0);
            let palm_grip_pt =
                palm_centroid_hand + palm_axis_hand * ((grip_frac - 0.5) * prop_geom.length_m);

            let sock_off = Vec3::from_array(socket.offset_local);
            if sock_off.is_finite() && sock_off.length_squared() >= 1e-8 {
                let parent_id = resolve_bone_id(&socket.parent_bone);
                let manual_tip_hand = if parent_id == PH_L_HAND || parent_id == PH_R_HAND {
                    ph_pos + ph_rot * sock_off
                } else {
                    sock_off
                };
                let axis_err_mm =
                    point_to_line_dist_m(manual_tip_hand, palm_centroid_hand, palm_axis_hand)
                        * 1000.0;
                let tip_delta_mm = manual_tip_hand.distance(palm_tip_hand) * 1000.0;
                let prop_axis_to_ph_hand_mm = axis_err_mm.max(tip_delta_mm);
                let implied_base = manual_tip_hand - palm_axis_hand * prop_geom.length_m;
                let ph_dist_m = point_to_segment_dist_m(ph_pos, implied_base, manual_tip_hand);
                let prop_grip_to_ph_hand_error_mm =
                    (ph_dist_m - grip_station_r).max(0.0) * 1000.0;
                if prop_axis_to_ph_hand_mm > MAX_AXIS_TO_PH_MM
                    || prop_grip_to_ph_hand_error_mm > MAX_GRIP_ERR_MM
                {
                    issues.push(PropContractIssue {
                        pack_id: pack_id.clone(),
                        code: "E1008".to_string(),
                        field: format!("{pack_id}:sockets.{sock_name}.offset_local"),
                        message: format!(
                            "socket `{sock_name}` manual offset_local conflicts with palm-seated PH hand geometry (prop_axis_to_ph_hand_mm={prop_axis_to_ph_hand_mm:.1}mm, prop_grip_to_ph_hand_error_mm={prop_grip_to_ph_hand_error_mm:.1}mm)"
                        ),
                        hint: "Omit `offset_local` (set `[0, 0, 0]`) when `prop_dimensions_m` is specified so `SceneRunner` derives the calibrated tip pose automatically.".to_string(),
                    });
                }
            }

            for attach in matching_attaches {
                let attach_bone_id = resolve_bone_id(attach.bone_name);
                let off_v = Vec3::from_array(attach.offset);
                let rot_q = euler_xyz_deg_to_quat(attach.rot_deg);
                let (centroid_hand, rot_hand) =
                    if attach_bone_id == PH_L_HAND || attach_bone_id == PH_R_HAND {
                        (ph_pos + ph_rot * off_v, (ph_rot * rot_q).normalize())
                    } else {
                        (off_v, rot_q)
                    };
                let axis_hand = (rot_hand * Vec3::from_array(prop_geom.principal_axis_local))
                    .normalize_or(Vec3::NEG_Y);
                let half_len = 0.5 * prop_geom.length_m;
                let seg_a = centroid_hand - axis_hand * half_len;
                let seg_b = centroid_hand + axis_hand * half_len;
                let prop_axis_to_ph_hand_mm =
                    point_to_segment_dist_m(palm_grip_pt, seg_a, seg_b) * 1000.0;
                let ph_axis_dist_m = point_to_segment_dist_m(ph_pos, seg_a, seg_b);
                let prop_grip_to_ph_hand_error_mm =
                    (ph_axis_dist_m - grip_station_r).max(0.0) * 1000.0;
                if prop_axis_to_ph_hand_mm > MAX_AXIS_TO_PH_MM
                    || prop_grip_to_ph_hand_error_mm > MAX_GRIP_ERR_MM
                {
                    issues.push(PropContractIssue {
                        pack_id: pack_id.clone(),
                        code: "E1008".to_string(),
                        field: format!(
                            "{pack_id}:{}.{}.keyframes[{}].params.offset",
                            attach.scene_id, attach.node_id, attach.kf_idx
                        ),
                        message: format!(
                            "scene `{}` node `{}` prop_attach `{}` manual offset conflicts with palm-seated PH hand geometry (prop_axis_to_ph_hand_mm={prop_axis_to_ph_hand_mm:.1}mm, prop_grip_to_ph_hand_error_mm={prop_grip_to_ph_hand_error_mm:.1}mm)",
                            attach.scene_id, attach.node_id, attach.prop
                        ),
                        hint: "Omit manual `offset`/`rot_deg` on `prop_attach` keyframes (or align to `compute_palm_seated_prop_pose_with_station`) so the prop seats cleanly in `PH_{L,R}_Hand`.".to_string(),
                    });
                }
            }
        }
    }

    issues
}

/// Audit all scenes across `packs`, auto-loading `.bclip` files from `config.pack_base_dirs`
/// when `clips` is `None`.
pub fn audit_pack_set(
    packs: &[PackManifest],
    clips: Option<&BclipLibrary>,
    config: &AuditConfig,
) -> AuditReport {
    let owned_lib = if clips.is_none() && !config.pack_base_dirs.is_empty() {
        let mut lib = BclipLibrary::new();
        for pack in packs {
            if let Some(dir) = config.pack_base_dirs.get(&pack.pack.id) {
                let clips_dir = pack.assets.clips_dir.as_deref().unwrap_or("clips");
                let _ = lib.load_dir_for_pack(&pack.pack.id, dir, clips_dir);
            }
        }
        Some(lib)
    } else {
        None
    };
    let effective_clips = clips.or(owned_lib.as_ref());

    let mut scenes = Vec::new();
    for pack in packs {
        for scene in &pack.scenes {
            scenes.push(audit_scene(
                packs,
                &pack.pack.id,
                scene,
                effective_clips,
                config,
            ));
        }
    }

    let total_scenes = scenes.len();
    let total_pairs: usize = scenes.iter().map(|s| s.total_pairs).sum();
    let passed_pairs: usize = scenes.iter().map(|s| s.passed_pairs).sum();
    let failed_pairs = total_pairs.saturating_sub(passed_pairs);
    let prop_issues = audit_prop_contracts(packs);

    AuditReport {
        entry_ablation: config.entry_ablation,
        mode: config.mode,
        budgets: config.budgets.clone(),
        passed: config.entry_ablation.is_none() && failed_pairs == 0 && prop_issues.is_empty(),
        total_scenes,
        total_pairs,
        passed_pairs,
        failed_pairs,
        scenes,
        stage1_ik_layer: config.stage1_ik_layer,
        canonical_pelvis: config.stage1_ik_layer && config.canonical_pelvis,
        blend_clearance: config.stage1_ik_layer && config.blend_clearance,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        bclip::{fnv1a_64, Bclip, BclipHeader, BclipTrack, BCLIP_VERSION},
        manifest::parse_manifest_toml,
        pose_eval::evaluate_actor_rig_pose_with_effectors,
    };
    use backlot_bridge::bones::SKEL_SPINE3 as BONE_SPINE3;

    fn paired_take_fixture() -> (PackManifest, BclipLibrary) {
        let pack = parse_manifest_toml(r#"
schema_version = 2
[pack]
id = "test.origin"
name = "Origin"
version = "1.0.0"
[bone_masks.shared_origin_full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
[[scenes]]
id = "pair"
display_name = "Pair"
entry_node = "take"
tags = ["shared_origin"]
allowed_anchors = ["open_ground"]
[scenes.approach]
capture_radius_m = 1.25
pair_align_facing = false
[[scenes.roles]]
slot = "a"
[[scenes.roles]]
slot = "b"
[[scenes.nodes]]
id = "take"
duration_sec = 0.30
looping = false
[scenes.nodes.postures.a]
posture = "standing"
anchor_slot = "open_ground"
[scenes.nodes.postures.b]
posture = "kneeling"
anchor_slot = "open_ground"
[[scenes.nodes.clips]]
rate = 2.0
blend_in_sec = 0.0
role = "a"
bclip_path = "a.bclip"
bone_mask = "shared_origin_full_body"
[[scenes.nodes.clips]]
rate = 2.0
blend_in_sec = 0.0
role = "b"
bclip_path = "b.bclip"
bone_mask = "shared_origin_full_body"
"#).unwrap();
        let mut clips = BclipLibrary::new();
        for (path, y, yaw) in [("a.bclip", -0.5, std::f32::consts::PI), ("b.bclip", 0.5, 0.0)] {
            let clip = Bclip {
                header: BclipHeader {
                    version: BCLIP_VERSION,
                    flags: BclipFlags::TPOSE_REFERENCE,
                    fps: 30,
                    bone_count: 1,
                    frame_count: 19,
                    marker_count: 0,
                    reserved: 0,
                    duration_ms: 600,
                    clip_id_hash: fnv1a_64(path.as_bytes()),
                },
                tracks: vec![BclipTrack {
                    bone_id: backlot_bridge::bones::SKEL_PELVIS,
                    translations: Some(vec![[0.0, y, 0.0]; 19]),
                    rotations: Some(vec![Quat::from_rotation_z(yaw).to_array(); 19]),
                }],
                root_motion: None,
                markers: Vec::new(),
            };
            clips.insert_for_pack("test.origin", path, Arc::new(clip));
        }
        (pack, clips)
    }

    #[test]
    fn motion_expect_one_pass_of_facing_and_looping_pairs() {
        let text = r#"
schema_version = 1
pack_id = "test.origin"
scene_id = "pair"
[[rotation]]
id = "neutral"
role = "b"
bone = "SKEL_Head"
at_sec = 0.4
degrees_xyz = [0, 0, 0]
tolerance_deg = 0.1
[[plant]]
id = "foot"
role = "a"
bone = "SKEL_L_Foot"
from_sec = 0.2
to_sec = 0.5
max_drift_mm = 1000.0
"#;
        for (facing, looping) in [(true, false), (false, true), (true, true)] {
            let (mut pack, mut clips) = paired_take_fixture();
            let mask = pack.bone_masks.remove("shared_origin_full_body").unwrap();
            pack.bone_masks.insert("full".into(), mask);
            let scene = &mut pack.scenes[0];
            scene.tags.clear();
            scene.approach.pair_align_facing = facing;
            let node = &mut scene.nodes[0];
            node.looping = looping;
            for binding in &mut node.clips {
                binding.bone_mask = "full".into();
                binding.anim_clip = format!("turn_{}", binding.role);
                binding.blend_out_sec = 0.;
                let path = binding.bclip_path.as_deref().unwrap();
                let mut clip = (**clips.get_for_pack(Some("test.origin"), path).unwrap()).clone();
                if looping {
                    clip.header.flags |= BclipFlags::LOOPING;
                }
                clip.tracks[0].bone_id = backlot_bridge::bones::SKEL_HEAD;
                clip.tracks[0].translations = None;
                clips.insert_for_pack("test.origin", path, Arc::new(clip));
            }
            let packs = [pack];
            let parse = |s: &str| MotionExpectations::parse(s, &packs, &clips);
            if !facing {
                assert!(parse(text).unwrap_err().contains("pair_align_facing = true"));
                continue;
            }
            for invalid in [
                text.replace("at_sec = 0.4", "at_sec = 0.6"),
                text.replace("to_sec = 0.5", "to_sec = 0.61"),
                text.replace("from_sec = 0.2", "from_sec = -0.1"),
            ] {
                assert!(parse(&invalid).unwrap_err().contains("[0, 0.6)"));
            }
            let cfg = AuditConfig { motion: Some(parse(text).unwrap()), fps: 60, ..Default::default() };
            let report = audit_pack_set(&packs, Some(&clips), &cfg);
            for pair in &report.scenes[0].pairs {
                let checks = &pair.motion_checks;
                assert_eq!(checks.len(), 2);
                assert!(checks.iter().all(|c| c.passed), "{facing} {looping}: {checks:?} {:?}", pair.issues);
                assert_eq!(checks[1].sample_count, 10);
            }
        }
    }

    #[test]
    fn solved_take_selects_one_dense_pair_without_changing_sparse_review() {
        let (pack, clips) = paired_take_fixture();
        let packs = [pack];
        let mut cfg = AuditConfig {
            review_frames: true,
            sample_stride_ticks: 1000,
            ..AuditConfig::default()
        };
        let baseline = audit_pack_set(&packs, Some(&clips), &cfg);
        cfg.solved_pair = Some(5);
        let mut report = audit_pack_set(&packs, Some(&clips), &cfg);
        let pairs = &mut report.scenes[0].pairs;
        let frames = std::mem::take(&mut pairs[4].solved_take);
        assert_eq!(frames.len(), 18);
        assert!(frames[0].tick > 1);
        assert!((frames[0].clip_time_sec.unwrap() - 2.0 / 60.0).abs() < 1e-5);
        assert_eq!(frames.last().unwrap().clip_time_sec, Some(0.60));
        assert!(frames.windows(2).all(|w| w[1].tick == w[0].tick + 1));
        assert!(frames.iter().all(|f| f.poses.len() == 2 && f.volumes.is_empty() && f.penetrations.is_empty()));
        for frame in [&frames[0], frames.last().unwrap()] {
            let sparse = pairs[4].keyframes.iter().find(|kf| kf.tick == frame.tick).unwrap();
            assert_eq!(frame.poses, sparse.poses);
        }
        assert_eq!(report, baseline);
        let variant = crate::contact_diagnostics::EntryAblation::Off;
        let diagnostic = audit_pack_set(&packs, Some(&clips), &AuditConfig {
            entry_ablation: Some(variant),
            ..cfg.clone()
        });
        assert_eq!(serde_json::to_value(&diagnostic).unwrap()["entry_ablation"], "off");
        assert!(!diagnostic.passed);
        assert_eq!(diagnostic.passed_pairs, 0);
        assert_eq!(diagnostic.failed_pairs, diagnostic.total_pairs);
        assert_eq!(diagnostic.scenes[0].entry_ablation, Some(variant));
        assert!(!diagnostic.scenes[0].passed);
        assert!(diagnostic.scenes[0].pairs.iter().all(|pair| !pair.passed));
        let truncated = audit_pack_set(&packs, None, &cfg);
        assert!(truncated.scenes[0].pairs[4].solved_take.is_empty());
    }

    #[test]
    fn shared_origin_coverage_latches_a_missing_pose_or_clock_even_after_recovery() {
        for (clock, fresh) in [(Some(0.2), false), (None, true), (Some(0.3), true)] {
            let mut coverage = SharedPlayback::default();
            coverage.observe(1, Some(0.0), 0.4, 0.1, false, false);
            coverage.observe(2, Some(0.1), 0.4, 0.1, false, true);
            assert_eq!(coverage.first_gap, None);
            coverage.observe(3, clock, 0.4, 0.1, false, fresh);
            coverage.observe(4, Some(0.3), 0.4, 0.1, false, true);
            assert_eq!(coverage.first_gap, Some(3));
        }
    }

    #[test]
    fn shared_origin_completion_requires_both_layers_on_the_clamped_endpoint() {
        for fresh in [false, true] {
            let mut coverage = SharedPlayback::default();
            coverage.observe(1, Some(0.06), 0.10, 0.06, false, true);
            assert!(!coverage.completed);
            coverage.observe(2, Some(0.10), 0.10, 0.06, false, fresh);
            assert_eq!(coverage.completed, fresh);
            assert_eq!(coverage.first_gap, (!fresh).then_some(2));
        }
    }

    #[test]
    fn shared_origin_refresh_uses_last_applied_root_without_advancing_time() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut snap = WorldSnapshot::with_capacity(1, 64, 1, 1);
        bridge.capture_snapshot(1, &mut snap);
        let clock = snap.sim_time_sec;
        let moves = [0.1, 0.2].map(|x| StampedCommand {
            issued_tick: 1,
            command: SceneCommand::SetActorRootTransform {
                actor, position: [x, 0.0, 0.0], rotation: Quat::from_rotation_z(x).to_array(),
                no_offset: true,
            },
        });
        bridge.execute_commands(1, &moves);
        assert_ne!(snap.actors[0].root, bridge.actor_root(actor).unwrap());
        crate::pose_eval::refresh_mock_pose_roots(&bridge, &mut snap);
        assert_eq!(snap.actors[0].root, bridge.actor_root(actor).unwrap());
        assert_eq!(snap.actors[0].root.position[0], 0.2);
        assert_eq!(snap.sim_time_sec, clock);
    }

    #[test]
    fn canonical_builds_and_matrix_counts_match_spec() {
        let builds = canonical_audit_builds();
        assert_eq!(builds.len(), 5);
        assert_eq!(build_matrix_pairs(AuditMatrixMode::Fast).len(), 7);
        assert_eq!(build_matrix_pairs(AuditMatrixMode::Full).len(), 25);
    }

    #[test]
    fn audit_pack_set_runs_cleanly_on_sample_anim_pack_in_fast_mode() {
        let sample = include_str!("../../../templates/sample-anim-pack/manifest.toml");
        let pack = parse_manifest_toml(sample).unwrap();
        let report = audit_pack_set(&[pack], None, &AuditConfig::default());

        assert_eq!(report.mode, AuditMatrixMode::Fast);
        assert_eq!(report.total_scenes, 2);
        assert_eq!(report.total_pairs, 14);
        assert_eq!(report.scenes[0].scene_id, "cqc_wall_pin");
        assert_eq!(report.scenes[0].profile, AuditSceneProfile::Grapple);
        assert_eq!(report.scenes[1].scene_id, "cqc_punch_combo");
        assert_eq!(report.scenes[1].profile, AuditSceneProfile::Strike);

        for scene in &report.scenes {
            assert_eq!(scene.pairs.len(), 7);
            assert!(scene.worst_unexpected_penetration_mm.is_finite());
            assert!(scene.worst_expected_contact_squish_mm.is_finite());
            assert!(scene.worst_foot_ground_penetration_mm.is_finite());
            assert!(scene.worst_ik_error_mm.is_finite());
            assert!(scene.worst_angular_velocity_deg_s.is_finite());
            assert!(scene.worst_foot_skate_mm_s.is_finite());
            for pair in &scene.pairs {
                assert!(pair.ticks_simulated > 60);
                assert!(!pair.flagged_ticks.is_empty(), "expected flagged ticks");
                assert!(!pair.keyframes.is_empty(), "expected sampled/worst keyframes");
                assert!(pair.keyframes.iter().all(|kf| kf.poses.len() == 2 && kf.volumes.len() == 2));
            }
        }
    }

    #[test]
    fn audit_passes_clean_standoff_and_flags_bad_overlap_and_loop_seam() {
        let clean_toml = r#"
schema_version = 1
[pack]
id = "test.audit-clean"
name = "Clean Standoff"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "standoff_idle"
display_name = "Standoff Idle"
entry_node = "idle"
[scenes.approach]
capture_radius_m = 0.85

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "idle"
duration_sec = 0.6
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@clean"
  anim_clip = "idle_a"
  bone_mask = "full"
"#;
        let clean_pack = parse_manifest_toml(clean_toml).unwrap();
        let clean_report = audit_pack_set(&[clean_pack], None, &AuditConfig::default());
        assert!(clean_report.passed, "clean standoff should pass all pairs: {clean_report:?}");

        // Deliberate loop-seam jump (90 deg between frame 0 and frame N-1) + severe chest overlap via contact_anchor.
        let bad_toml = r#"
schema_version = 1
[pack]
id = "test.audit-bad"
name = "Bad Scene"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "bad_loop"
display_name = "Bad Loop"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.45

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
looping = true
contact_anchor = { source_role = "initiator", target_role = "target", kind = "pelvis_to_pelvis", offset_local = [0.0, 0.30, 0.0] }
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "clips/bad.bclip"
"#;
        let bad_pack = parse_manifest_toml(bad_toml).unwrap();
        let bad_clip = Arc::new(Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::LOOPING,
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 500,
                clip_id_hash: fnv1a_64(b"bad"),
            },
            tracks: vec![BclipTrack {
                bone_id: BONE_SPINE3,
                translations: None,
                rotations: Some(vec![
                    Quat::IDENTITY.to_array(),
                    Quat::from_rotation_x(std::f32::consts::FRAC_PI_2).to_array(),
                ]),
            }],
            root_motion: None,
            markers: vec![],
        });
        let mut lib = BclipLibrary::new();
        lib.insert_for_pack("test.audit-bad", "clips/bad.bclip", bad_clip);
        let bad_report = audit_pack_set(&[bad_pack], Some(&lib), &AuditConfig::default());
        assert!(!bad_report.passed);
        assert!(bad_report.scenes[0].worst_loop_seam_deg > 80.0);
        assert!(bad_report.scenes[0].worst_unexpected_penetration_mm > 50.0);
    }

    #[test]
    fn audit_scene_contact_rules_allow_deliberate_pelvis_overlap_while_flagging_forearm_clip() {
        let base_toml = |extra_node_lines: &str, profile_toml: &str| -> String {
            format!(
                r#"
schema_version = 1
[pack]
id = "test.contact-audit"
name = "Contact Audit"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

{profile_toml}

[[scenes]]
id = "pelvis_embrace"
display_name = "Pelvis Embrace"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.25

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
contact_anchor = {{ source_role = "initiator", target_role = "target", kind = "pelvis_to_pelvis", offset_local = [0.0, -0.11, 0.0] }}
{extra_node_lines}
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@audit"
  anim_clip = "hold_a"
  bone_mask = "full"
"#
            )
        };

        let mut cfg = AuditConfig {
            mode: AuditMatrixMode::Fast,
            initial_separation_m: 0.25,
            ..Default::default()
        };
        cfg.budgets.max_expected_contact_squish_mm = 45.0;
        let avg_pair_cfg = AuditConfig {
            mode: AuditMatrixMode::Fast,
            initial_separation_m: 0.25,
            ..Default::default()
        };

        // 1. By default / Forbid, deliberate pelvis<->pelvis overlap at -0.11m fails audit.
        let forbid_pack = parse_manifest_toml(&base_toml(
            r#"contact_rules = [{ part_a = "pelvis", part_b = "pelvis", mode = "forbid" }]"#,
            "",
        ))
        .unwrap();
        let forbid_res = audit_scene(
            std::slice::from_ref(&forbid_pack),
            "test.contact-audit",
            &forbid_pack.scenes[0],
            None,
            &avg_pair_cfg,
        );
        assert!(
            !forbid_res.passed && forbid_res.worst_unexpected_penetration_mm > 15.0,
            "forbidding pelvis<->pelvis on overlapping contact_anchor must fail audit: {forbid_res:?}"
        );

        // 2. With contact_profile allowing close-embrace overlap on `* <-> *`, audit passes!
        let profile_toml = r#"
[contact_profiles.pelvis_embrace]
rules = [
  { part_a = "*", part_b = "*", mode = "allow_overlap" },
]
"#;
        let allow_pack =
            parse_manifest_toml(&base_toml(r#"contact_profile = "pelvis_embrace""#, profile_toml))
                .unwrap();
        let allow_res = audit_scene(
            std::slice::from_ref(&allow_pack),
            "test.contact-audit",
            &allow_pack.scenes[0],
            None,
            &cfg,
        );
        // Check specifically the 5'10" Average -> 5'10" Average pair (index 6 in Fast mode):
        let avg_pair = allow_res
            .pairs
            .iter()
            .find(|p| p.initiator_build.contains("Average") && p.target_build.contains("Average"))
            .unwrap();
        assert!(
            avg_pair.passed,
            "AllowOverlap profile must pass deliberate pelvis/torso overlap without triggering max_expected_contact_squish_mm: {avg_pair:?}"
        );
        assert!(
            avg_pair.max_expected_contact_squish_mm <= cfg.budgets.max_expected_contact_squish_mm,
            "AllowOverlap (!is_finite allowed_squish_mm) must not inflate max_expected_contact_squish_mm: {}",
            avg_pair.max_expected_contact_squish_mm
        );
        // Verify AuditSceneResult with AllowOverlap round-trips through JSON cleanly:
        let json = serde_json::to_string(&allow_res).unwrap();
        let roundtrip: AuditSceneResult = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip.passed_pairs, allow_res.passed_pairs);

        // 3. Now add a forearm-clipping bclip override (right arm rotated forward + inward across partner's belly)
        // WITH AllowOverlap on `* <-> *` EXCEPT `Forbid` on `r_forearm <-> belly`, and verify the forearm<->belly clip STILL fails!
        let clip_pack_toml = r#"
schema_version = 1
[pack]
id = "test.forearm-clip"
name = "Forearm Clip"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[bone_masks.arm]
mode = "override"
bones = ["SKEL_R_UpperArm", "SKEL_R_Forearm", "SKEL_R_Hand"]
include_children = false

[contact_profiles.pelvis_only]
rules = [
  { part_a = "*", part_b = "*", mode = "allow_overlap" },
]

[[scenes]]
id = "pelvis_plus_clip"
display_name = "Pelvis Plus Clip"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.35

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 0.4
contact_profile = "pelvis_only"
contact_rules = [
  { part_a = "r_forearm", part_b = "belly", mode = "forbid" },
]
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "arm"
  bclip_path = "clips/arm_clip.bclip"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#;
        let clip_pack = parse_manifest_toml(clip_pack_toml).unwrap();
        let clip_rot = (Quat::from_rotation_y(-0.65) * Quat::from_rotation_x(-1.15)).to_array();
        let arm_clip = Arc::new(Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 400,
                clip_id_hash: fnv1a_64(b"arm_clip"),
            },
            tracks: vec![BclipTrack {
                bone_id: SKEL_R_UPPER_ARM,
                translations: None,
                rotations: Some(vec![clip_rot, clip_rot]),
            }],
            root_motion: None,
            markers: vec![],
        });
        let mut lib = BclipLibrary::new();
        lib.insert_for_pack("test.forearm-clip", "clips/arm_clip.bclip", arm_clip);
        let clip_cfg = AuditConfig {
            mode: AuditMatrixMode::Fast,
            initial_separation_m: 0.30,
            ..Default::default()
        };
        let clip_res = audit_scene(
            std::slice::from_ref(&clip_pack),
            "test.forearm-clip",
            &clip_pack.scenes[0],
            Some(&lib),
            &clip_cfg,
        );
        assert!(
            !clip_res.passed && clip_res.worst_unexpected_penetration_mm > 15.0,
            "even with pelvis/torso AllowOverlap, a forearm/hand clip into partner torso must still fail audit: {clip_res:?}"
        );
        for pair in &clip_res.pairs {
            let first = pair.flagged_ticks.iter().find(|f| {
                f.kind == AuditFlagKind::FirstUnexpectedPenetrationOverBudget
            });
            let budget = clip_cfg.budgets.max_unexpected_penetration_mm;
            assert_eq!(first.is_some(), pair.max_unexpected_penetration_mm > budget);
            for flag in pair.flagged_ticks.iter().filter(|f| matches!(
                f.kind, AuditFlagKind::FirstUnexpectedPenetrationOverBudget
                    | AuditFlagKind::WorstPenetration
            )) {
                if pair.max_unexpected_penetration_mm == 0.0 {
                    continue;
                }
                let frame = pair.keyframes.iter().find(|k| k.tick == flag.tick).unwrap();
                let p = frame.penetrations.iter().find(|p| !p.expected).unwrap();
                assert_eq!(flag.value, p.depth_mm);
                assert_eq!(flag.detail, format!(
                    "{}.{} <-> {}.{}", p.role_a, p.part_a, p.role_b, p.part_b
                ));
                if flag.kind == AuditFlagKind::WorstPenetration {
                    assert_eq!(flag.value, pair.max_unexpected_penetration_mm);
                } else {
                    assert!(flag.value > budget);
                    assert!(pair.keyframes.iter().filter(|k| k.tick < flag.tick).all(|k| {
                        k.penetrations.iter().all(|p| p.expected || p.depth_mm <= budget)
                    }));
                }
            }
        }
        let has_forearm_or_hand_clip = clip_res.pairs.iter().any(|p| {
            p.keyframes.iter().any(|kf| {
                kf.penetrations.iter().any(|pen| {
                    !pen.expected
                        && (pen.part_a.contains("forearm") || pen.part_a.contains("hand"))
                        && (pen.part_b == "belly" || pen.part_b == "chest")
                })
            })
        });
        assert!(
            has_forearm_or_hand_clip,
            "expected unexpected forearm/hand vs belly/chest penetration sample: {clip_res:?}"
        );
    }

    #[test]
    fn audit_scene_handles_bone_to_bone_sockets_and_allow_overlap_cleanly() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.bone-to-bone-audit"
name = "Bone To Bone Audit"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvis_front]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.10, 0.0]
proxy_part = "pelvis"

[sockets.chest_target]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.14, 0.0]
proxy_part = "chest"

[[scenes]]
id = "socket_embrace"
display_name = "Socket Embrace"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.25

[[scenes.roles]]
slot = "initiator"
max_knee_flex_deg = 85.0
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
contact_anchor = { source_role = "initiator", target_role = "target", kind = "bone_to_bone", source_bone = "pelvis_front", target_bone = "pelvis_front" }
contact_rules = [
  { part_a = "*", part_b = "*", mode = "allow_overlap" },
]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@socket"
  anim_clip = "hold_a"
  bone_mask = "full"
  blend_in_sec = 0.25
  blend_out_sec = 0.0
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "chest_target"
  offset_local = [0.0, 0.0, 0.0]
  weight_curve = [[0.0, 0.0], [0.25, 1.0], [0.5, 1.0]]
"#,
        )
        .unwrap();

        let cfg = AuditConfig {
            mode: AuditMatrixMode::Fast,
            initial_separation_m: 0.25,
            ..Default::default()
        };
        let res = audit_scene(
            std::slice::from_ref(&pack),
            "test.bone-to-bone-audit",
            &pack.scenes[0],
            None,
            &cfg,
        );
        assert!(
            res.passed,
            "bone_to_bone + [sockets] + allow_overlap audit must pass cleanly: {res:?}"
        );
        assert_eq!(res.passed_pairs, res.total_pairs);
        assert!(res.worst_unexpected_penetration_mm <= 15.0);
        assert!(res.worst_hovering_pin_gap_mm <= 65.0);
    }

    /// Single-pair hand-goal scene (right hand pinned to the partner's chest socket).
    pub(super) fn hand_goal_pack() -> PackManifest {
        parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.stage1-hand-goal"
name = "Stage-1 Hand Goal"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.chest_target]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.14, 0.0]
proxy_part = "chest"

[[scenes]]
id = "hand_on_chest"
display_name = "Hand On Chest"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.25

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 1.0
contact_rules = [
  { part_a = "*", part_b = "*", mode = "allow_overlap" },
]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@stage1"
  anim_clip = "hold_a"
  bone_mask = "full"
  blend_in_sec = 0.25
  blend_out_sec = 0.0
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "chest_target"
  offset_local = [0.0, 0.0, 0.0]
  weight_curve = [[0.0, 0.0], [0.25, 1.0], [1.0, 1.0]]
"#,
        )
        .unwrap()
    }

    fn keyframe_pins(res: &AuditSceneResult) -> Vec<EvaluatedIkPin> {
        res.pairs
            .iter()
            .flat_map(|p| &p.keyframes)
            .flat_map(|k| &k.poses)
            .flat_map(|pose| pose.ik_pins_applied.iter().cloned())
            .filter(|pin| pin.limb == LimbSlot::RightHand)
            .collect()
    }

    #[test]
    fn stage1_ik_mode_evaluates_hand_goal_from_the_island_layer_and_default_does_not() {
        let pack = hand_goal_pack();
        let run = |stage1_ik_layer: bool| {
            let cfg = AuditConfig {
                mode: AuditMatrixMode::Fast,
                initial_separation_m: 0.35,
                sample_stride_ticks: 2,
                stage1_ik_layer,
                ..Default::default()
            };
            audit_scene(std::slice::from_ref(&pack), "test.stage1-hand-goal", &pack.scenes[0], None, &cfg)
        };

        let off = run(false);
        let off_again = run(false);
        assert!(!off.stage1_ik_layer);
        assert_eq!(off, off_again, "default mode must stay deterministic");
        let off_pins = keyframe_pins(&off);
        assert!(off.pairs.iter().any(|pair| pair.judged_ik_pin_samples > 0));
        assert!(!off_pins.is_empty(), "the hand pin must be evaluated");
        assert!(
            off_pins.iter().all(|p| !p.pre_expr_ik),
            "default mode drops the Stage-1 layer and solves the pin offline"
        );

        let on = run(true);
        assert!(on.stage1_ik_layer);
        let on_pins = keyframe_pins(&on);
        assert!(
            on_pins.iter().any(|p| p.pre_expr_ik),
            "stage-1 mode must measure the hand pin on the island solver's layer"
        );
        assert_ne!(
            off.pairs.iter().map(|p| &p.keyframes).collect::<Vec<_>>(),
            on.pairs.iter().map(|p| &p.keyframes).collect::<Vec<_>>(),
            "the layer-driven poses must differ from the offline solve"
        );
    }

    #[test]
    fn stage1_layer_pin_error_is_judged_only_at_full_weight() {
        let pin = |weight: f32, pre_expr_ik: bool| EvaluatedIkPin {
            limb: LimbSlot::RightHand,
            target_world: [0.0; 3],
            pole_world: [0.0; 3],
            weight,
            error_mm: 100.0,
            bend_angle_deg: 30.0,
            hyperextension_clamped: false,
            pole_flip_detected: false,
            pre_expr_ik,
        };
        // Layer-driven pins: blend shortfall below full weight is not solver error.
        assert!(!pin_tracking_error_judged(&pin(0.87, true)));
        assert!(!pin_tracking_error_judged(&pin(0.998, true)));
        assert!(pin_tracking_error_judged(&pin(0.999, true)));
        assert!(pin_tracking_error_judged(&pin(1.0, true)));
        // Offline-solved pins keep the contact gate.
        assert!(!pin_tracking_error_judged(&pin(0.84, false)));
        assert!(pin_tracking_error_judged(&pin(0.85, false)));
        assert!(pin_tracking_error_judged(&pin(0.87, false)));
    }

    #[test]
    fn five_build_6dof_effector_stress_matrix_under_5mm_with_zero_violations() {
        use crate::ik::{
            clamp_local_rotation_swing_twist, default_joint_limit_for_bone, solve_multi_chain_ik,
            MultiChainIkConfig,
        };
        use crate::linter::lint_manifest;
        use backlot_bridge::bones::{BIPED_V1_PARENTS, SKEL_HEAD, SKEL_PELVIS, SKEL_SPINE3};

        let assert_zero_joint_limit_violations =
            |label: &str, root: TransformPod, bones: &[(u16, TransformPod)]| {
                for (i, &(bone_id, parent_id)) in BIPED_V1_PARENTS.iter().enumerate() {
                    let Some(limit) = default_joint_limit_for_bone(bone_id) else {
                        continue;
                    };
                    let p_rot = parent_id
                        .and_then(|pid| BIPED_V1_PARENTS.iter().position(|&(b, _)| b == pid))
                        .map_or(root.rotation_quat(), |pi| bones[pi].1.rotation_quat());
                    let local_q = (p_rot.conjugate() * bones[i].1.rotation_quat()).normalize();
                    let clamped = clamp_local_rotation_swing_twist(local_q, &limit);
                    let dot = local_q.dot(clamped).abs().min(1.0);
                    let angle_deg = (2.0 * dot.acos()).to_degrees();
                    assert!(
                        angle_deg < 0.1,
                        "{label}: joint {bone_id} violated swing-twist limit by {angle_deg:.3} deg"
                    );
                }
            };

        let builds = canonical_audit_builds();
        let pairs = build_matrix_pairs(AuditMatrixMode::Full);
        assert_eq!(pairs.len(), 25);

        for &(ia, ib) in &pairs {
            let skel_a = builds[ia].skeleton;
            let skel_b = builds[ib].skeleton;
            let root_a = TransformPod::from_glam(Vec3::new(0.0, 0.30, 0.0), glam::Quat::IDENTITY);
            let root_b = TransformPod::from_glam(
                Vec3::new(0.0, 0.0, 0.0),
                glam::Quat::from_rotation_z(std::f32::consts::PI),
            );

            // 1. Head-to-pelvis (kneeling initiator head -> target pelvis).
            let pose_a_kneel = evaluate_actor_rig_pose_with_effectors(
                "initiator",
                EntityHandle::new(1, 1),
                root_a,
                skel_a,
                PostureState::Kneeling,
                &[],
                [0.0; 3],
                &[],
                &[],
            );
            let pose_b_stand = evaluate_actor_rig_pose_with_effectors(
                "target",
                EntityHandle::new(2, 1),
                root_b,
                skel_b,
                PostureState::Standing,
                &[],
                [0.0; 3],
                &[],
                &[],
            );
            let b_pelvis = pose_b_stand
                .bones
                .iter()
                .find(|&&(id, _)| id == SKEL_PELVIS)
                .unwrap()
                .1;
            let head_eff = EffectorTarget {
                source_bone_id: SKEL_HEAD,
                source_offset_local: Vec3::new(0.0, -0.08, 0.0),
                source_rot_local: glam::Quat::IDENTITY,
                target_world: b_pelvis.position_vec3() + Vec3::new(0.0, 0.12, 0.0),
                target_rot: Some(glam::Quat::from_rotation_z(std::f32::consts::PI)),
                position_weight: 1.0,
                orientation_weight: 1.0,
                align_mode: EffectorAlignMode::AlignNormal,
            };
            let res_head = solve_multi_chain_ik(
                root_a,
                skel_a,
                &pose_a_kneel.bones,
                &[head_eff],
                &MultiChainIkConfig::default(),
            );
            assert!(
                res_head.max_effector_error_mm < 5.0,
                "head-to-pelvis ({} -> {}) error {} mm >= 5 mm",
                builds[ia].label,
                builds[ib].label,
                res_head.max_effector_error_mm
            );
            assert_zero_joint_limit_violations(
                &format!("head-to-pelvis ({} -> {})", builds[ia].label, builds[ib].label),
                root_a,
                &res_head.bones,
            );

            // 2. Chest-to-chest (standing initiator Spine3 -> target Spine3, Full6DoF).
            let pose_a_stand = evaluate_actor_rig_pose_with_effectors(
                "initiator",
                EntityHandle::new(1, 1),
                root_a,
                skel_a,
                PostureState::Standing,
                &[],
                [0.0; 3],
                &[],
                &[],
            );
            let a_chest = pose_a_stand
                .bones
                .iter()
                .find(|&&(id, _)| id == SKEL_SPINE3)
                .unwrap()
                .1;
            let b_chest = pose_b_stand
                .bones
                .iter()
                .find(|&&(id, _)| id == SKEL_SPINE3)
                .unwrap()
                .1;
            let chest_eff = EffectorTarget {
                source_bone_id: SKEL_SPINE3,
                source_offset_local: Vec3::ZERO,
                source_rot_local: glam::Quat::IDENTITY,
                target_world: Vec3::new(
                    b_chest.position[0],
                    b_chest.position[1] + 0.26,
                    a_chest.position[2],
                ),
                target_rot: Some(glam::Quat::IDENTITY),
                position_weight: 1.0,
                orientation_weight: 1.0,
                align_mode: EffectorAlignMode::Full6DoF,
            };
            let res_chest = solve_multi_chain_ik(
                root_a,
                skel_a,
                &pose_a_stand.bones,
                &[chest_eff],
                &MultiChainIkConfig {
                    iterations: 8,
                    ..Default::default()
                },
            );
            assert!(
                res_chest.max_effector_error_mm < 5.0,
                "chest-to-chest ({} -> {}) error {} mm >= 5 mm",
                builds[ia].label,
                builds[ib].label,
                res_chest.max_effector_error_mm
            );
            assert_zero_joint_limit_violations(
                &format!("chest-to-chest ({} -> {})", builds[ia].label, builds[ib].label),
                root_a,
                &res_chest.bones,
            );

            // 3. Grapple (6-DoF torso effector + both hands via evaluate_actor_rig_pose_with_effectors).
            let root_a_grapple =
                TransformPod::from_glam(Vec3::new(0.0, 0.35, 0.0), glam::Quat::IDENTITY);
            let grapple_chest_eff = EffectorTarget {
                source_bone_id: SKEL_SPINE3,
                source_offset_local: Vec3::ZERO,
                source_rot_local: glam::Quat::IDENTITY,
                target_world: b_chest.position_vec3() + Vec3::new(0.0, 0.30, 0.0),
                target_rot: Some(glam::Quat::IDENTITY),
                position_weight: 1.0,
                orientation_weight: 1.0,
                align_mode: EffectorAlignMode::Full6DoF,
            };
            let grapple_l_target = (b_chest.position_vec3() + Vec3::new(0.18, 0.05, 0.0)).to_array();
            let grapple_r_target = (b_chest.position_vec3() + Vec3::new(-0.18, 0.05, 0.0)).to_array();
            let grapple_pins = [
                (LimbSlot::LeftHand, grapple_l_target, [0.0; 3], 1.0),
                (LimbSlot::RightHand, grapple_r_target, [0.0; 3], 1.0),
            ];
            let pose_grapple = evaluate_actor_rig_pose_with_effectors(
                "initiator",
                EntityHandle::new(1, 1),
                root_a_grapple,
                skel_a,
                PostureState::Standing,
                &[],
                [0.0; 3],
                &grapple_pins,
                &[grapple_chest_eff],
            );
            for pin in &pose_grapple.ik_pins_applied {
                assert!(
                    pin.error_mm < 5.0,
                    "grapple ({} -> {}) limb {:?} error {} mm >= 5 mm",
                    builds[ia].label,
                    builds[ib].label,
                    pin.limb,
                    pin.error_mm
                );
                assert!(
                    !pin.pole_flip_detected,
                    "grapple ({} -> {}) limb {:?} had pole flip",
                    builds[ia].label,
                    builds[ib].label,
                    pin.limb
                );
            }
        }

        // End-to-end manifest + linter + SceneRunner + audit_scene with 6-DoF effectors.
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.effector-stress"
name = "Effector Stress"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.mouth_socket]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.07, -0.03]

[[scenes]]
id = "effector_grapple"
display_name = "Effector Grapple"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.35

[[scenes.roles]]
slot = "initiator"
yield_weight = 0.8
max_knee_flex_deg = 85.0
[[scenes.roles]]
slot = "target"
yield_weight = 0.2

[[scenes.nodes]]
id = "hold"
duration_sec = 0.6
contact_rules = [
  { part_a = "*", part_b = "*", mode = "allow_overlap" },
]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@eff"
  anim_clip = "hold_a"
  bone_mask = "full"
  blend_in_sec = 0.25
  blend_out_sec = 0.0
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "t@eff"
  anim_clip = "hold_b"
  bone_mask = "full"
  blend_in_sec = 0.25
  blend_out_sec = 0.0
  [[scenes.nodes.effectors]]
  source_role = "initiator"
  source_bone = "SKEL_R_Hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_L_UpperArm"
  align_mode = "align_normal"
  position_weight_curve = [[0.0, 0.0], [0.25, 0.0], [0.5, 1.0], [0.6, 1.0]]
  orientation_weight_curve = [[0.0, 0.0], [0.25, 0.0], [0.5, 1.0], [0.6, 1.0]]
  [[scenes.nodes.effectors]]
  source_role = "initiator"
  source_bone = "mouth_socket"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Head"
  offset_local = [0.0, -0.15, 0.0]
  align_mode = "full6_do_f"
  position_weight_curve = [[0.0, 0.0], [0.25, 0.0], [0.5, 1.0], [0.6, 1.0]]
  orientation_weight_curve = [[0.0, 0.0], [0.25, 0.0], [0.5, 1.0], [0.6, 1.0]]
"#,
        )
        .unwrap();
        let lint = lint_manifest(&pack);
        assert!(
            !lint.iter().any(|i| i.severity == crate::linter::LintSeverity::Error),
            "effector stress manifest must lint cleanly: {lint:?}"
        );
        let cfg = AuditConfig {
            mode: AuditMatrixMode::Full,
            initial_separation_m: 0.35,
            ..Default::default()
        };
        let audit = audit_scene(
            std::slice::from_ref(&pack),
            "test.effector-stress",
            &pack.scenes[0],
            None,
            &cfg,
        );
        assert_eq!(audit.total_pairs, 25);
        assert_eq!(audit.total_pole_flips, 0);
        assert_eq!(audit.total_rom_violations, 0);
        assert!(
            audit.worst_hovering_pin_gap_mm < 5.0,
            "expected < 5mm hovering pin gap, got {}",
            audit.worst_hovering_pin_gap_mm
        );
    }

    #[test]
    fn extreme_scale_multi_posture_and_garment_thickness_padding_stress() {
        use crate::body_proxy::{ground_penetration_mm, ActorBodyVolume};
        use crate::garment::{standard_garment_socket, GarmentRegistry, GarmentSlot, GarmentState};
        use crate::manifest::PostureState;
        use crate::pose_eval::{evaluate_actor_rig_pose, evaluate_pose_layer_stack_into, FacialArbitrationState, PoseEvalScratch, PoseLayerStackInput, PoseOverrideLayer};
        use backlot_bridge::bones::{solve_fk_world_bones_layered, SKEL_PELVIS};
        use backlot_bridge::BonePoseOverride;

        let avg = SkeletonMetrics::preset_average();
        let avg_bones = solve_fk_world_bones_layered(TransformPod::IDENTITY, avg, &[]);

        let derive_scaled_skel = |scale: f32| -> SkeletonMetrics {
            let scaled_bones: Vec<(u16, TransformPod)> = avg_bones
                .iter()
                .map(|&(id, tf)| {
                    let p = tf.position_vec3() * scale;
                    (id, TransformPod::from_glam(p, tf.rotation_quat()))
                })
                .collect();
            SkeletonMetrics::from_live_world_bones(TransformPod::IDENTITY, &scaled_bones)
        };

        let skel_085 = derive_scaled_skel(0.85);
        let skel_115 = derive_scaled_skel(1.15);
        assert!(skel_085.pelvis_height_mm < avg.pelvis_height_mm);
        assert!(skel_115.pelvis_height_mm > avg.pelvis_height_mm);

        let postures = [
            PostureState::Standing,
            PostureState::Kneeling,
            PostureState::Seated,
            PostureState::Prone,
            PostureState::Wall,
            PostureState::Elevated,
        ];

        // 1. Multi-posture ground clearance & proportional pelvis motion across 0.85x and 1.15x rigs.
        let mut scratch = PoseEvalScratch::default();
        let crouch_delta = PoseOverrideLayer {
            additive: false,
            weight: 1.0,
            overrides: vec![BonePoseOverride {
                bone_id: SKEL_PELVIS,
                local_translation: Some([0.0, 0.0, -0.15]),
                local_rotation: None,
                local_scale: None,
                weight: 1.0,
            }],
        };

        for (label, skel) in [("0.85x", skel_085), ("1.15x", skel_115)] {
            for posture in postures {
                let pose = evaluate_actor_rig_pose(
                    "initiator",
                    EntityHandle::new(1, 1),
                    TransformPod::IDENTITY,
                    skel,
                    posture,
                    &[],
                    [0.0; 3],
                    &[],
                );
                let vol = ActorBodyVolume::from_rig_pose(&pose, skel);
                let gp = ground_penetration_mm(&vol, 0.0);
                assert!(
                    gp <= 1.0,
                    "{label} {posture:?} penetrated ground by {gp:.2}mm"
                );
            }

            let base_standing = evaluate_pose_layer_stack_into(
                &mut scratch,
                &PoseLayerStackInput {
                    role: "initiator",
                    actor: EntityHandle::new(1, 1),
                    root: TransformPod::IDENTITY,
                    skel,
                    posture: PostureState::Standing,
                    base_layers: &[],
                    pre_expr_ik_layer: None,
                    additive_layers: &[],
                    pelvis_offset_m: [0.0; 3],
                    ik_pins: &[],
                    effectors: &[],
                    reactive_layers: &[],
                    facial_state: FacialArbitrationState::default(),
                    facial_layers: &[],
                },
            );
            let crouched = evaluate_pose_layer_stack_into(
                &mut scratch,
                &PoseLayerStackInput {
                    role: "initiator",
                    actor: EntityHandle::new(1, 1),
                    root: TransformPod::IDENTITY,
                    skel,
                    posture: PostureState::Standing,
                    base_layers: std::slice::from_ref(&crouch_delta),
                    pre_expr_ik_layer: None,
                    additive_layers: &[],
                    pelvis_offset_m: [0.0; 3],
                    ik_pins: &[],
                    effectors: &[],
                    reactive_layers: &[],
                    facial_state: FacialArbitrationState::default(),
                    facial_layers: &[],
                },
            );
            let base_pz = bone_pos(&base_standing.bones, SKEL_PELVIS).unwrap().z;
            let crouch_pz = bone_pos(&crouched.bones, SKEL_PELVIS).unwrap().z;
            let expected_scale = (skel.pelvis_height_mm as f32 / avg.pelvis_height_mm as f32).clamp(0.5, 1.8);
            let actual_drop = base_pz - crouch_pz;
            assert!(
                (actual_drop - 0.15 * expected_scale).abs() < 0.02,
                "{label} crouch drop {actual_drop:.4}m did not scale by {expected_scale:.3}"
            );
        }

        // 2. GarmentState + garment_thickness_mm padding stress across slots and states.
        let mut garment_states = BTreeMap::new();
        for (slot, state, thickness_mm) in [
            (GarmentSlot::Outerwear, GarmentState::Worn, 24.0_f32),
            (GarmentSlot::Top, GarmentState::Open, 12.0_f32),
            (GarmentSlot::Bottom, GarmentState::Displaced, 18.0_f32),
            (GarmentSlot::UnderBottom, GarmentState::Removed, 8.0_f32),
        ] {
            garment_states.insert(slot, (state, thickness_mm));
            let sock_085 = standard_garment_socket("garment:collar", skel_085, thickness_mm)
                .expect("standard_garment_socket 0.85x");
            let sock_115 = standard_garment_socket("garment:collar", skel_115, thickness_mm)
                .expect("standard_garment_socket 1.15x");
            assert!(sock_085.offset_local.iter().all(|v| v.is_finite()));
            assert!(sock_115.offset_local.iter().all(|v| v.is_finite()));
        }

        let pad_chest = GarmentRegistry::active_thickness_mm_for_part(&garment_states, "chest");
        let pad_pelvis = GarmentRegistry::active_thickness_mm_for_part(&garment_states, "pelvis");
        assert!(
            (pad_chest - 36.0).abs() < 1e-3,
            "expected chest garment padding 36mm, got {pad_chest}"
        );
        assert!(
            (pad_pelvis - 18.0).abs() < 1e-3,
            "removed UnderBottom should not add padding; expected 18mm, got {pad_pelvis}"
        );
    }

    #[test]
    fn showcase_tonic_care_and_corridor_qa_audit_clean_across_5ft0_to_6ft5_builds() {
        let tonic = parse_manifest_toml(include_str!(
            "../../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care/manifest.toml"
        ))
        .expect("parse tonic-care manifest");
        let corridor_qa = parse_manifest_toml(include_str!(
            "../../../showcase/phase1-pocs/corridor-qa/packs/backlot.poc.corridor-qa/manifest.toml"
        ))
        .expect("parse corridor-qa manifest");

        for (name, rel_dir, pack) in [
            (
                "tonic-care",
                "showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care",
                tonic,
            ),
            (
                "corridor-qa",
                "showcase/phase1-pocs/corridor-qa/packs/backlot.poc.corridor-qa",
                corridor_qa,
            ),
        ] {
            let lint = crate::lint_manifest(&pack);
            let lint_errs: Vec<_> = lint
                .iter()
                .filter(|i| i.severity == crate::linter::LintSeverity::Error)
                .collect();
            assert!(lint_errs.is_empty(), "{name} lint errors: {lint_errs:?}");

            let mut cfg = AuditConfig::default();
            cfg.pack_base_dirs.insert(
                pack.pack.id.clone(),
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../..")
                    .join(rel_dir),
            );
            let report = audit_pack_set(&[pack], None, &cfg);
            assert_eq!(report.mode, AuditMatrixMode::Fast);
            assert!(!report.scenes.is_empty(), "{name}: expected audited scenes");
            for scene in &report.scenes {
                assert_eq!(scene.pairs.len(), 7, "{name}:{} fast pairs", scene.scene_id);
                for pair in &scene.pairs {
                    assert!(
                        pair.rom_violation_count == 0 && pair.pole_flips == 0 && pair.passed,
                        "{name}:{} ({} -> {}) failed audit: issues={:?} flagged={:?} rom={} pole_flips={} unexp_pen={:.2}mm foot_pen={:.2}mm ik={:.2}mm ang_vel={:.1}deg/s skate={:.1}mm/s",
                        scene.scene_id,
                        pair.initiator_build,
                        pair.target_build,
                        pair.issues,
                        pair.flagged_ticks,
                        pair.rom_violation_count,
                        pair.pole_flips,
                        pair.max_unexpected_penetration_mm,
                        pair.max_foot_ground_penetration_mm,
                        pair.max_ik_error_mm,
                        pair.max_angular_velocity_deg_s,
                        pair.max_foot_skate_mm_s,
                    );
                }
                // tonic-care's medicine bottle is a held probe: the hand holding it must stay in
                // front of the mouth on every build (solved pose, not just the commanded one).
                if name == "tonic-care" {
                    let c = scene
                        .min_hand_to_entry_clearance_mm
                        .expect("tonic-care: held bottle clearance measured");
                    assert!(c >= 0.0, "{name}: hand {:.1} mm past the mouth entry", -c);
                }
            }
        }
    }

    #[test]
    fn prop_contract_audit_passes_tonic_care_and_flags_mismatched_radius_and_manual_offsets() {
        // 1. Real showcase tonic-care passes cleanly with zero prop contract issues.
        let tonic = parse_manifest_toml(include_str!(
            "../../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care/manifest.toml"
        ))
        .expect("parse tonic-care manifest");
        let tonic_issues = audit_prop_contracts(std::slice::from_ref(&tonic));
        assert!(
            tonic_issues.is_empty(),
            "tonic-care must pass prop contract audit with zero issues: {tonic_issues:?}"
        );

        // 2. Mismatched base station radius (22 mm vs 34 mm bottle body) -> flagged.
        let bad_radius_toml = r#"
schema_version = 1
[pack]
id = "test.prop-bad-radius"
name = "Bad Prop Radius"
version = "0.1.0"

[sockets.vial_tip]
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
prop_model = "p_bottlemedicine01x"
prop_dimensions_m = [0.068, 0.066, 0.218]
prop_pivot_local_m = [0.0, 0.001, 0.109]
entry_radius_m = 0.012
segment_radii_m = [0.022, 0.022, 0.012]
"#;
        let bad_radius_pack = parse_manifest_toml(bad_radius_toml).unwrap();
        let rad_issues = audit_prop_contracts(std::slice::from_ref(&bad_radius_pack));
        assert!(
            rad_issues.iter().any(|i| i.field.contains("segment_radii_m[0]")),
            "expected segment_radii_m[0] mismatch issue, got {rad_issues:?}"
        );

        // 3. Manual socket.offset_local conflicting with palm-seated PH_R_Hand -> flagged.
        let bad_sock_offset_toml = r#"
schema_version = 1
[pack]
id = "test.prop-bad-sock-offset"
name = "Bad Sock Offset"
version = "0.1.0"

[sockets.vial_tip]
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
prop_model = "p_bottlemedicine01x"
prop_dimensions_m = [0.068, 0.066, 0.218]
prop_pivot_local_m = [0.0, 0.001, 0.109]
offset_local = [0.02, -0.04, 0.03]
segment_radii_m = [0.034, 0.034, 0.012]
"#;
        let bad_sock_pack = parse_manifest_toml(bad_sock_offset_toml).unwrap();
        let sock_issues = audit_prop_contracts(std::slice::from_ref(&bad_sock_pack));
        assert!(
            sock_issues.iter().any(|i| i.field.contains("offset_local")),
            "expected socket offset_local conflict issue, got {sock_issues:?}"
        );

        // 4. Manual prop_attach.offset conflicting with palm-seated PH_R_Hand -> flagged.
        let bad_attach_toml = r#"
schema_version = 1
[pack]
id = "test.prop-bad-attach"
name = "Bad Attach"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.vial_tip]
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
prop_model = "p_bottlemedicine01x"
prop_dimensions_m = [0.068, 0.066, 0.218]
prop_pivot_local_m = [0.0, 0.001, 0.109]
grip_station_fraction = 0.42
segment_radii_m = [0.034, 0.034, 0.012]

[[scenes]]
id = "bad_attach_scene"
display_name = "Bad Attach"
entry_node = "hold"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "hold"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@p"
  anim_clip = "hold"
  bone_mask = "full"
  [[scenes.nodes.keyframes]]
  time_sec = 0.0
  kind = "prop_attach"
  role = "initiator"
  params = { prop = "p_bottlemedicine01x", bone = "SKEL_R_Hand", offset = [-0.0877, -0.0523, -0.0360], rot_deg = [90.0, -15.0, -180.0] }
"#;
        let bad_attach_pack = parse_manifest_toml(bad_attach_toml).unwrap();
        let attach_issues = audit_prop_contracts(std::slice::from_ref(&bad_attach_pack));
        assert!(
            attach_issues.iter().any(|i| i.field.contains("params.offset")),
            "expected prop_attach params.offset conflict issue, got {attach_issues:?}"
        );
    }
}

#[cfg(test)]
mod release_tests;
