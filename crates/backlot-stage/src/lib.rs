//! Content-agnostic N-actor scene graphs, generational `ManifestSnapshot`,
//! `AnimStreamLedger`, semantic linter, and 6-step analytic Two-Bone IK solver.

pub mod affordance;
pub mod anim_layer;
#[cfg(any(test, feature = "mock"))]
pub mod audit;
pub mod auto_transition;
pub mod bclip;
#[cfg(any(test, feature = "mock"))]
pub mod blend_clearance;
pub mod body_mesh;
pub mod body_profile;
pub mod body_proxy;
pub mod body_swap;
pub mod consequence;
pub mod contact_diagnostics;
pub mod contact_driver;
pub mod contact_synth;
pub mod contact_windows;
pub mod motion_events;
pub mod reach_bounds;
pub mod reach_diagnostics;
pub mod corridor;
pub mod deform_field;
pub mod direct_clip;
pub mod direct_touch;
pub mod distribution;
pub mod facial;
pub mod first_person;
pub mod garment;
pub mod grasp;
pub mod grip_clearance;
pub mod grounding;
pub mod ik;
pub mod inertialize;
pub mod interaction_mesh;
pub mod island_solver;
pub mod island_solver_proto;
pub mod lease;
pub mod linter;
pub mod local_sdf;
pub mod manifest;
pub mod material_feedback;
pub mod micro_life;
pub mod motion_import;
pub mod npc_graft;
pub mod nudge;
pub mod pack_loader;
pub mod pose_composer;
pub mod prop_tracks;
pub mod pose_eval;
pub mod pose_match;
pub mod rig_profile;
pub mod runner;
mod shared_fit;
pub mod snapshot;
pub mod soft_tissue;
pub mod spring_bones;
pub mod staging;
pub mod subtle_contact;
pub mod support_alignment;
pub mod user_overrides;

use backlot_bridge::{EntityHandle, InternedId, TickId};
use serde::{Deserialize, Serialize};

pub use affordance::{
    build_wall_tree_cross_probes, classify_surface_probes_ransac,
    classify_wall_or_tree_cross_probes, resolve_perceived_affordance_staging,
    resolve_vehicle_bone_anchor, AffordanceKind, AffordanceScanContext, AffordanceScanner,
    AffordanceTier, AnchorModelCatalog, AnchorModelEntry, ContactPriorityLevel,
    GeometryFallbackHit, PerceivedAffordanceSnap, ResolvedAffordance, ScenarioPointCandidate,
    VehicleAnchorBone, WorldPropCandidate, AFFORDANCE_MAX_HAND_SPEED_MPS, AFFORDANCE_MAX_PULL_M,
    AFFORDANCE_MAX_TORSO_TWIST_DEG, AFFORDANCE_MAX_YAW_SPEED_DEG_S, AFFORDANCE_MIN_DWELL_SEC,
    AFFORDANCE_MIN_SPAN_M, LAMPPOST_MAX_DIAMETER_M, PERCEIVED_AFFORDANCE_MAX_SEARCH_M,
    PERCEIVED_AFFORDANCE_MIN_CLEARANCE_M, PERCEIVED_AFFORDANCE_MIN_FREE_DEPTH_M,
    TREE_MIN_DIAMETER_M, VERTICAL_SURFACE_MAX_ABS_NZ, WALL_MAX_NORMAL_SPREAD_DEG,
};
pub use anim_layer::{
    ActorLayerEvalTrace, ConditionTraceNode, ConditionalLayerRunner, LayerCandidateTrace,
};
pub use auto_transition::{
    partition_transition_contacts, synthesize_collision_free_limb_arc, ActiveAutoTransition,
    SweptLimbArc, TransitionContactPartition, TransitionPinEndpoint,
    SAME_KEY_RELOCATE_THRESHOLD_M, SWEPT_ARC_SAFETY_MARGIN_M,
};
#[cfg(any(test, feature = "mock"))]
pub use audit::{
    audit_pack_set, audit_prop_contracts, audit_scene, build_matrix_pairs,
    canonical_audit_builds, resolve_scene_profile, AuditBudgets, AuditConfig, AuditFlagKind,
    AuditKeyFrame, AuditMatrixMode, AuditPairResult, AuditReport, AuditSceneProfile,
    AuditSceneResult, BuildPreset, FlaggedTick, PropContractIssue, RomViolation,
};
pub use bclip::{
    scale_pelvis_translation_for_metrics, Bclip, BclipError, BclipFlags, BclipHeader, BclipLibrary,
    BclipMarker, BclipMarkerKind, BclipTrack, RootMotionSample, SampledClipPose, BCLIP_VERSION,
    MAX_BCLIP_BONES, MAX_BCLIP_BYTES, MAX_BCLIP_FRAMES, MAX_BCLIP_MARKERS,
    MAX_BCLIP_UPSAMPLE_STRIDE,
};
pub use body_mesh::*;
pub use body_profile::{
    classify_aux_bone_role, load_body_profile_from_file, parse_body_profile_toml,
    BodyMetricsDeltaMm, BodyMetricsMmSpec, BodyProfileError, BodyProfileMatch, BodyProfileMeta,
    BodyProfileRegistry, BodyProfileSpec, BodyProfileTier, BoneNameOrList, CustomLandmarkSpec,
    DirectionalBodyMetricsMm, GarmentRefitConfig, GarmentRefitMode, GarmentRefitParams,
    ResolvedBodyProfile, RuntimeAppearanceSurface, RuntimeBodyScalars, RuntimeSocketOverride,
    SoftTissueClusterBinding, SoftTissueProfileSpec,
    SoftTissueRegionPreset, WeightMorphSpec, AUX_ROLE_BELLY, AUX_ROLE_CHEST_L, AUX_ROLE_CHEST_R,
    AUX_ROLE_CLOTH_HAIR, AUX_ROLE_GENITAL_CHAIN, AUX_ROLE_GLUTE_L, AUX_ROLE_GLUTE_R,
    AUX_ROLE_LABIA_L, AUX_ROLE_LABIA_R, AUX_ROLE_PELVIS_RING_BOT, AUX_ROLE_PELVIS_RING_L,
    AUX_ROLE_PELVIS_RING_R, AUX_ROLE_PELVIS_RING_TOP, AUX_ROLE_PERINEUM, AUX_ROLE_SPHINCTER_RING,
    AUX_ROLE_TAIL_CHAIN, AUX_ROLE_WING_L, AUX_ROLE_WING_R, DEFAULT_PROFILE_CACHE_CAPACITY,
    MAX_BODY_PROFILE_BYTES,
};
pub use body_proxy::{
    apply_contact_rules_to_expected, build_actor_torso_ellipsoids,
    build_actor_torso_ellipsoids_with_directional, capsule_vs_capsule, capsule_vs_ellipsoid,
    check_actor_pair_penetrations, check_actor_self_collisions,
    compute_bidirectional_yield_pushout, ellipsoid_vs_ellipsoid, ground_penetration_mm,
    push_limb_pole_out_of_torso, refine_contact_with_local_sdf, resolve_body_volume_for_actor,
    resolve_node_contact_rules, target_bone_or_socket_to_proxy_parts,
    target_bone_or_socket_to_proxy_parts_for_actor, ActorBodyVolume, ExpectedContact,
    OrientedCapsule, OrientedEllipsoid, PenetrationSample, VolumePairContact,
};
pub use body_swap::{
    exposed_body_slots_from_garments, ActorBodySwapRecord, BodySwapDecision,
    BodySwapFallbackReason, BodySwapPlanner, BodySwapPreservationPolicy, BodySwapSlot,
    BodySwapSlotMapping, BodySwapTemplateSpec, BodySwapTrigger, OriginalSlotSnapshot,
};
pub use consequence::{
    ConsequenceProposal, ConsequenceRegistry, ResolvedConsequence, MAX_PENDING_CONSEQUENCES,
};
pub use contact_driver::{
    eval_driver_curve, warp_phase, ContactDriverChannel, ContactDriverEvalOutput,
    ContactDriverRuntime, ContactDriverSpec, ContactDriverTargetSpec, PhaseWarpProfile,
};
pub use contact_synth::*;
pub use corridor::{
    compute_tapered_shoulder_stop_depth, eval_cubic_hermite, eval_elliptical_funnel_radii,
    eval_elliptical_radial_norm, eval_entry_yield_gate, eval_keep_out_deflection,
    eval_pre_entry_funnel_weight_with_depth, resolve_semantic_landmark_pre_ik_with_profile,
    resolve_semantic_landmark_with_profile, sample_corridor_hermite_spline,
    sample_corridor_hermite_spline_at_depth, sample_tapered_probe_radius_at_station,
    select_best_corridor, solve_corridor_contact, solve_corridor_contact_extended,
    solve_corridor_contact_scaled, solve_corridor_contact_tapered,
    solve_corridor_contact_with_funnel, ChainProbeGeometry, CorridorBiomechanics,
    CorridorCandidate, CorridorCaptureState, CorridorConeHysteresisConfig,
    CorridorContactTelemetry, CorridorExtendedOptions, CorridorExtendedOutput,
    CorridorFunnelConfig, CorridorGeometry, CorridorHysteresisState, CorridorSelectionConfig,
    CorridorSelectionResult, CorridorSolveInput, CorridorSolveOutput, DepthWaypoint,
    DerivedCorridorTuning, HandGripConformingConfig, HandGripConformingOutput, KinematicsTarget,
    TaperedCorridorOutput, TaperedProbeSpec,
};
pub use deform_field::{
    deform_falloff_c2, deform_mesh_vertices_cpu, deform_mesh_vertices_cpu_into,
    deform_region_mask_for_corridor_region, deform_region_mask_for_part,
    emit_corridor_deform_fields, emit_orifice_soft_tissue_deform_fields,
    emit_surface_contact_deform_field, evaluate_deform_vertex_cpu,
    evaluate_deform_vertex_cpu_filtered, evaluate_single_primitive, ActorDeformBuffer,
    ActorDeformEntry, ActorDeformHeader, DeformFieldPod, DeformPrimitiveKind, DeformTierCoverage,
    DEFORM_FIELD_POD_BYTES, DEFORM_FLAG_ANISOTROPIC_ELLIPSE, DEFORM_FLAG_MICRO_SURFACE_ONLY,
    DEFORM_FLAG_VOLUME_PRESERVE, DEFORM_NORMAL_EPS_M, DEFORM_REGION_ALL, DEFORM_REGION_BELLY,
    DEFORM_REGION_HEAD_FACE, DEFORM_REGION_KNOWN_MASK, DEFORM_REGION_LIMB,
    DEFORM_REGION_PELVIS_LOWER, DEFORM_REGION_TORSO_CHEST, MAX_DEFORM_ACTORS,
    MAX_DEFORM_PRIMITIVES_PER_ACTOR, MAX_TOTAL_DEFORM_PRIMITIVES, MAX_VERTEX_DISPLACEMENT_M,
    MIN_DEFORM_RADIUS_M, TIER1_COVERED_MICRO_SURFACE_GAIN,
};
pub use direct_clip::{
    DirectClipOptions, DirectClipPlayer, FiredBclipMarker, DIRECT_CLIP_DEFAULT_MASK,
};
pub use direct_touch::{
    compute_bidirectional_momentum_impulse, solve_xpbd_tethers, BidirectionalMomentumOutput,
    DirectTouchAdmittanceOutput, DirectTouchAdmittanceSolver, DirectTouchConfig, DirectTouchGrab,
    MomentumTransferInput, TetherEndpoint, TetherSolveTelemetry, XpbdTetherConstraint,
    MAX_SAFE_IMPULSE_NS,
};
pub use distribution::{
    evaluate_actor_distributions, parse_actor_flag, EffectiveEntityTags, EntityTagProvenance,
};
pub use facial::*;
pub use first_person::{
    FirstPersonCameraOutput, FirstPersonStabilizer, FirstPersonStabilizerConfig,
};
pub use garment::{
    standard_garment_socket, GarmentRegistry, GarmentRuleSpec, GarmentSlot, GarmentState,
    GarmentVariantSpec, MANAGED_GARMENT_WEARABLE_FLAGS,
};
pub use grasp::*;
pub use grounding::{
    build_foot_ground_probes, clamp_ankle_tilt_quat, compute_anti_clip_pushback_m,
    compute_posture_surface_support, extract_foot_lock_curve, is_posture_foot_lock_eligible,
    resolve_dual_foot_probe, root_snap_needs_cloth_reset, should_disable_native_leg_ik,
    solve_paired_slope_placement, ActorGroundingState, FootLockCache, FootLockCurve,
    FootPlantLatch, GroundingSolution, LiveFootChannel, PairedSlopePlacement, PelvisDropSpring,
    PostureSupportPlan, ResolvedFootGround,
    CLOTH_RESET_ROOT_SNAP_M, DEFAULT_FOOT_LOCK_CACHE_CAP, FOOT_LATCH_MAX_HORIZONTAL_DRIFT_M,
    FOOT_LOCK_ENTER_HEIGHT_M, FOOT_LOCK_ENTER_VXY_MPS, FOOT_LOCK_ENTER_VZ_MPS,
    FOOT_LOCK_EXIT_HEIGHT_M, FOOT_LOCK_EXIT_VXY_MPS, FOOT_LOCK_EXIT_VZ_MPS,
    FOOT_LOCK_MIN_STANCE_SEC, FOOT_LOCK_POSTURE_MAX_MIN_FOOT_Z_M, FOOT_LOCK_TAU_LOCK_SEC,
    FOOT_LOCK_TAU_UNLOCK_SEC, MAX_ANKLE_PITCH_DEG, MAX_ANKLE_ROLL_DEG, MAX_ANTI_CLIP_PUSHBACK_M,
    MAX_WALKABLE_SLOPE_DEG, PAIRED_SLOPE_CONTOUR_THRESHOLD_DEG,
    PAIRED_SLOPE_FIXED_YAW_MAX_SPLIT_M, PELVIS_DROP_SPRING_OMEGA_N, STAIR_STEP_DECOUPLE_DELTA_Z_M,
};
pub use lease::{EmergencyReleaseMask, EntityLease, EntityLeaseRegistry, LeaseScope};
pub use ik::{
    build_support_polygon_xy, clamp_local_rotation_swing_twist,
    compute_pair_torso_separation_delta_m, compute_pole_pushout_offset_for_pair_m,
    compute_pole_pushout_offset_m, compute_region_surface_clearance_m,
    compute_region_surface_clearance_with_context_m, decompose_swing_twist,
    default_joint_limit_for_bone, estimate_biped_com_world, project_point_into_support_hull_xy,
    soft_stretch_ik_reach, solve_bone_space_ik, solve_bone_space_ik_with_pole,
    solve_multi_chain_ik, solve_pair_alignment_probe, solve_prioritized_whole_body_ik,
    solve_prioritized_whole_body_ik_with_balance, solve_two_bone_ik, split_delta_by_yield,
    AlignmentProbeReport, BalanceCollisionContext, BoneSpaceIkInput, BoneSpaceIkSolution,
    EffectorAlignMode, EffectorTarget, JointSwingTwistLimit, MultiChainIkConfig,
    MultiChainIkResult, PostureKind, PrioritizedWholeBodyIkConfig, PrioritizedWholeBodyIkResult,
    TwoBoneIkResult, DEFAULT_COLLISION_CLEARANCE_M, DEFAULT_COM_BIAS_RATE_MPS,
    MAX_COM_BALANCE_PELVIS_BIAS_M,
};
pub use inertialize::{
    damper_exact, damper_exact_vec3, ActorInertializer, InertializeBoneState, InertializeConfig,
    DEAD_BLEND_JUMP_THRESHOLD_RAD, DEFAULT_MAX_ANGULAR_VEL_RAD_PER_SEC,
};
pub use interaction_mesh::{
    fit_surface_primitive_ransac, refine_limb_pin_with_interaction_mesh, signed_tet_volume,
    solve_interaction_mesh, BoneLengthConstraint, FittedSurfacePrimitive, InteractionEdge,
    InteractionMeshSolveResult, InteractionMeshSolverConfig, InteractionMeshSpec,
    InteractionNode, SurfaceObstacleBarrier, SurfaceProbeSample, TetVolumeCell,
};
pub use linter::{
    lint_manifest, lint_manifest_in_dir, lint_manifest_with_bone_masks, lint_pack_set, LintIssue,
    LintSeverity,
};
pub use local_sdf::{
    BsdfCorridorSample, LocalSdfError, LocalSdfGrid, LocalSdfHeader, LocalSdfLibrary,
    LocalSdfSample,
};
pub use motion_import::{
    import_motion_to_bclip, map_source_joint_to_canonical, parse_bvh_str, parse_pose_json_str,
    render_imported_manifest_toml, BvhChannel, ContactInterval, MotionImportError,
    MotionImportOptions, MotionImportReport, MotionImportResult, ParsedJoint, ParsedJointSample,
    ParsedMotion, SourceUpAxis, MAX_MOTION_IMPORT_BYTES, MAX_MOTION_JOINTS,
};
pub use npc_graft::{
    inspect_npc_surface_from_staged_mesh, plan_npc_modular_graft, AttachedModularGraft,
    ModularGraftAttachTarget, ModularGraftComponentSpec, ModularGraftDecision, ModularGraftPlan,
    NpcSurfaceAnatomyProfile, PedNativeSkinShaderBinding, StagedBodyMeshSample, ZeroGraftReason,
    NATIVE_MODELED_CORRIDOR_MIN_VERTICES, REFERENCE_PELVIS_HALF_WIDTH_M,
};
pub use pose_composer::{
    capture_actor_local_poses, ComposerBonePose, ComposerPropPose, PoseComposerKeyframe,
    PoseComposerSession, SplineInterpolationMode,
};
pub use material_feedback::{
    compute_jacobian_strain_and_tangent, evaluate_deform_vertex_with_feedback_cpu,
    evaluate_gbuffer_material_modulation, ActorMaterialFeedbackSample, ActorMaterialFeedbackState,
    DeformMaterialFeedbackPod, DeformVertexFeedbackResult, GBufferMaterialPatch,
    MaterialFeedbackOverlaySpec, MaterialFeedbackSpec, DEFORM_MATERIAL_FEEDBACK_POD_BYTES,
};
pub use manifest::{
    parse_manifest_toml, AnchorSlotKind, AnimLayerSlot, AnimLayerSpec, ApproachSpec, ApproachSpeed,
    ConditionKind, ConditionSpec, ContactAnchorKind, ContactAnchorSpec, ContactArchetype,
    ContactProfileSpec, ContactRuleMode, ContactRuleSpec, ContentRating, DistributionRuleSpec,
    DistributionTargetKind, EffectorSpec, LayerConditionNode, ManifestParseError, PackAssetsSpec,
    PackManifest, PartialOverrideSpec, PostureState, RolePostureSpec, SceneTriggerSpec,
    SemanticContactKind, SemanticContactSpec, SocketKind, SocketSpec, TriggerMode,
};
pub use micro_life::{
    eval_trutoiu_blink_envelope, AffectState, AntiLoopLifeConfig, AntiLoopLifeModulator,
    AntiLoopSample, FoleyParams, FullChainBreathingState, GazeArbiter, GazeArbiterOutput,
    GazeTriangleTarget, PartnerAffectSignals, SocialGazeLandmarks, BLINK_ON_HEAD_TURN_PROB,
    HEAD_TURN_BLINK_DELTA_DEG, HEAD_TURN_BLINK_VEL_DEG_S, NECK_BREATH_COUNTER_STABILIZATION,
    TRUTOIU_BLINK_CLOSE_SEC, TRUTOIU_BLINK_HOLD_SEC, TRUTOIU_BLINK_OPEN_SEC,
    TRUTOIU_BLINK_TOTAL_SEC,
};
pub use backlot_vfs::{
    MetaPatchDomain, MetaPatchOp, MetaPatchSpec, MloCarveOutSpec, PoolHintSpec, PoolKind,
    VfsMountSpec, WorldSwapSpec,
};
pub use backlot_audio::{AudioBus, AudioOverrideSpec, RadioStationSpec, RadioTrackSpec};
pub use nudge::{AlignmentNudge, AlignmentNudgeStore, NudgeKey, MAX_NUDGE_BYTES};
pub use pack_loader::{
    discover_manifest_paths, load_packs_from_dir, load_packs_quarantined, resolve_pack_load_order,
    LoadedPackSet, PackDirWatcher, PackLoadIssue, QuarantinedPack, QuarantinedPackSet,
    MAX_MANIFEST_BYTES,
};
pub use pose_eval::{
    apply_reactive_bone_layers, evaluate_actor_rig_pose, evaluate_actor_rig_pose_with_effectors,
    evaluate_actor_rig_pose_with_layers, evaluate_pose_layer_stack_into,
    posture_base_pose_overrides, ActorRigPose, EvaluatedIkPin, FacialArbitrationState,
    FacialSubScope, PoseEvalScratch, PoseLayerStackInput, PoseOverrideLayer,
};
pub use pose_match::{
    BclipPoseFeatures, EntryMatchMode, PoseFeature, PoseFeatureCache, PoseMatchWeights,
    CONTACT_BIT_HEAD, CONTACT_BIT_L_FOOT, CONTACT_BIT_L_HAND, CONTACT_BIT_PELVIS,
    CONTACT_BIT_R_FOOT, CONTACT_BIT_R_HAND,
};
pub use rig_profile::{solve_fk_with_profile, RigProfile};
pub use runner::{
    classify_corridor_body_region, compute_capture_radius_m, compute_pair_capture_radius_m,
    eval_conditions, find_posture_transition_path, preview_pair_separation_m,
    preview_placed_pair_roots, preview_unplaced_pair_roots, scene_honors_stage_placement,
    resolve_active_override, resolve_actor_bone_or_socket,
    resolve_actor_bone_or_socket_for_actor, resolve_camera_preset, sample_weight_curve,
    ActiveScene, ActiveSceneInfo, ActiveWindow, CorridorBodyRegion, MicroSolveHooks,
    MicroSolveIntent, MicroSolvePreIkHint, MicroSolveSocketPose, PreviewRole, ScenePhase,
    ScenePreview, SceneRunner, SharedOriginPreview, StagePlacementOverride, MICRO_INTERACT_CONTACT_ANAL, MICRO_INTERACT_CONTACT_CHEST,
    MICRO_INTERACT_CONTACT_ORAL, MICRO_INTERACT_CONTACT_VAGINAL, MICRO_INTERACT_FOREPLAY_ONLY,
    MICRO_INTERACT_OVERRIDE_MICRO, MICRO_INTERACT_STRIP_LOWER, MICRO_INTERACT_STRIP_UPPER,
    MICRO_PHASE_GARMENT_CHANGE, MICRO_PHASE_SCENE_EXIT, MICRO_PHASE_STAGE_CHANGE,
    MICRO_PHASE_STAGE_ENTER, MICRO_PHASE_TICK, PRE_IK_MAX_PELVIS_DELTA_M,
    PRE_IK_MAX_PELVIS_PITCH_RAD,
};
pub use snapshot::{
    AnimStreamLedger, DictRefCount, ManifestManager, ManifestSnapshot, SceneCatalogEntry,
    SceneCatalogQuery, MAX_RETIRED_GENERATIONS,
};
pub use soft_tissue::*;
pub mod spatial_graph;
pub use spatial_graph::{
    solve_multi_actor_spatial_graph, ActorSpatialSolution, FreeHandSurfaceSolution,
    OrificeCorridorKind, OrificeReadinessScores, SpatialActorInput, SpatialCorridorEdge,
    SpatialEdgePrediction, SpatialGraphConfig, SpatialGraphOutput, SpatialGraphSceneState,
};
pub use spring_bones::{
    compute_procedural_breathing, compute_procedural_breathing_at_phase,
    project_chain_outside_body_volumes, solve_xpbd_chain_constraints, ActorSpringBoneRuntime,
    BreathingPhaseState, SpringBoneChannelState, SpringBoneRuntime, SpringBoneSpec,
    XpbdChainConfig, XpbdChainSolveResult,
};
pub use subtle_contact::{
    adaptive_damping_ratio, garment_surface_modifiers, log_micro_velocity,
    solve_five_finger_surface_wrap_into, FingerKind, FiveFingerWrapResult, HandSide,
    LuGreFrictionConfig, LuGreFrictionState, LuGreStepOutput, SurfaceWrapTarget,
    ViscoelasticTissueConfig, ViscoelasticTissueState, VISCO_TAU_CREEP_SEC,
    VISCO_TAU_ELASTIC_SEC, VISCO_TAU_REBOUND_SEC,
};
pub use user_overrides::{
    apply_user_overrides, load_user_overrides, save_user_overrides_atomic, UserOverrides,
    UserOverridesError, MAX_USER_OVERRIDES_BYTES,
};

/// Core normalized NPC meters (0.0..=1.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CoreMeter {
    Stamina,
    Comfort,
    Stress,
    Engagement,
}

/// Pairwise relationship memory metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RelMetric {
    Familiarity,
    Trust,
    Grudge,
}

/// Result of querying whether an NPC is willing to participate in a scene.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WillingnessResult {
    pub accepted: bool,
    pub score: f32,
    pub reason_tag: InternedId,
}

/// Read-only, deterministic query surface passed to `backlot-stage` transition conditions
/// and exposed via `backlot-sdk` without creating a circular dependency on `backlot-cast`.
pub trait ActorContextView {
    fn tick(&self) -> TickId;
    fn core_meter(&self, actor: EntityHandle, meter: CoreMeter) -> Option<f32>;
    fn custom_meter(&self, actor: EntityHandle, key: InternedId) -> Option<f32>;
    fn has_status_tag(&self, actor: EntityHandle, tag: InternedId) -> bool;
    fn relationship(&self, a: EntityHandle, b: EntityHandle, metric: RelMetric) -> f32;
    fn evaluate_willingness(
        &self,
        actor: EntityHandle,
        partners: &[EntityHandle],
        scene_tags: &[InternedId],
    ) -> WillingnessResult;
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use backlot_bridge::{
        hash_canonical_str, joaat, EntityHandle, GameBridge, SceneCommand, SkeletonMetrics,
        WorldSnapshot,
    };

    use super::*;

    struct DummyCtx;
    impl ActorContextView for DummyCtx {
        fn tick(&self) -> TickId { 1 }
        fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> { Some(0.8) }
        fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> { None }
        fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool { false }
        fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 { 0.5 }
        fn evaluate_willingness(&self, _: EntityHandle, _: &[EntityHandle], _: &[InternedId]) -> WillingnessResult {
            WillingnessResult { accepted: true, score: 1.0, reason_tag: 0 }
        }
    }

    const SAMPLE_PACK_V1: &str = r#"
schema_version = 1

[pack]
id = "acme.grappling-core"
name = "Acme Grappling"
version = "1.0.0"

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "wall_pin"
display_name = "Wall Pin"
entry_node = "grab"

[[scenes.roles]]
slot = "initiator"

[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "grab"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@cqc@v1"
  anim_clip = "grab_a"
  bone_mask = "full_body"
"#;

    const SAMPLE_PACK_V2: &str = r#"
schema_version = 1

[pack]
id = "acme.grappling-core"
name = "Acme Grappling"
version = "1.1.0"

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "wall_pin"
display_name = "Wall Pin"
entry_node = "grab"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "grab"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@cqc@v2"
  anim_clip = "grab_a"
  bone_mask = "full_body"
"#;

    #[test]
    fn rapid_three_generation_hot_reload_has_zero_streaming_leaks() {
        let p1 = parse_manifest_toml(SAMPLE_PACK_V1).unwrap();
        let p2 = parse_manifest_toml(SAMPLE_PACK_V2).unwrap();
        assert!(lint_manifest(&p1).is_empty());

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[p1], &mut cmds);
        let mut runner = SceneRunner::default();

        let dict_v1 = joaat("acme@cqc@v1") as u64;
        let dict_v2 = joaat("acme@cqc@v2") as u64;
        assert_eq!(manager.ledger.refcount(dict_v1).manifest_refs, 1);

        // Start a scene pinned to Gen 1.
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), EntityHandle::new(1, 1));
        roles.insert("target".into(), EntityHandle::new(2, 1));
        let scene_hash = hash_canonical_str("acme.grappling-core:wall_pin");
        let sid = runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut cmds)
            .unwrap();
        assert_eq!(manager.ledger.refcount(dict_v1).active_scene_refs, 1);

        // Hot-reload Gen 1 -> Gen 2 while Gen 1 scene is still active!
        manager.swap_packs(&[p2], &mut cmds);
        assert_eq!(manager.retired_generation_count(), 1);
        // dict_v1 MUST still be pinned by active_scene_refs == 1 (never prematurely unloaded).
        assert_eq!(manager.ledger.refcount(dict_v1).manifest_refs, 0);
        assert_eq!(manager.ledger.refcount(dict_v1).active_scene_refs, 1);
        assert_eq!(manager.ledger.refcount(dict_v2).manifest_refs, 1);

        // Hot-reload Gen 2 -> Gen 3 (empty packs).
        manager.swap_packs(&[], &mut cmds);
        assert_eq!(manager.ledger.refcount(dict_v2).total(), 0);
        assert_eq!(manager.ledger.refcount(dict_v1).active_scene_refs, 1);

        // Advance time until Gen 1 scene finishes cleanly.
        let world = WorldSnapshot {
            delta_sec: 0.6,
            ..Default::default()
        };
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);

        assert_eq!(runner.active_count(), 0);
        assert_eq!(manager.retired_generation_count(), 0);
        assert_eq!(manager.ledger.active_dict_count(), 0, "zero RAGE streaming leaks");
        assert!(cmds.iter().any(|c| matches!(c, SceneCommand::RestoreActorAppearance { scene, .. } if *scene == sid)));
    }

    #[test]
    fn height_delta_ik_probe_6ft5_to_5ft0_respects_knee_and_ground_invariants() {
        let tall = SkeletonMetrics::preset_6ft5();
        let short = SkeletonMetrics::preset_5ft0();
        let report = solve_pair_alignment_probe(tall, short, 0.55, 0.0, true, 48.0, [0.0, 0.0, 0.0]);

        assert!(report.pelvis_drop_mm > 50.0, "taller actor should lower pelvis");
        assert!(report.knee_flex_deg <= 48.5, "knee flex must stay within configured limit");
        assert!(report.foot_penetration_mm < 1.0, "feet must not penetrate ground");
        assert!(!report.pole_flip_detected, "bone-local pole vector must not flip");
        assert!(report.hand_error_mm < 5.0, "hand should reach partner target cleanly");
        assert_eq!(report.actor_b_joints_2d.len(), 7, "actor B should expose full 7-joint rig");
        assert!(report.actor_b_joints_2d.iter().any(|(n, _)| n == "knee"));
        assert!(report.actor_b_joints_2d.iter().any(|(n, _)| n == "elbow"));
        assert!(report.actor_b_joints_2d.iter().any(|(n, _)| n == "hand"));
    }

    #[test]
    fn stage1_locomotion_auto_derives_capture_radius_and_walks_actor_in() {
        let p1 = parse_manifest_toml(SAMPLE_PACK_V1).unwrap();
        let spec = &p1.scenes[0];

        // Auto-derived capture radius scales naturally with actor arm span (6'5" > 5'0").
        let r_tall = compute_capture_radius_m(spec, SkeletonMetrics::preset_6ft5());
        let r_short = compute_capture_radius_m(spec, SkeletonMetrics::preset_5ft0());
        assert!(r_tall > r_short && r_short >= 0.45 && r_tall <= 0.75);

        let mut bridge = backlot_bridge::MockBridge::default();
        let init = bridge.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, SkeletonMetrics::preset_6ft5(), true);
        let targ = bridge.spawn_actor(
            2,
            backlot_bridge::TransformPod { position: [0.0, 1.40, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] },
            SkeletonMetrics::preset_5ft0(),
            false,
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[p1], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let scene_hash = hash_canonical_str("acme.grappling-core:wall_pin");
        let sid = runner.start_scene(&mut manager, scene_hash, roles, None, &mut cmds).unwrap();
        let init_stamped: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &init_stamped);

        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        let mut saw_nav = false;
        let mut entered_playing = false;

        for tick in 1..=90u64 {
            bridge.capture_snapshot(tick, &mut snap);
            let mut tick_cmds = Vec::new();
            runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);
            if tick_cmds.iter().any(|c| matches!(c, SceneCommand::NavigateToAnchor { .. })) {
                saw_nav = true;
            }
            if matches!(runner.scene_phase(sid), Some(ScenePhase::Playing)) {
                entered_playing = true;
            }
            let stamped: Vec<_> = tick_cmds
                .into_iter()
                .map(|command| backlot_bridge::StampedCommand { issued_tick: tick, command })
                .collect();
            bridge.execute_commands(tick, &stamped);
        }

        assert!(saw_nav, "large separation must trigger Stage 1 NavigateToAnchor");
        assert!(entered_playing, "actor must walk into capture radius and hand off to Stage 2");
    }

    #[test]
    fn posture_bfs_slope_rejection_and_intensity_scaling_work() {
        let sample = include_str!("../../../templates/sample-anim-pack/manifest.toml");
        let pack = parse_manifest_toml(sample).unwrap();
        let wall_pin = pack.scenes.iter().find(|s| s.id == "cqc_wall_pin").unwrap();
        let path = find_posture_transition_path(wall_pin, PostureState::Standing, PostureState::Wall).unwrap();
        assert_eq!(path, vec!["approach_grab".to_string()]);

        // Steep slope (25 deg > 15 deg) aborts cleanly with zero dict/outfit leaks.
        let mut bridge = backlot_bridge::MockBridge::default();
        let rad = 25.0f32.to_radians();
        let init = bridge.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let targ = bridge.spawn_actor(2, backlot_bridge::TransformPod { position: [0.0, 0.50, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] }, SkeletonMetrics::preset_average(), false);
        bridge.set_ground_normal([rad.sin(), 0.0, rad.cos()]);

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let scene_hash = hash_canonical_str("acme.grappling-core:cqc_wall_pin");
        let sid = runner.start_scene(&mut manager, scene_hash, roles.clone(), None, &mut cmds).unwrap();
        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        bridge.capture_snapshot(1, &mut snap);
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
        assert_eq!(runner.active_count(), 0, "steep slope must abort cleanly");
        assert!(cmds.iter().any(|c| matches!(c, SceneCommand::RestoreActorAppearance { scene, .. } if *scene == sid)));

        // On flat ground, intensity scaling emits SetPlaybackRate and SetFacialExpression once Playing.
        bridge.set_ground_normal([0.0, 0.0, 1.0]);
        let sid2 = runner.start_scene(&mut manager, scene_hash, roles, None, &mut cmds).unwrap();
        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 1, command })
            .collect();
        bridge.execute_commands(1, &init_st);
        bridge.capture_snapshot(2, &mut snap);
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
        assert!(matches!(runner.scene_phase(sid2), Some(ScenePhase::Playing)));
        let mut icmds = Vec::new();
        assert!(runner.set_scene_intensity(sid2, 0.85, &mut icmds));
        assert!(icmds.iter().any(|c| matches!(c, SceneCommand::SetPlaybackRate { .. })));
        assert!(icmds.iter().any(|c| matches!(c, SceneCommand::SetFacialExpression { .. })));
    }

    #[test]
    fn scenerunner_aborts_on_despawn_emits_stop_clip_and_ik_handles_degenerate_and_equal_heights() {
        // 1. Degenerate bone lengths do not panic or produce NaN.
        let zero_ik = solve_two_bone_ik(
            glam::Vec3::ZERO,
            glam::Vec3::Y,
            glam::Vec3::Z,
            0.0,
            0.5,
        );
        assert!(zero_ik.end_effector.iter().all(|v| v.is_finite()));
        let tiny_ik = solve_two_bone_ik(
            glam::Vec3::ZERO,
            glam::Vec3::new(0.0, 0.01, 0.0),
            glam::Vec3::Z,
            0.005,
            0.005,
        );
        assert!(tiny_ik.end_effector.iter().all(|v| v.is_finite()));

        // 2. Equal-height standing alignment rests cleanly at heel height (no 55-65mm float).
        let avg = SkeletonMetrics::preset_average();
        let eq = solve_pair_alignment_probe(avg, avg, 0.55, 0.0, true, 48.0, [0.0; 3]);
        assert!(eq.actor_a_joints_2d[0].1[1] <= 0.035);
        assert!(eq.foot_penetration_mm < 1.0);

        // 3. Looping scene aborts immediately on actor despawn and emits StopLayeredClip.
        let sample = include_str!("../../../templates/sample-anim-pack/manifest.toml");
        let pack = parse_manifest_toml(sample).unwrap();
        let mut bridge = backlot_bridge::MockBridge::default();
        let init = bridge.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, avg, true);
        let targ = bridge.spawn_actor(
            2,
            backlot_bridge::TransformPod { position: [0.0, 0.45, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] },
            avg,
            false,
        );
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let scene_hash = hash_canonical_str("acme.grappling-core:cqc_wall_pin");
        runner.start_scene(&mut manager, scene_hash, roles, None, &mut cmds).unwrap();

        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        for t in 1..=3 {
            bridge.capture_snapshot(t, &mut snap);
            runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
            let stamped: Vec<_> = cmds
                .drain(..)
                .map(|command| backlot_bridge::StampedCommand { issued_tick: t, command })
                .collect();
            bridge.execute_commands(t, &stamped);
        }
        assert_eq!(runner.active_count(), 1);

        // Despawn target mid-scene -> next tick must abort and emit StopLayeredClip.
        assert!(bridge.despawn_actor(targ));
        bridge.capture_snapshot(4, &mut snap);
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
        assert_eq!(runner.active_count(), 0);
        assert!(cmds.iter().any(|c| matches!(c, SceneCommand::StopLayeredClip { .. })));
        let wall_dict = joaat("acme@cqc@wall") as u64;
        assert_eq!(manager.ledger.refcount(wall_dict).active_scene_refs, 0);
        manager.swap_packs(&[], &mut cmds);
        assert_eq!(manager.ledger.active_dict_count(), 0);

        // 4. Explicit capture_radius_m = 0.25 converges cleanly in Stage 1.
        let tight_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.tight-cap"
name = "Tight Cap"
version = "0.1.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "tight"
display_name = "Tight"
entry_node = "n1"
[scenes.approach]
capture_radius_m = 0.25
timeout_sec = 3.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.2
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@tight"
  anim_clip = "c1"
  bone_mask = "full"
"#,
        )
        .unwrap();
        let mut b2 = backlot_bridge::MockBridge::default();
        let a = b2.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, avg, true);
        let b = b2.spawn_actor(
            2,
            backlot_bridge::TransformPod { position: [0.0, 0.80, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] },
            avg,
            false,
        );
        let mut c2 = Vec::new();
        let mut m2 = ManifestManager::new(&[tight_pack], &mut c2);
        let mut r2 = SceneRunner::default();
        let mut roles2 = BTreeMap::new();
        roles2.insert("initiator".into(), a);
        roles2.insert("target".into(), b);
        let sid2 = r2.start_scene(&mut m2, hash_canonical_str("test.tight-cap:tight"), roles2, None, &mut c2).unwrap();
        let mut s2 = WorldSnapshot::with_capacity(4, 16, 2, 2);
        let mut played = false;
        for t in 1..=90 {
            b2.capture_snapshot(t, &mut s2);
            r2.tick(&mut m2, &s2, &DummyCtx, &mut c2);
            if matches!(r2.scene_phase(sid2), Some(ScenePhase::Playing)) {
                played = true;
            }
            let st: Vec<_> = c2.drain(..).map(|command| backlot_bridge::StampedCommand { issued_tick: t, command }).collect();
            b2.execute_commands(t, &st);
        }
        assert!(played, "capture_radius_m=0.25 must enter Playing cleanly");
    }

    #[test]
    fn scenerunner_executes_keyframes_additive_masks_and_ik_pins_with_nudges() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.exec-4a"
name = "Exec 4A"
version = "0.1.0"
[bone_masks.upper]
mode = "additive"
bones = ["SKEL_Spine3"]
[[scenes]]
id = "combo"
display_name = "Combo"
entry_node = "strike"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "strike"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@exec"
  anim_clip = "strike_a"
  bone_mask = "upper"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Spine3"
  offset_local = [0.0, 0.0, 0.0]
  weight_curve = [[0.0, 0.0], [0.5, 1.0], [1.0, 1.0]]
  [[scenes.nodes.keyframes]]
  time_sec = 0.2
  kind = "audio_cue"
  role = "target"
  params = { cue = "punch_hit", volume = 0.75 }
  [[scenes.nodes.keyframes]]
  time_sec = 0.25
  kind = "variation_swap"
  role = "initiator"
  params = { slot = 11, drawable = 4, texture = 1 }
  [[scenes.nodes.keyframes]]
  time_sec = 0.3
  kind = "euphoria_pulse"
  role = "target"
  params = { stiffness = 0.45, damping = 0.6 }
"#,
        )
        .unwrap();

        assert!((sample_weight_curve(&[[0.0, 0.0], [0.5, 1.0]], 0.25) - 0.5).abs() < 1e-5);

        let avg = SkeletonMetrics::preset_average();
        let mut bridge = backlot_bridge::MockBridge::new(0.1);
        let init = bridge.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, avg, true);
        let targ = bridge.spawn_actor(
            2,
            backlot_bridge::TransformPod {
                position: [0.0, 0.50, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            avg,
            false,
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let scene_hash = hash_canonical_str("test.exec-4a:combo");
        runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut cmds)
            .unwrap();

        let mut nudges = AlignmentNudgeStore::default();
        nudges.set(
            NudgeKey {
                scene_hash,
                skel_a: avg.hash,
                skel_b: avg.hash,
            },
            AlignmentNudge {
                dx_m: 0.05,
                dy_m: -0.02,
                dz_m: 0.03,
                yaw_rad: 0.0,
            },
        );

        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        let mut all_cmds = Vec::new();
        for t in 1..=6u64 {
            bridge.capture_snapshot(t, &mut snap);
            runner.tick_with_nudges(&mut manager, &snap, &DummyCtx, Some(&nudges), &mut cmds);
            let st: Vec<_> = cmds
                .iter()
                .cloned()
                .map(|command| backlot_bridge::StampedCommand {
                    issued_tick: t,
                    command,
                })
                .collect();
            all_cmds.append(&mut cmds);
            bridge.execute_commands(t, &st);
        }

        assert!(all_cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::PlayLayeredClip { additive: true, .. })));
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::TriggerAudioCue { cue, volume, .. }
                if *cue == hash_canonical_str("punch_hit") && (*volume - 0.75).abs() < 1e-5
        )));
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SwapVariation { slot: 11, drawable: 4, texture: 1, .. }
        )));
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetEuphoriaStiffness { actor, stiffness, .. }
                if *actor == targ && (*stiffness - 0.45).abs() < 1e-5
        )));
        // Verify bone-center [0, 0, 0] pin pushes outward onto target's front chest surface
        // along the right-shoulder -> Spine3 approach vector, and applies the (+0.05, -0.02) nudge.
        let r_shoulder = snap
            .bones_for(snap.actors.iter().find(|a| a.handle == init).unwrap())
            .iter()
            .find_map(|&(id, tf)| (id == backlot_bridge::bones::SKEL_R_UPPER_ARM).then_some(tf.position_vec3()))
            .unwrap();
        let spine3 = snap
            .bones_for(snap.actors.iter().find(|a| a.handle == targ).unwrap())
            .iter()
            .find_map(|&(id, tf)| (id == backlot_bridge::bones::SKEL_SPINE3).then_some(tf.position_vec3()))
            .unwrap();
        let approach = glam::Vec3::new(r_shoulder.x - spine3.x, r_shoulder.y - spine3.y, 0.0);
        let auto_cleared = compute_region_surface_clearance_with_context_m(
            avg,
            Some("SKEL_Spine3"),
            glam::Vec3::ZERO,
            Some(avg),
            Some(backlot_bridge::LimbSlot::RightHand),
            Some(approach),
        );
        assert!(
            auto_cleared.y < -0.18,
            "zero-offset bone-center pin on Average should push out to front chest surface, got {auto_cleared:?}"
        );
        let expected_x = spine3.x + auto_cleared.x + 0.05;
        let expected_y = spine3.y + auto_cleared.y - 0.02;
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetTwoBoneIkPin { target_world, weight, .. }
                if *weight > 0.4
                    && (target_world[0] - expected_x).abs() < 1e-4
                    && (target_world[1] - expected_y).abs() < 1e-4
        )));
    }

    #[test]
    fn scenerunner_branches_on_window_input_and_meter_triggers() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.branch-4a"
name = "Branch 4A"
version = "0.1.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "branch"
display_name = "Branch"
entry_node = "open"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "open"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@b"
  anim_clip = "open_a"
  bone_mask = "full"
  [[scenes.nodes.windows]]
  kind = "parry"
  role = "initiator"
  start_sec = 0.1
  end_sec = 1.0
  input_action = "counter"
[[scenes.nodes]]
id = "countered"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@b"
  anim_clip = "counter_a"
  bone_mask = "full"
[[scenes.nodes]]
id = "exhausted"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@b"
  anim_clip = "ex_a"
  bone_mask = "full"
[[scenes.edges]]
from = "open"
to = "countered"
trigger = "on_window"
[[scenes.edges]]
from = "countered"
to = "exhausted"
trigger = "on_meter"
conditions = [{ kind = "meter_gte", role = "initiator", meter = "stamina", value = 0.5 }]
"#,
        )
        .unwrap();

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), EntityHandle::new(1, 1));
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.branch-4a:branch"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();

        let world = WorldSnapshot {
            delta_sec: 0.2,
            ..Default::default()
        };
        // Tick 1 opens parry window [0.1, 1.0].
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        assert_eq!(runner.current_node_id(sid), Some("open"));
        assert_eq!(runner.active_windows(sid).len(), 1);

        // Submitting matching counter input triggers OnWindow -> countered!
        assert!(runner.submit_input(sid, "initiator", "counter"));
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        // DummyCtx returns stamina = 0.8 >= 0.5, so countered -> OnMeter -> exhausted on subsequent tick.
        assert!(matches!(
            runner.current_node_id(sid),
            Some("countered") | Some("exhausted")
        ));
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        assert_eq!(runner.current_node_id(sid), Some("exhausted"));
    }

    struct TagAwareCtx {
        stamina: f32,
        tags: Vec<(EntityHandle, InternedId)>,
    }
    impl ActorContextView for TagAwareCtx {
        fn tick(&self) -> TickId { 1 }
        fn core_meter(&self, _: EntityHandle, meter: CoreMeter) -> Option<f32> {
            match meter {
                CoreMeter::Stamina => Some(self.stamina),
                _ => Some(0.5),
            }
        }
        fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> { None }
        fn has_status_tag(&self, actor: EntityHandle, tag: InternedId) -> bool {
            self.tags.contains(&(actor, tag))
        }
        fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 { 0.5 }
        fn evaluate_willingness(&self, _: EntityHandle, _: &[EntityHandle], _: &[InternedId]) -> WillingnessResult {
            WillingnessResult { accepted: true, score: 1.0, reason_tag: 0 }
        }
    }

    #[test]
    fn partial_override_lints_streams_replaces_role_and_falls_back_by_priority() {
        let base_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.combat-base"
name = "Combat Base"
version = "1.0.0"

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[bone_masks.upper_body]
mode = "override"
bones = ["SKEL_Spine3"]
include_children = true

[[scenes]]
id = "grapple"
display_name = "Grapple"
entry_node = "clinch"
camera_hint = "tight_shoulder_orbit"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "clinch"
duration_sec = 0.6
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@base@init"
  anim_clip = "clinch_init"
  bone_mask = "full_body"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "acme@base@targ"
  anim_clip = "clinch_targ"
  bone_mask = "full_body"
"#,
        )
        .unwrap();

        // Pure override-only pack (no [[scenes]], references bone_mask defined in base pack).
        let override_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "modder.clinch-overrides"
name = "Clinch Partial Overrides"
version = "1.0.0"

[[overrides]]
id = "high_heavy_clinch"
target_scene = "acme.combat-base:grapple"
target_node = "clinch"
priority = 90
facial_expression = "fierce_scowl"
camera_hint = "dynamic_combat_orbit"
conditions = [{ kind = "has_tag", role = "initiator", tag = "heavy_brawler" }]
  [[overrides.clip_replacements]]
  role = "initiator"
  anim_dict = "modder@override@heavy"
  anim_clip = "heavy_clinch_init"
  bone_mask = "upper_body"
  [[overrides.audio_cues]]
  time_sec = 0.1
  kind = "audio_cue"
  role = "initiator"
  params = { cue = "heavy_grunt", volume = 0.9 }

[[overrides]]
id = "low_fallback_clinch"
target_scene = "acme.combat-base:grapple"
target_node = "clinch"
priority = 30
conditions = [{ kind = "meter_gte", role = "initiator", meter = "stamina", value = 0.5 }]
  [[overrides.clip_replacements]]
  role = "initiator"
  anim_dict = "modder@override@light"
  anim_clip = "light_clinch_init"
  bone_mask = "full_body"
"#,
        )
        .unwrap();

        let issues = lint_manifest(&override_pack);
        assert!(
            issues.iter().all(|i| i.severity != LintSeverity::Error),
            "pure override pack must lint with 0 errors, got: {issues:?}"
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[base_pack.clone(), override_pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let init = EntityHandle::new(10, 1);
        let targ = EntityHandle::new(20, 1);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let scene_hash = hash_canonical_str("acme.combat-base:grapple");

        // 1. High-priority condition true -> replaces initiator clip, keeps target base clip,
        //    fires override audio cue + facial expression, and releases override dicts cleanly.
        let sid = runner
            .start_scene(&mut manager, scene_hash, roles.clone(), None, &mut cmds)
            .unwrap();
        let heavy_dict = joaat("modder@override@heavy") as u64;
        let light_dict = joaat("modder@override@light") as u64;
        let base_targ_dict = joaat("acme@base@targ") as u64;
        assert_eq!(manager.ledger.refcount(heavy_dict).active_scene_refs, 1);
        assert_eq!(manager.ledger.refcount(light_dict).active_scene_refs, 1);

        let ctx_high = TagAwareCtx {
            stamina: 0.8,
            tags: vec![(init, hash_canonical_str("heavy_brawler"))],
        };
        let world_step = WorldSnapshot {
            delta_sec: 0.35,
            ..Default::default()
        };
        let mut tick_cmds = Vec::new();
        runner.tick(&mut manager, &world_step, &ctx_high, &mut tick_cmds);

        // Initiator got override clip with upper_body mask; target preserved base clip.
        assert!(tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::PlayLayeredClip { actor, dict, clip, bone_mask, .. }
                if *actor == init
                    && *dict == heavy_dict
                    && *clip == joaat("heavy_clinch_init") as u64
                    && *bone_mask == hash_canonical_str("upper_body")
        )));
        assert!(tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::PlayLayeredClip { actor, dict, clip, .. }
                if *actor == targ
                    && *dict == base_targ_dict
                    && *clip == joaat("clinch_targ") as u64
        )));
        assert!(tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::TriggerAudioCue { actor, cue, .. }
                if *actor == init && *cue == hash_canonical_str("heavy_grunt")
        )));
        assert!(tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetFacialExpression { expression, weight, .. }
                if *expression == hash_canonical_str("fierce_scowl") && *weight > 0.0
        )));

        // Advance past node duration to finish scene.
        let mut end_cmds = Vec::new();
        runner.tick(&mut manager, &world_step, &ctx_high, &mut end_cmds);
        assert_eq!(runner.active_count(), 0);
        // StopLayeredClip must stop the overridden upper_body mask for initiator.
        assert!(end_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::StopLayeredClip { actor, bone_mask, .. }
                if *actor == init && *bone_mask == hash_canonical_str("upper_body")
        )));
        // Facial expression must be zeroed on exit.
        assert!(end_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetFacialExpression { expression, weight, .. }
                if *expression == hash_canonical_str("fierce_scowl") && *weight == 0.0
        )));
        assert!(end_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ClearCinematicCamera { scene, .. } if *scene == sid
        )));

        // 2. Priority fallback: high condition false, low condition true -> selects low_fallback_clinch.
        let ctx_low = TagAwareCtx {
            stamina: 0.7,
            tags: Vec::new(),
        };
        let snap_ref = manager.current();
        let matched = resolve_active_override(&snap_ref, scene_hash, "clinch", &roles, &ctx_low).unwrap();
        assert_eq!(matched.id, "low_fallback_clinch");

        // 3. Base fallback: both override conditions false -> returns None.
        let ctx_none = TagAwareCtx {
            stamina: 0.1,
            tags: Vec::new(),
        };
        assert!(resolve_active_override(&snap_ref, scene_hash, "clinch", &roles, &ctx_none).is_none());

        // Hot-reload to empty packs -> zero streaming leaks.
        manager.swap_packs(&[], &mut cmds);
        assert_eq!(manager.ledger.active_dict_count(), 0);
    }

    #[test]
    fn override_linter_rejects_invalid_overrides_and_empty_packs() {
        let empty_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.empty"
name = "Empty"
version = "1.0.0"
"#,
        )
        .unwrap();
        assert!(lint_manifest(&empty_pack).iter().any(|i| i.code == "E0203"));

        let bad_overrides = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.bad-override"
name = "Bad Override"
version = "1.0.0"

[[overrides]]
id = "dup"
target_scene = "invalid_no_colon"
target_node = ""

[[overrides]]
id = "dup"
target_scene = "acme.valid-pack:scene_a"
target_node = "node_1"
  [[overrides.clip_replacements]]
  role = "initiator"
  anim_dict = ""
  anim_clip = "c"
  bone_mask = ""
"#,
        )
        .unwrap();
        let issues = lint_manifest(&bad_overrides);
        assert!(issues.iter().any(|i| i.code == "E0215"));
        assert!(issues.iter().any(|i| i.code == "E0216"));
        assert!(issues.iter().any(|i| i.code == "E0217"));
        assert!(issues.iter().any(|i| i.code == "W0205"));
        assert!(issues.iter().any(|i| i.code == "E0218"));
    }

    #[test]
    fn spring_arm_cinematic_camera_activates_during_playing_and_clears_on_end_and_abort() {
        let (_, fov_shoulder, _) = resolve_camera_preset("tight_shoulder_orbit");
        let (_, fov_combat, _) = resolve_camera_preset("dynamic_combat_orbit");
        let (_, fov_soft, _) = resolve_camera_preset("close_orbit_soft");
        let (_, fov_low, _) = resolve_camera_preset("low_ground_orbit");
        let (_, fov_def, _) = resolve_camera_preset("unknown_custom_hint");
        assert!(fov_shoulder > 0.0 && fov_combat > 0.0 && fov_soft > 0.0 && fov_low > 0.0 && fov_def > 0.0);

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.cam-test"
name = "Cam Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "duel"
display_name = "Duel"
entry_node = "stance"
camera_hint = "tight_shoulder_orbit"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "stance"
duration_sec = 0.4
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@cam"
  anim_clip = "stance_a"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let avg = SkeletonMetrics::preset_average();
        let mut bridge = backlot_bridge::MockBridge::new(0.1);
        let init = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod { position: [1.0, 2.0, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] },
            avg,
            true,
        );
        let targ = bridge.spawn_actor(
            2,
            backlot_bridge::TransformPod { position: [1.0, 2.5, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] },
            avg,
            false,
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let scene_hash = hash_canonical_str("acme.cam-test:duel");

        // 1. Natural completion activates camera during Playing and clears on end.
        let sid1 = runner
            .start_scene(&mut manager, scene_hash, roles.clone(), None, &mut cmds)
            .unwrap();
        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        let mut saw_set_cam = false;
        for t in 1..=6u64 {
            bridge.capture_snapshot(t, &mut snap);
            runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
            if cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetCinematicCamera {
                    scene,
                    preset,
                    focus_world,
                    spring_arm_collision: true,
                    ..
                } if *scene == sid1
                    && *preset == hash_canonical_str("tight_shoulder_orbit")
                    && (focus_world[0] - 1.0).abs() < 1e-4
                    && (focus_world[1] - 2.25).abs() < 1e-4
                    && (focus_world[2] - 0.95).abs() < 1e-4
            )) {
                saw_set_cam = true;
            }
            let st: Vec<_> = cmds
                .drain(..)
                .map(|command| backlot_bridge::StampedCommand { issued_tick: t, command })
                .collect();
            bridge.execute_commands(t, &st);
        }
        assert!(saw_set_cam, "SetCinematicCamera must fire during Playing");
        assert_eq!(runner.active_count(), 0);
        assert_eq!(bridge.active_camera_count(), 0, "camera must clear on completion");

        // 2. Mid-scene abort also emits ClearCinematicCamera and leaves active_camera_count() == 0.
        let sid2 = runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut cmds)
            .unwrap();
        bridge.capture_snapshot(7, &mut snap);
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
        let st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 7, command })
            .collect();
        bridge.execute_commands(7, &st);
        assert_eq!(bridge.active_camera_count(), 1);

        assert!(runner.abort_scene(&mut manager, sid2, &mut cmds));
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ClearCinematicCamera { scene, .. } if *scene == sid2
        )));
        let st_abort: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 8, command })
            .collect();
        bridge.execute_commands(8, &st_abort);
        assert_eq!(bridge.active_camera_count(), 0, "camera must clear on abort");
    }

    #[test]
    fn resolve_pack_load_order_sorts_dependencies_and_reports_all_issue_codes() {
        let base_toml = SAMPLE_PACK_V1;
        let override_toml = r#"
schema_version = 1
[pack]
id = "acme.aaa-combat-overrides"
name = "Combat Overrides"
version = "1.0.0"

[dependencies]
"acme.grappling-core" = "^1.0.0"

[[overrides]]
id = "quick_grab"
target_scene = "acme.grappling-core:wall_pin"
target_node = "grab"
priority = 80
camera_hint = "close_orbit_soft"
"#;

        let base = parse_manifest_toml(base_toml).unwrap();
        let over = parse_manifest_toml(override_toml).unwrap();

        // Even though "acme.aaa-combat-overrides" sorts lexicographically before
        // "acme.grappling-core", dependency order MUST place base first.
        let ordered = resolve_pack_load_order(vec![over.clone(), base.clone()]).unwrap();
        let ids: Vec<&str> = ordered.iter().map(|p| p.pack.id.as_str()).collect();
        assert_eq!(ids, vec!["acme.grappling-core", "acme.aaa-combat-overrides"]);

        // E0220: missing required dependency
        let err_missing = resolve_pack_load_order(vec![over.clone()]).unwrap_err();
        assert!(err_missing.iter().any(|i| i.code == "E0220"));

        // E0221: incompatible dependency SemVer
        let mut mismatch_over = over.clone();
        mismatch_over
            .dependencies
            .insert("acme.grappling-core".into(), "^2.0.0".into());
        let err_semver = resolve_pack_load_order(vec![base.clone(), mismatch_over]).unwrap_err();
        assert!(err_semver.iter().any(|i| i.code == "E0221"));

        // E0222: active pack conflict
        let mut conflicting_over = over.clone();
        conflicting_over
            .conflicts
            .insert("acme.grappling-core".into(), ">=1.0.0".into());
        let err_conflict =
            resolve_pack_load_order(vec![base.clone(), conflicting_over]).unwrap_err();
        assert!(err_conflict.iter().any(|i| i.code == "E0222"));

        // E0223: duplicate pack.id
        let err_dup = resolve_pack_load_order(vec![base.clone(), base.clone()]).unwrap_err();
        assert!(err_dup.iter().any(|i| i.code == "E0223"));

        // E0224: dependency cycle
        let mut cycle_a = base;
        cycle_a
            .dependencies
            .insert("acme.aaa-combat-overrides".into(), "^1.0.0".into());
        let err_cycle = resolve_pack_load_order(vec![cycle_a, over]).unwrap_err();
        assert!(err_cycle.iter().any(|i| i.code == "E0224"));
    }

    #[test]
    fn load_packs_from_dir_resolves_templates_in_dependency_order() {
        let templates_dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../templates");
        let loaded = load_packs_from_dir(&templates_dir).unwrap();
        let ids: Vec<&str> = loaded.packs.iter().map(|p| p.pack.id.as_str()).collect();
        assert_eq!(ids, vec!["acme.grappling-core", "acme.combat-overrides"]);
        assert_eq!(loaded.manifest_paths.len(), 2);
        assert!(loaded.latest_mtime_ms > 0);
    }

    #[test]
    fn pack_dir_watcher_detects_changes_and_handles_corrupt_toml() {
        struct TempDirGuard(std::path::PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let unique = format!(
            "backlot_watcher_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(root.join("base_pack")).unwrap();
        let _guard = TempDirGuard(root.clone());

        let base_manifest = root.join("base_pack").join("manifest.toml");
        std::fs::write(&base_manifest, SAMPLE_PACK_V1).unwrap();

        let mut watcher = PackDirWatcher::new(&root);
        assert_eq!(watcher.dir(), root.as_path());

        // First poll loads initial pack.
        let first = watcher
            .poll_reload()
            .expect("first poll must return Some")
            .expect("initial pack must load");
        assert_eq!(first.packs.len(), 1);
        assert_eq!(first.packs[0].pack.id, "acme.grappling-core");

        // Second unchanged poll returns None.
        assert!(watcher.poll_reload().is_none());

        // Adding a dependent override pack triggers reload with both packs in dependency order.
        std::fs::create_dir_all(root.join("override_pack")).unwrap();
        let override_manifest = root.join("override_pack").join("manifest.toml");
        std::fs::write(
            &override_manifest,
            r#"
schema_version = 1
[pack]
id = "acme.aaa-watcher-override"
name = "Watcher Override"
version = "1.0.0"
[dependencies]
"acme.grappling-core" = "^1.0.0"
[[overrides]]
id = "watch_ov"
target_scene = "acme.grappling-core:wall_pin"
target_node = "grab"
camera_hint = "close_orbit_soft"
"#,
        )
        .unwrap();

        let second = watcher
            .poll_reload()
            .expect("added pack must trigger reload")
            .expect("valid added pack must succeed");
        let ids: Vec<&str> = second.packs.iter().map(|p| p.pack.id.as_str()).collect();
        assert_eq!(ids, vec!["acme.grappling-core", "acme.aaa-watcher-override"]);

        // Editing an existing manifest triggers reload.
        std::fs::write(&base_manifest, SAMPLE_PACK_V2).unwrap();
        let third = watcher
            .poll_reload()
            .expect("edited pack must trigger reload")
            .expect("valid edited pack must succeed");
        assert_eq!(third.packs[0].pack.version, "1.1.0");

        // Corrupting TOML returns Some(Err(...)) with E0225 without panicking.
        std::fs::write(&override_manifest, "not = [valid toml").unwrap();
        let fourth = watcher
            .poll_reload()
            .expect("corrupted file must trigger reload")
            .expect_err("corrupted TOML must return Err");
        assert!(fourth.iter().any(|i| i.code == "E0225"));
    }

    #[test]
    fn dicts_ready_blocks_playing_on_real_tick_when_empty_including_solo_scenes() {
        let solo_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.solo-stream"
name = "Solo Stream"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "solo_emote"
display_name = "Solo Emote"
entry_node = "wave"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "wave"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@solo@wave"
  anim_clip = "wave_a"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let mut bridge = backlot_bridge::MockBridge::new(0.1);
        let actor = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[solo_pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        let scene_hash = hash_canonical_str("test.solo-stream:solo_emote");
        let sid = runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut cmds)
            .unwrap();

        // Tick 1: bridge has NOT received RequestAnimDict yet, so loaded_anim_dicts is empty.
        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        bridge.capture_snapshot(1, &mut snap);
        assert!(snap.loaded_anim_dicts.is_empty());
        let mut tick1_cmds = Vec::new();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut tick1_cmds);
        assert!(
            matches!(
                runner.scene_phase(sid),
                Some(ScenePhase::Approaching { mover, .. }) if !mover.is_valid()
            ),
            "solo scene must wait in Approaching with INVALID mover when dicts are not loaded"
        );
        assert!(!tick1_cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::PlayLayeredClip { .. })));

        // Now deliver initial RequestAnimDict commands to bridge; on tick 2 dict is loaded.
        let st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand {
                issued_tick: 1,
                command,
            })
            .collect();
        bridge.execute_commands(1, &st);

        bridge.capture_snapshot(2, &mut snap);
        assert!(!snap.loaded_anim_dicts.is_empty());
        let mut tick2_cmds = Vec::new();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut tick2_cmds);
        assert!(matches!(runner.scene_phase(sid), Some(ScenePhase::Playing)));
        assert!(
            !tick2_cmds
                .iter()
                .any(|c| matches!(c, SceneCommand::CancelNavigation { .. })),
            "solo scene with INVALID mover must not emit CancelNavigation"
        );
        assert!(tick2_cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::PlayLayeredClip { .. })));
    }

    #[test]
    fn node_transition_stops_dropped_masks_resets_euphoria_and_zeros_ik_pins() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.h8-cleanup"
name = "H8 Cleanup"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[bone_masks.upper]
mode = "additive"
bones = ["SKEL_Spine3"]

[[scenes]]
id = "cleanup_flow"
display_name = "Cleanup Flow"
entry_node = "node_a"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "node_a"
duration_sec = 0.35
euphoria_stiffness = { initiator = 0.8 }
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@h8"
  anim_clip = "a_init"
  bone_mask = "full"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@h8"
  anim_clip = "a_targ"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Spine3"
  weight_curve = [[0.0, 1.0], [0.2, 1.0], [0.25, 0.0], [0.35, 0.0]]
  [[scenes.nodes.keyframes]]
  time_sec = 0.05
  kind = "euphoria_pulse"
  role = "target"
  params = { stiffness = 0.4, damping = 0.5 }

[[scenes.nodes]]
id = "node_b"
duration_sec = 0.3
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@h8"
  anim_clip = "b_init"
  bone_mask = "upper"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@h8"
  anim_clip = "b_targ"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Head"
  weight_curve = [[0.0, 1.0], [0.3, 1.0]]

[[scenes.edges]]
from = "node_a"
to = "node_b"
trigger = "on_complete"
"#,
        )
        .unwrap();

        let avg = SkeletonMetrics::preset_average();
        let mut bridge = backlot_bridge::MockBridge::new(0.1);
        let init = bridge.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, avg, true);
        let targ = bridge.spawn_actor(
            2,
            backlot_bridge::TransformPod {
                position: [0.0, 0.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            avg,
            false,
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let scene_hash = hash_canonical_str("test.h8-cleanup:cleanup_flow");
        runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut cmds)
            .unwrap();

        // Pre-load dicts so tick 1 enters Playing cleanly.
        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        let mut saw_right_hand_zeroed_on_curve = false;
        let mut saw_dropped_full_mask_stopped = false;
        let mut saw_init_euphoria_reset_on_transition = false;
        let mut saw_targ_pulse_euphoria_reset_on_transition = false;
        let mut saw_left_hand_zeroed_on_end = false;

        for t in 1..=10u64 {
            bridge.capture_snapshot(t, &mut snap);
            let mut tick_cmds = Vec::new();
            runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);

            if tick_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetTwoBoneIkPin { actor, limb, weight, .. }
                    if *actor == init && *limb == backlot_bridge::LimbSlot::RightHand && *weight == 0.0
            )) {
                saw_right_hand_zeroed_on_curve = true;
            }
            if tick_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::StopLayeredClip { actor, bone_mask, .. }
                    if *actor == init && *bone_mask == hash_canonical_str("full")
            )) {
                saw_dropped_full_mask_stopped = true;
            }
            if tick_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetEuphoriaStiffness { actor, stiffness, .. }
                    if *actor == init && *stiffness == 0.0
            )) {
                saw_init_euphoria_reset_on_transition = true;
            }
            if tick_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetEuphoriaStiffness { actor, stiffness, .. }
                    if *actor == targ && *stiffness == 0.0
            )) {
                saw_targ_pulse_euphoria_reset_on_transition = true;
            }
            if runner.active_count() == 0
                && tick_cmds.iter().any(|c| matches!(
                    c,
                    SceneCommand::SetTwoBoneIkPin { actor, limb, weight, .. }
                        if *actor == init && *limb == backlot_bridge::LimbSlot::LeftHand && *weight == 0.0
                ))
            {
                saw_left_hand_zeroed_on_end = true;
            }
        }

        assert_eq!(runner.active_count(), 0);
        assert!(
            saw_right_hand_zeroed_on_curve,
            "IK pin must emit weight=0.0 when weight_curve drops to 0"
        );
        assert!(
            saw_dropped_full_mask_stopped,
            "node transition must emit StopLayeredClip for dropped bone mask"
        );
        assert!(
            saw_init_euphoria_reset_on_transition,
            "node transition must reset node euphoria_stiffness"
        );
        assert!(
            saw_targ_pulse_euphoria_reset_on_transition,
            "node transition must reset EuphoriaPulse stiffness"
        );
        assert!(
            saw_left_hand_zeroed_on_end,
            "scene end must zero remaining active IK pins"
        );
    }

    #[test]
    fn set_scene_intensity_rejects_nan_and_respects_active_overrides() {
        let base_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.int-base"
name = "Int Base"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[bone_masks.upper]
mode = "override"
bones = ["SKEL_Spine3"]

[[scenes]]
id = "duel"
display_name = "Duel"
entry_node = "engage"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "engage"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@int@base"
  anim_clip = "base_a"
  bone_mask = "full"
  rate = 1.0
"#,
        )
        .unwrap();

        let ov_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.int-ov"
name = "Int Ov"
version = "1.0.0"
[[overrides]]
id = "fast_upper"
target_scene = "test.int-base:duel"
target_node = "engage"
priority = 90
  [[overrides.clip_replacements]]
  role = "initiator"
  anim_dict = "test@int@ov"
  anim_clip = "ov_a"
  bone_mask = "upper"
  rate = 2.0
"#,
        )
        .unwrap();

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[base_pack, ov_pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let init = EntityHandle::new(1, 1);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.int-base:duel"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();

        // NaN and Inf must be rejected.
        let mut icmds = Vec::new();
        assert!(!runner.set_scene_intensity(sid, f32::NAN, &mut icmds));
        assert!(!runner.set_scene_intensity(sid, f32::INFINITY, &mut icmds));
        assert!(icmds.is_empty());

        // While still PendingEntry, setting finite intensity succeeds silently (no playback cmds yet).
        assert!(runner.set_scene_intensity(sid, 0.25, &mut icmds));
        assert!(icmds.is_empty());

        // Advance into Playing via synthetic snapshot.
        let world = WorldSnapshot {
            delta_sec: 0.1,
            ..Default::default()
        };
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        assert!(matches!(runner.scene_phase(sid), Some(ScenePhase::Playing)));

        // Now set_scene_intensity(1.0) -> rate_scale = 1.5, overridden base_rate = 2.0 => 3.0 on `upper` mask.
        assert!(runner.set_scene_intensity(sid, 1.0, &mut icmds));
        assert!(icmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetPlaybackRate { actor, bone_mask, rate }
                if *actor == init
                    && *bone_mask == hash_canonical_str("upper")
                    && (*rate - 3.0).abs() < 1e-4
        )));
    }

    #[test]
    fn start_scene_rejects_missing_required_role_and_duplicate_actor_across_scenes() {
        let pack = parse_manifest_toml(SAMPLE_PACK_V1).unwrap();
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let scene_hash = hash_canonical_str("acme.grappling-core:wall_pin");

        let a = EntityHandle::new(1, 1);
        let b = EntityHandle::new(2, 1);
        let c = EntityHandle::new(3, 1);

        // Missing required role "target" must be rejected with zero side effects.
        let mut incomplete = BTreeMap::new();
        incomplete.insert("initiator".into(), a);
        let mut reject_cmds = Vec::new();
        assert!(runner
            .start_scene(&mut manager, scene_hash, incomplete, None, &mut reject_cmds)
            .is_none());
        assert!(reject_cmds.is_empty());

        // Valid scene start succeeds.
        let mut roles1 = BTreeMap::new();
        roles1.insert("initiator".into(), a);
        roles1.insert("target".into(), b);
        let sid1 = runner
            .start_scene(&mut manager, scene_hash, roles1, None, &mut cmds)
            .unwrap();

        // Second concurrent scene reusing actor `b` must be rejected.
        let mut roles2 = BTreeMap::new();
        roles2.insert("initiator".into(), c);
        roles2.insert("target".into(), b);
        reject_cmds.clear();
        assert!(runner
            .start_scene(&mut manager, scene_hash, roles2, None, &mut reject_cmds)
            .is_none());
        assert!(reject_cmds.is_empty());
        assert_eq!(runner.active_count(), 1);
        assert!(runner.abort_scene(&mut manager, sid1, &mut cmds));
    }

    #[test]
    fn cross_pack_shared_bone_masks_pass_load_packs_from_dir() {
        struct TempDirGuard(std::path::PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let unique = format!(
            "backlot_shared_mask_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(root.join("base_pack")).unwrap();
        std::fs::create_dir_all(root.join("child_pack")).unwrap();
        let _guard = TempDirGuard(root.clone());

        std::fs::write(root.join("base_pack/manifest.toml"), SAMPLE_PACK_V1).unwrap();
        std::fs::write(
            root.join("child_pack/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.aaa-child-scenes"
name = "Child Scenes"
version = "1.0.0"

[dependencies]
"acme.grappling-core" = "^1.0.0"

[[scenes]]
id = "child_scene"
display_name = "Child Scene"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@child"
  anim_clip = "c1"
  bone_mask = "full_body"
"#,
        )
        .unwrap();

        let loaded = load_packs_from_dir(&root).expect("shared bone_mask from dependency must pass");
        let ids: Vec<&str> = loaded.packs.iter().map(|p| p.pack.id.as_str()).collect();
        assert_eq!(ids, vec!["acme.grappling-core", "acme.aaa-child-scenes"]);
    }

    #[test]
    fn linter_rejects_nan_in_weight_curve_and_windows_and_validates_templates() {
        let mut pack = parse_manifest_toml(SAMPLE_PACK_V1).unwrap();
        pack.scenes[0].nodes[0].ik_pins.push(manifest::IkPinSpec {
            source_role: "initiator".into(),
            limb: manifest::IkLimb::RightHand,
            target_kind: manifest::IkTargetKind::WorldGround,
            target_role: None,
            target_bone: None,
            offset_local: [0.0, 0.0, 0.0],
            pole_hint_bone: None,
            weight_curve: vec![[f32::NAN, 0.5]],
        });
        pack.scenes[0].nodes[0].windows.push(manifest::ActionWindowSpec {
            kind: manifest::ActionWindowKind::Hit,
            role: "initiator".into(),
            start_sec: f32::NAN,
            end_sec: 0.4,
            input_action: None,
        });

        let issues = lint_manifest(&pack);
        assert!(issues.iter().any(|i| i.code == "E0208"));
        assert!(issues.iter().any(|i| i.code == "E0209"));

        // Verify both repo templates still lint with 0 errors.
        let sample = parse_manifest_toml(include_str!(
            "../../../templates/sample-anim-pack/manifest.toml"
        ))
        .unwrap();
        let sample_ov = parse_manifest_toml(include_str!(
            "../../../templates/sample-override-pack/manifest.toml"
        ))
        .unwrap();
        assert!(lint_manifest(&sample)
            .iter()
            .all(|i| i.severity != LintSeverity::Error));
        assert!(lint_manifest(&sample_ov)
            .iter()
            .all(|i| i.severity != LintSeverity::Error));
    }

    #[test]
    fn ik_probe_handles_elevated_ground_z_and_extreme_u16_max_skeleton() {
        let tall = SkeletonMetrics::preset_6ft5();
        let short = SkeletonMetrics::preset_5ft0();
        let elevated = solve_pair_alignment_probe(tall, short, 0.55, 50.0, true, 48.0, [0.0; 3]);
        assert!(elevated.foot_penetration_mm < 1.0);
        assert!(!elevated.pole_flip_detected);
        assert!(elevated.hand_error_mm < 5.0);
        assert!(elevated
            .actor_a_joints_2d
            .iter()
            .all(|(_, xy)| xy[0].is_finite() && xy[1].is_finite()));
        // Knee Z must be near ground_z (~50.5m), not at ~25m.
        let knee = elevated
            .actor_a_joints_2d
            .iter()
            .find(|(n, _)| n == "knee")
            .unwrap();
        assert!(knee.1[1] > 49.5 && knee.1[1] < 51.5);

        let extreme = SkeletonMetrics {
            pelvis_height_mm: u16::MAX,
            shoulder_height_mm: u16::MAX,
            shoulder_width_mm: u16::MAX,
            arm_span_mm: u16::MAX,
            upper_leg_mm: u16::MAX,
            lower_leg_mm: u16::MAX,
            heel_offset_mm: u16::MAX,
            torso_depth_mm: u16::MAX,
            chest_depth_mm: u16::MAX,
            chest_width_mm: u16::MAX,
            chest_anterior_mm: u16::MAX,
            chest_posterior_mm: u16::MAX,
            belly_depth_mm: u16::MAX,
            waist_width_mm: u16::MAX,
            belly_anterior_mm: u16::MAX,
            belly_posterior_mm: u16::MAX,
            pelvis_depth_mm: u16::MAX,
            hip_width_mm: u16::MAX,
            pelvis_anterior_mm: u16::MAX,
            pelvis_posterior_mm: u16::MAX,
            limb_radius_mm: u16::MAX,
            arm_radius_mm: u16::MAX,
            thigh_radius_mm: u16::MAX,
            hash: 0xDEAD,
        };
        let report = solve_pair_alignment_probe(
            extreme,
            extreme,
            f32::NAN,
            f32::INFINITY,
            true,
            f32::NAN,
            [f32::NAN, 0.0, f32::NEG_INFINITY],
        );
        assert_eq!(report.actor_a_height_mm, u16::MAX);
        assert!(report.pelvis_drop_mm.is_finite());
        assert!(report.knee_flex_deg.is_finite());
        assert!(report.foot_penetration_mm.is_finite());
        assert!(report.hand_error_mm.is_finite());
        assert!(report
            .actor_a_joints_2d
            .iter()
            .all(|(_, xy)| xy[0].is_finite() && xy[1].is_finite()));
        assert_eq!(report.actor_b_joints_2d.len(), 7);
        assert!(report
            .actor_b_joints_2d
            .iter()
            .all(|(_, xy)| xy[0].is_finite() && xy[1].is_finite()));
    }

    #[test]
    fn rotated_actor_ik_pin_offsets_and_poles_rotate_with_orientation() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.rot-ik"
name = "Rotated IK"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "rot_pin"
display_name = "Rot Pin"
entry_node = "hold"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@rot"
  anim_clip = "hold_a"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Spine3"
  offset_local = [0.0, 0.20, 0.0]
  weight_curve = [[0.0, 1.0], [1.0, 1.0]]
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_foot"
  target_kind = "world_ground"
  offset_local = [0.0, 0.30, 0.05]
  weight_curve = [[0.0, 1.0], [1.0, 1.0]]
"#,
        )
        .unwrap();

        let avg = SkeletonMetrics::preset_average();
        let rot_90_z = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let mut bridge = backlot_bridge::MockBridge::new(0.1);
        let init = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::from_glam(glam::Vec3::new(0.0, 0.0, 10.0), rot_90_z),
            avg,
            true,
        );
        let targ = bridge.spawn_actor(
            2,
            backlot_bridge::TransformPod::from_glam(glam::Vec3::new(0.0, 0.40, 10.0), rot_90_z),
            avg,
            false,
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.rot-ik:rot_pin"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();

        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        bridge.capture_snapshot(1, &mut snap);
        let mut tick_cmds = Vec::new();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);

        // Canonical z_up_rh (-Y forward): hand elbow pole is local (0, +0.15, z), knee pole is local (0, -0.40, z).
        // +90 deg around Z maps local (0, +y, z) -> (-y, 0, z) and local (0, -y, z) -> (+y, 0, z).
        let hand_pin = tick_cmds.iter().find_map(|c| match c {
            SceneCommand::SetTwoBoneIkPin {
                limb: backlot_bridge::LimbSlot::RightHand,
                target_world,
                pole_world,
                ..
            } => Some((*target_world, *pole_world)),
            _ => None,
        });
        let (hand_target, hand_pole) = hand_pin.expect("must emit RightHand IK pin");
        assert!(
            (hand_target[0] - (-0.20)).abs() < 1e-4 && (hand_target[1] - 0.40).abs() < 1e-4,
            "role_bone offset_local must rotate by target orientation, got {hand_target:?}"
        );
        assert!(
            (hand_pole[0] - (-0.15)).abs() < 1e-4 && hand_pole[1].abs() < 1e-4,
            "hand pole must rotate with source actor orientation, got {hand_pole:?}"
        );

        let foot_pin = tick_cmds.iter().find_map(|c| match c {
            SceneCommand::SetTwoBoneIkPin {
                limb: backlot_bridge::LimbSlot::LeftFoot,
                target_world,
                pole_world,
                ..
            } => Some((*target_world, *pole_world)),
            _ => None,
        });
        let (foot_target, foot_pole) = foot_pin.expect("must emit LeftFoot IK pin");
        assert!(
            (foot_target[0] - (-0.30)).abs() < 1e-4
                && foot_target[1].abs() < 1e-4
                && (foot_target[2] - 10.05).abs() < 1e-4,
            "world_ground target must rotate offset and preserve src_pos.z, got {foot_target:?}"
        );
        assert!(
            (foot_pole[0] - 0.40).abs() < 1e-4 && foot_pole[1].abs() < 1e-4,
            "foot pole must rotate with source actor orientation, got {foot_pole:?}"
        );
    }

    #[test]
    fn max_retired_generations_force_drains_looping_scene_on_expired_generation() {
        let looping_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.loop-gen"
name = "Loop Gen"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "endless"
display_name = "Endless"
entry_node = "loop_node"
wanted_escalation = "silent"
visibility_tags = ["secret_tag"]
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "loop_node"
duration_sec = 0.5
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@loop@v1"
  anim_clip = "loop_a"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&looping_pack), &mut cmds);
        let mut runner = SceneRunner::default();
        let init = EntityHandle::new(1, 1);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.loop-gen:endless"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();

        // WantedEscalation::Silent must not expose visibility tag in active_scene_actor_tags or active_flag_tag.
        let mut actor_tags = Vec::new();
        runner.active_scene_actor_tags(&mut actor_tags);
        assert_eq!(actor_tags, vec![(init, None)]);
        assert_eq!(runner.active_flag_tag(), None);

        let world = WorldSnapshot {
            delta_sec: 0.2,
            ..Default::default()
        };
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        assert_eq!(runner.active_count(), 1);

        // Perform MAX_RETIRED_GENERATIONS swaps (Gen 1 -> Gen 9): Gen 1 is still within limit.
        for _ in 0..MAX_RETIRED_GENERATIONS {
            manager.swap_packs(&[], &mut cmds);
        }
        assert!(!manager.is_generation_expired(1));
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        assert_eq!(runner.active_count(), 1);

        // One more swap (Gen 10): Gen 1 is now expired (1 < 10 - 8).
        manager.swap_packs(&[], &mut cmds);
        assert!(manager.is_generation_expired(1));
        assert_eq!(manager.retired_over_limit_generations(), vec![1]);

        let mut drain_cmds = Vec::new();
        runner.tick(&mut manager, &world, &DummyCtx, &mut drain_cmds);
        assert_eq!(runner.active_count(), 0, "expired looping scene must drain");
        assert_eq!(manager.retired_generation_count(), 0);
        assert_eq!(manager.ledger.active_dict_count(), 0);
        assert!(drain_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::RestoreActorAppearance { scene, .. } if *scene == sid
        )));
    }

    #[test]
    fn bone_space_ik_target_and_pole_hint_bone_resolve_under_90deg_rotation() {
        use backlot_bridge::{bone_name_to_id, default_biped_bones, LimbSlot, MockBridge, TransformPod};
        use glam::{Quat, Vec3};

        let rot90 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let src_root = TransformPod::from_glam(Vec3::new(1.0, 2.0, 0.0), rot90);
        let dst_root = TransformPod::from_glam(Vec3::new(1.0, 2.2, 0.0), rot90);

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let src = bridge.spawn_actor(1, src_root, skel, false);
        let dst = bridge.spawn_actor(2, dst_root, skel, false);

        // Give dst a custom Spine3 bone transform shifted in local X so we verify true bone-space lookup.
        let mut dst_bones = default_biped_bones(dst_root, skel);
        let spine3_id = bone_name_to_id("SKEL_Spine3").unwrap();
        let custom_spine3 = TransformPod::from_glam(Vec3::new(1.0, 2.2, 1.55), rot90);
        for (id, tf) in &mut dst_bones {
            if *id == spine3_id {
                *tf = custom_spine3;
            }
        }
        bridge.set_actor_bones(dst, dst_bones);

        let src_bones = default_biped_bones(src_root, skel);
        let forearm_id = bone_name_to_id("SKEL_R_Forearm").unwrap();
        let expected_pole = src_bones
            .iter()
            .find_map(|&(id, tf)| (id == forearm_id).then_some(tf.position_vec3()))
            .unwrap();

        // Also test solve_bone_space_ik directly with live bones and empty-bones fallback.
        let live_sol = solve_bone_space_ik(
            &BoneSpaceIkInput {
                root_transform: src_root,
                skeleton: skel,
                limb: LimbSlot::RightHand,
                target_world: Vec3::new(1.2, 2.5, 1.4),
                pole_hint_bone: Some(forearm_id),
            },
            &src_bones,
        );
        assert!(live_sol.used_live_bones);
        assert!((Vec3::from_array(live_sol.pole_world) - expected_pole).length() < 1e-4);

        let fallback_sol = solve_bone_space_ik(
            &BoneSpaceIkInput {
                root_transform: src_root,
                skeleton: skel,
                limb: LimbSlot::RightHand,
                target_world: Vec3::new(1.2, 2.5, 1.4),
                pole_hint_bone: Some(forearm_id),
            },
            &[],
        );
        assert!(!fallback_sol.used_live_bones);

        let toml = r#"
schema_version = 1

[pack]
id = "test.bone-ik"
name = "Bone IK"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "reach"
display_name = "Reach"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "n1"
duration_sec = 2.0
[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "dict_a"
anim_clip = "clip_a"
bone_mask = "full"
[[scenes.nodes.ik_pins]]
source_role = "initiator"
limb = "right_hand"
target_kind = "role_bone"
target_role = "target"
target_bone = "SKEL_Spine3"
offset_local = [0.0, 0.25, 0.0]
pole_hint_bone = "SKEL_R_Forearm"
weight_curve = [[0.0, 1.0]]
"#;
        let pack = parse_manifest_toml(toml).unwrap();
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), src);
        roles.insert("target".into(), dst);
        runner
            .start_scene(&mut manager, hash_canonical_str("test.bone-ik:reach"), roles, None, &mut cmds)
            .unwrap();

        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut snap = WorldSnapshot::with_capacity(4, 64, 2, 2);
        bridge.capture_snapshot(1, &mut snap);
        let mut tick_cmds = Vec::new();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);

        let (tw, pw) = tick_cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetTwoBoneIkPin {
                    limb: LimbSlot::RightHand,
                    target_world,
                    pole_world,
                    ..
                } => Some((*target_world, *pole_world)),
                _ => None,
            })
            .expect("must emit RightHand IK pin");
        // offset_local [0, 0.25, 0] rotated by +90 deg Z -> [-0.25, 0, 0] added to custom_spine3 (1.0, 2.2, 1.55)
        assert!((tw[0] - 0.75).abs() < 1e-4 && (tw[1] - 2.2).abs() < 1e-4 && (tw[2] - 1.55).abs() < 1e-4);
        assert!((Vec3::from_array(pw) - expected_pole).length() < 1e-4);
    }

    #[test]
    fn prop_attach_and_guaranteed_detach_on_abort() {
        use backlot_bridge::{bone_name_to_id, MockBridge, TransformPod};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "test.prop-pack"
name = "Prop Pack"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "coffee"
display_name = "Coffee"
entry_node = "hold"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "dict_a"
anim_clip = "clip_a"
bone_mask = "full"
[[scenes.nodes.keyframes]]
time_sec = 0.05
kind = "prop_attach"
role = "initiator"
[scenes.nodes.keyframes.params]
prop = "prop_cs_coffee_cup"
bone = "SKEL_R_Hand"
offset = [0.01, 0.02, 0.03]
rot_deg = [10.0, 20.0, 30.0]
"#;
        let pack = parse_manifest_toml(toml).unwrap();
        assert!(lint_manifest(&pack).is_empty());

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        let sid = runner
            .start_scene(&mut manager, hash_canonical_str("test.prop-pack:coffee"), roles, None, &mut cmds)
            .unwrap();

        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
        bridge.capture_snapshot(1, &mut snap);
        snap.delta_sec = 0.1;
        let mut tick_cmds = Vec::new();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);

        let prop_hash = hash_canonical_str("prop_cs_coffee_cup");
        let hand_id = bone_name_to_id("SKEL_R_Hand").unwrap();
        assert!(tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::AttachProp {
                actor: a,
                scene,
                prop_model_hash,
                bone_id,
                ..
            } if *a == actor && *scene == sid && *prop_model_hash == prop_hash && *bone_id == hand_id
        )));

        let tick_st: Vec<_> = tick_cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 1, command })
            .collect();
        bridge.execute_commands(1, &tick_st);
        assert_eq!(bridge.active_prop_count(), 1);

        // Abort scene -> must emit DetachProp and clear MockBridge active_prop_count to 0
        let mut abort_cmds = Vec::new();
        assert!(runner.abort_scene(&mut manager, sid, &mut abort_cmds));
        assert!(abort_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::DetachProp {
                actor: a,
                scene,
                prop_model_hash,
            } if *a == actor && *scene == sid && *prop_model_hash == prop_hash
        )));
        let abort_st: Vec<_> = abort_cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 2, command })
            .collect();
        bridge.execute_commands(2, &abort_st);
        assert_eq!(bridge.active_prop_count(), 0);
    }

    #[test]
    fn dual_path_bclip_playback_emits_pose_overrides_and_zeros_on_teardown() {
        use std::sync::Arc;
        use backlot_bridge::{MockBridge, TransformPod};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "test.bclip-play"
name = "Bclip Play"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "greet"
display_name = "Greet"
entry_node = "wave"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "wave"
duration_sec = 1.0
[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "dict_a"
anim_clip = "clip_wave"
bone_mask = "full"
bclip_path = "clips/wave_initiator.bclip"
"#;
        let pack = parse_manifest_toml(toml).unwrap();
        assert!(lint_manifest(&pack).is_empty());

        let bclip = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1000,
                clip_id_hash: bclip::fnv1a_64(b"clip_wave"),
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.2, 0.0, 0.0]]),
                rotations: Some(vec![Quat::IDENTITY.to_array(), Quat::IDENTITY.to_array()]),
            }],
            root_motion: None,
            markers: vec![],
        };
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert("clips/wave_initiator.bclip", Arc::new(bclip));

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        let sid = runner
            .start_scene(&mut manager, hash_canonical_str("test.bclip-play:greet"), roles, None, &mut cmds)
            .unwrap();

        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
        bridge.capture_snapshot(1, &mut snap);
        snap.delta_sec = 0.25;
        let mut tick_cmds = Vec::new();
        runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut tick_cmds);

        assert!(tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { actor: a, weight, overrides, .. }
            if *a == actor && (*weight - 1.0).abs() < 1e-4 && !overrides.is_empty()
        )));

        let mut abort_cmds = Vec::new();
        assert!(runner.abort_scene(&mut manager, sid, &mut abort_cmds));
        assert!(abort_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { actor: a, weight, overrides, .. }
            if *a == actor && *weight == 0.0 && overrides.is_empty()
        )));
    }

    #[test]
    fn stage10a_namespaced_bclip_catalog_branching_jump_and_defeat_flag() {
        // 1. Pack-namespaced .bclip keys do not collide across packs.
        let mut lib = BclipLibrary::new();
        let make_clip = |id_hash: u64| {
            std::sync::Arc::new(Bclip {
                header: BclipHeader {
                    version: 1,
                    flags: BclipFlags::empty(),
                    fps: 30,
                    bone_count: 1,
                    frame_count: 2,
                    marker_count: 0,
                    reserved: 0,
                    duration_ms: 1000,
                    clip_id_hash: id_hash,
                },
                tracks: vec![BclipTrack {
                    bone_id: 57005,
                    translations: Some(vec![[0.0; 3], [0.1, 0.0, 0.0]]),
                    rotations: Some(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]]),
                }],
                root_motion: None,
                markers: vec![],
            })
        };
        lib.insert_for_pack("pack.alpha", "clips/entry.bclip", make_clip(0xAA));
        lib.insert_for_pack("pack.beta", "clips/entry.bclip", make_clip(0xBB));
        assert_eq!(
            lib.get_for_pack(Some("pack.alpha"), "clips/entry.bclip")
                .unwrap()
                .header
                .clip_id_hash,
            0xAA
        );
        assert_eq!(
            lib.get_for_pack(Some("pack.beta"), "clips/entry.bclip")
                .unwrap()
                .header
                .clip_id_hash,
            0xBB
        );

        // 2. .bclip-only scene (empty anim_dict) lints cleanly, supports tags/defeat/input_action, and plays with empty loaded_anim_dicts.
        let defeat_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "mod.defeat-pack"
name = "Defeat Pack"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "surrender_grapple"
display_name = "Surrender Grapple"
entry_node = "hold"
tags = ["defeat", "combat"]
allow_combat_or_downed = true
allowed_anchors = ["open_ground", "wall"]

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "clips/entry.bclip"

[[scenes.nodes]]
id = "branch_a"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "clips/entry.bclip"

[[scenes.nodes]]
id = "branch_b"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "clips/entry.bclip"

[[scenes.edges]]
from = "hold"
to = "branch_a"
trigger = "on_input"
input_action = "choose_a"

[[scenes.edges]]
from = "hold"
to = "branch_b"
trigger = "on_input"
input_action = "choose_b"
"#,
        )
        .unwrap();
        assert!(
            lint_manifest(&defeat_pack).is_empty(),
            "bclip-only pack should lint cleanly: {:?}",
            lint_manifest(&defeat_pack)
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&defeat_pack), &mut cmds);
        assert_eq!(manager.ledger.active_dict_count(), 0);

        let hits = manager.current().query_scenes(&SceneCatalogQuery {
            required_tags: vec!["defeat".into()],
            excluded_tags: vec!["blocked".into()],
            min_roles: Some(1),
            max_roles: Some(2),
            anchor_type: Some("wall".into()),
            ..Default::default()
        });
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].full_id, "mod.defeat-pack:surrender_grapple");

        let mut bridge = backlot_bridge::MockBridge::default();
        let actor = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        // Put actor in DOWNED | IN_COMBAT state.
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("mod.defeat-pack:surrender_grapple"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();
        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
        bridge.capture_snapshot(1, &mut snap);
        snap.actors[0].flags = backlot_bridge::ActorStateFlags::DOWNED | backlot_bridge::ActorStateFlags::IN_COMBAT;
        snap.delta_sec = 0.1;

        let mut tcmds = Vec::new();
        runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&lib), &mut tcmds);
        assert_eq!(runner.scene_phase(sid), Some(&ScenePhase::Playing));
        assert!(runner.is_actor_in_scene(actor));

        // Discriminated input_action selects branch_b instead of branch_a.
        assert!(runner.submit_input(sid, "initiator", "choose_b"));
        runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&lib), &mut tcmds);
        assert_eq!(runner.current_node_id(sid), Some("branch_b"));

        // Imperative jump_to_node transitions directly to branch_a.
        assert!(runner.jump_to_node(sid, "branch_a", &snap, &DummyCtx, None, Some(&lib), &mut tcmds));
        assert_eq!(runner.current_node_id(sid), Some("branch_a"));

        // DEAD flag still aborts even when allow_combat_or_downed = true.
        snap.actors[0].flags = backlot_bridge::ActorStateFlags::DEAD;
        runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&lib), &mut tcmds);
        assert_eq!(runner.active_count(), 0);
    }

    #[test]
    fn distributions_assign_tags_with_provenance_and_conditional_layers_trace_and_yield() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "community.living-idles"
name = "Living Idles"
version = "1.0.0"

[bone_masks.upper_body]
mode = "additive"
bones = ["SKEL_Spine3"]

[[distributions]]
id = "tag_rain_wearer"
target_kind = "actor"
match_wearables = ["hat"]
chance = 1.0
add_tags = ["role:hatted_suspect"]

[[anim_layers]]
id = "nervous_bolo_idle"
slot = "idle_upper"
priority = 90
bone_mask = "upper_body"
bclip_path = "clips/nervous.bclip"
[anim_layers.condition]
op = "and"
children = [
  { op = "bolo_match_gte", value = 0.65 },
  { op = "wearable_present", wearable = "hat" },
  { op = "not", child = { op = "flag_set", flag = "in_vehicle" } }
]

[[anim_layers]]
id = "shiver_in_rain"
slot = "idle_upper"
priority = 50
bone_mask = "upper_body"
anim_dict = "amb@rain"
anim_clip = "shiver"
[anim_layers.condition]
op = "weather_in"
values = ["rain"]

[[scenes]]
id = "quick_talk"
display_name = "Quick Talk"
entry_node = "talk"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "talk"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "upper_body"
  bclip_path = "clips/nervous.bclip"
"#,
        )
        .unwrap();
        assert!(
            lint_manifest(&pack).is_empty(),
            "distributions + anim_layers pack must lint cleanly: {:?}",
            lint_manifest(&pack)
        );

        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert_for_pack(
            "community.living-idles",
            "clips/nervous.bclip",
            std::sync::Arc::new(Bclip {
                header: BclipHeader {
                    version: 1,
                    flags: BclipFlags::ADDITIVE,
                    fps: 30,
                    bone_count: 1,
                    frame_count: 2,
                    marker_count: 0,
                    reserved: 0,
                    duration_ms: 1000,
                    clip_id_hash: 0x55,
                },
                tracks: vec![BclipTrack {
                    bone_id: 24818,
                    translations: Some(vec![[0.0; 3], [0.02, 0.0, 0.0]]),
                    rotations: Some(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]]),
                }],
                root_motion: None,
                markers: vec![],
            }),
        );

        let mut bridge = backlot_bridge::MockBridge::default();
        let player = bridge.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        bridge.set_actor_wearables(player, backlot_bridge::WearableFlags::HAT | backlot_bridge::WearableFlags::GLASSES);
        bridge.record_police_sighting(player);
        bridge.set_weather_hash(hash_canonical_str("rain"));

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let runner = SceneRunner::default();
        let mut layer_runner = ConditionalLayerRunner::new();
        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);

        bridge.capture_snapshot(1, &mut snap);
        layer_runner.tick(&snap, &manager.current(), &DummyCtx, &runner, Some(&clip_lib), &mut cmds);

        let tags = layer_runner.tags_for_actor(player).unwrap();
        assert!(tags.has_tag("wearable:hat"));
        assert!(tags.has_tag("bolo:recognized"));
        assert!(tags.tags.iter().any(|t| t.tag == "role:hatted_suspect" && t.pack_id == "community.living-idles" && t.rule_id == "tag_rain_wearer"));

        // Higher-priority nervous_bolo_idle (90) wins over shiver_in_rain (50), and ramps blend_in cleanly.
        let tr = layer_runner.trace_for_actor(player).unwrap();
        assert!(!tr.yielded_to_scene);
        assert_eq!(tr.active_layers.get(&AnimLayerSlot::IdleUpper).map(|(_, l)| l.as_str()), Some("nervous_bolo_idle"));
        assert!(cmds.iter().any(|c| matches!(c, SceneCommand::ApplyBonePoseOverrides { actor, weight, .. } if *actor == player && *weight > 0.0 && *weight < 1.0)));

        // Advance past default blend_in_sec (0.2s) -> weight reaches > 0.5 (1.0).
        for tick in 2..=15u64 {
            cmds.clear();
            bridge.capture_snapshot(tick, &mut snap);
            layer_runner.tick(&snap, &manager.current(), &DummyCtx, &runner, Some(&clip_lib), &mut cmds);
        }
        assert!(cmds.iter().any(|c| matches!(c, SceneCommand::ApplyBonePoseOverrides { actor, weight, .. } if *actor == player && *weight > 0.5)));

        // Remove hat + glasses -> BOLO drops < 0.65, nervous_bolo_idle fails, shiver_in_rain takes over!
        cmds.clear();
        bridge.set_actor_wearables(player, backlot_bridge::WearableFlags::empty());
        bridge.capture_snapshot(2, &mut snap);
        layer_runner.tick(&snap, &manager.current(), &DummyCtx, &runner, Some(&clip_lib), &mut cmds);
        let tr2 = layer_runner.trace_for_actor(player).unwrap();
        assert_eq!(tr2.active_layers.get(&AnimLayerSlot::IdleUpper).map(|(_, l)| l.as_str()), Some("shiver_in_rain"));
        assert!(!tr2.candidates[0].matched);
        assert!(cmds.iter().any(|c| matches!(c, SceneCommand::PlayLayeredClip { actor, .. } if *actor == player)));

        // Entering a SceneRunner scene yields conditional layers and stops the native clip cleanly.
        cmds.clear();
        let mut s_runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), player);
        s_runner.start_scene(&mut manager, hash_canonical_str("community.living-idles:quick_talk"), roles, None, &mut cmds).unwrap();
        layer_runner.tick(&snap, &manager.current(), &DummyCtx, &s_runner, Some(&clip_lib), &mut cmds);
        let tr3 = layer_runner.trace_for_actor(player).unwrap();
        assert!(tr3.yielded_to_scene);
        assert_eq!(layer_runner.active_layer_count(), 0);
        assert!(cmds.iter().any(|c| matches!(c, SceneCommand::StopLayeredClip { actor, .. } if *actor == player)));
    }

    #[test]
    fn entity_lease_registry_and_weighted_consequence_resolution() {
        let mut reg = EntityLeaseRegistry::new();
        let actor = EntityHandle::new(10, 1);
        let mut cmds = Vec::new();
        let all_mask = EmergencyReleaseMask::from_bits_truncate(0x3F);

        // Compatible scopes (GazeAndSpeech + UpperBodyGesture) coexist without ambient AI lock.
        let l1 = reg.acquire(
            actor,
            100,
            LeaseScope::GazeAndSpeech,
            10,
            Some(2.0),
            all_mask,
            &mut cmds,
        );
        let l2 = reg.acquire(
            actor,
            200,
            LeaseScope::UpperBodyGesture,
            10,
            Some(2.0),
            all_mask,
            &mut cmds,
        );
        assert!(l1.is_some() && l2.is_some());
        assert!(cmds.is_empty());

        // Higher-priority FullBodyScene preempts conflicting leases and emits SetAmbientAiLock(true) once.
        let l3 = reg
            .acquire(
                actor,
                300,
                LeaseScope::FullBodyScene,
                50,
                Some(1.0),
                EmergencyReleaseMask::IN_COMBAT.union(EmergencyReleaseMask::DEAD),
                &mut cmds,
            )
            .unwrap();
        assert_eq!(reg.leases_for(actor).len(), 1);
        assert_eq!(
            cmds.iter()
                .filter(|c| matches!(c, SceneCommand::SetAmbientAiLock { locked: true, .. }))
                .count(),
            1
        );

        // If actor is in active_scene_actors, TTL expiry does not unlock ambient AI yet.
        cmds.clear();
        let mut snap = WorldSnapshot::with_capacity(4, 4, 2, 2);
        snap.delta_sec = 1.5;
        snap.actors.push(backlot_bridge::ActorSnapshot {
            handle: actor,
            actor_seed: 10,
            archetype_hash: 1,
            root: backlot_bridge::TransformPod::IDENTITY,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags: backlot_bridge::ActorStateFlags::empty(),
            wearables: backlot_bridge::WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: Default::default(),
        });
        let expired = reg.tick(&snap, &[actor], &mut cmds);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].lease_id, l3);
        assert!(cmds.is_empty());

        // Re-acquire and expire when NOT in active_scene_actors -> emits SetAmbientAiLock(false).
        let _ = reg.acquire(
            actor,
            300,
            LeaseScope::FullBodyScene,
            50,
            Some(0.5),
            all_mask,
            &mut cmds,
        );
        cmds.clear();
        let expired2 = reg.tick(&snap, &[], &mut cmds);
        assert_eq!(expired2.len(), 1);
        assert!(cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::SetAmbientAiLock { actor: a, locked: false } if *a == actor)));

        // ConsequenceRegistry honors priority tiers, then deterministic weighted choice.
        let mut cres = ConsequenceRegistry::new();
        let cat = hash_canonical_str("defeat");
        assert!(cres.submit(ConsequenceProposal {
            plugin_id_hash: 1,
            target_actor: actor,
            category_hash: cat,
            consequence_hash: hash_canonical_str("low_prio"),
            priority: 10,
            weight: 100.0,
            handoff_scene_hash: 1,
        }));
        assert!(cres.submit(ConsequenceProposal {
            plugin_id_hash: 2,
            target_actor: actor,
            category_hash: cat,
            consequence_hash: hash_canonical_str("high_prio"),
            priority: 50,
            weight: 1.0,
            handoff_scene_hash: 2,
        }));
        let win = cres.resolve_for(actor, cat, 42).unwrap();
        assert_eq!(win.winner.consequence_hash, hash_canonical_str("high_prio"));
        assert_eq!(win.candidate_count, 2);
        assert_eq!(cres.pending_count(), 0);
    }

    #[test]
    fn regional_body_volume_clearance_and_pole_pushout_adapt_skinny_to_heavy() {
        let avg = SkeletonMetrics::preset_average();
        let skinny = SkeletonMetrics::preset_skinny();
        let heavy = SkeletonMetrics::preset_heavy();

        let base_off = glam::Vec3::new(0.0, -0.10, 0.0);
        let avg_off = compute_region_surface_clearance_m(avg, Some("SKEL_Spine1"), base_off);
        let heavy_off = compute_region_surface_clearance_m(heavy, Some("SKEL_Spine1"), base_off);
        let skinny_off = compute_region_surface_clearance_m(skinny, Some("SKEL_Spine1"), base_off);
        assert!((avg_off.y - base_off.y).abs() < 1e-5);
        assert!(
            heavy_off.y < base_off.y - 0.04,
            "heavy belly should push front (-Y) contact outward, got {heavy_off:?}"
        );
        assert!(
            skinny_off.y > base_off.y + 0.01,
            "skinny belly should pull front (-Y) contact inward, got {skinny_off:?}"
        );

        let left_push = compute_pole_pushout_offset_m(
            backlot_bridge::LimbSlot::LeftHand,
            heavy,
            Some("SKEL_Spine2"),
        );
        let right_push = compute_pole_pushout_offset_m(
            backlot_bridge::LimbSlot::RightHand,
            heavy,
            Some("SKEL_Spine2"),
        );
        // Canonical -Y forward: Left = +X, Right = -X.
        assert!(left_push.x > 0.02 && right_push.x < -0.02);
        assert_eq!(
            compute_pole_pushout_offset_m(
                backlot_bridge::LimbSlot::RightHand,
                skinny,
                Some("SKEL_Spine2")
            )
            .x,
            0.0
        );

        let probe = solve_pair_alignment_probe(skinny, heavy, 0.55, 0.0, true, 48.0, [0.0; 3]);
        assert!(
            probe.torso_clearance_mm > 30.0,
            "skinny-to-heavy should add positive torso clearance, got {}",
            probe.torso_clearance_mm
        );
        assert!(probe.effective_separation_m > 0.55);
        assert!(probe.foot_penetration_mm < 1.0);
        assert!(!probe.pole_flip_detected);
    }

    #[test]
    fn asymmetric_clearance_no_zero_crossing_and_directional_approach() {
        let avg = SkeletonMetrics::preset_average();
        let skinny = SkeletonMetrics::preset_skinny();
        let heavy = SkeletonMetrics::preset_heavy();
        let muscular = SkeletonMetrics::preset_muscular();

        // 1. Asymmetric anterior (-Y) vs posterior (+Y) clearance on Heavy belly.
        let front_heavy = compute_region_surface_clearance_m(
            heavy,
            Some("SKEL_Spine1"),
            glam::Vec3::new(0.0, -0.10, 0.0),
        );
        let rear_heavy = compute_region_surface_clearance_m(
            heavy,
            Some("SKEL_Spine1"),
            glam::Vec3::new(0.0, 0.10, 0.0),
        );
        let front_push = (-front_heavy.y) - 0.10;
        let rear_push = rear_heavy.y - 0.10;
        assert!(
            front_push > rear_push * 2.5,
            "Heavy belly anterior push ({front_push}) must exceed posterior push ({rear_push})"
        );

        // 2. Zero-crossing prevention on Skinny builds: never flip sign across 0, clamp >= 0.005 m.
        let small_front = compute_region_surface_clearance_m(
            skinny,
            Some("SKEL_Spine1"),
            glam::Vec3::new(0.0, -0.02, 0.0),
        );
        assert!(
            (small_front.y - (-0.005)).abs() < 1e-5,
            "small negative Y offset on Skinny must clamp to -0.005, got {}",
            small_front.y
        );
        let small_rear = compute_region_surface_clearance_m(
            skinny,
            Some("SKEL_Spine1"),
            glam::Vec3::new(0.0, 0.02, 0.0),
        );
        assert!(
            (small_rear.y - 0.005).abs() < 1e-5,
            "small positive Y offset on Skinny must clamp to +0.005, got {}",
            small_rear.y
        );

        // 3. Approach-direction awareness for near-zero Y offsets (rear grab vs front grab vs side grab).
        let rear_grab = compute_region_surface_clearance_with_context_m(
            heavy,
            Some("SKEL_Spine1"),
            glam::Vec3::ZERO,
            Some(avg),
            Some(backlot_bridge::LimbSlot::RightHand),
            Some(glam::Vec3::new(0.0, 1.0, 0.0)),
        );
        assert!(rear_grab.y > 0.02, "rear grab must push +Y toward rear attacker: {rear_grab:?}");

        let front_grab = compute_region_surface_clearance_with_context_m(
            heavy,
            Some("SKEL_Spine1"),
            glam::Vec3::ZERO,
            Some(avg),
            Some(backlot_bridge::LimbSlot::RightHand),
            Some(glam::Vec3::new(0.0, -1.0, 0.0)),
        );
        assert!(front_grab.y < -0.08, "front grab must push -Y toward front attacker: {front_grab:?}");

        let side_grab = compute_region_surface_clearance_with_context_m(
            heavy,
            Some("SKEL_Spine1"),
            glam::Vec3::ZERO,
            Some(avg),
            Some(backlot_bridge::LimbSlot::RightHand),
            Some(glam::Vec3::new(1.0, 0.0, 0.0)),
        );
        assert!(side_grab.x > 0.02 && side_grab.y.abs() < 1e-4, "side grab must push +X: {side_grab:?}");

        // 4. Source arm/thigh radius delta adds clearance & pole pushout for muscular arms.
        let thick_src = compute_region_surface_clearance_with_context_m(
            avg,
            Some("SKEL_Spine2"),
            glam::Vec3::new(0.0, -0.10, 0.0),
            Some(muscular),
            Some(backlot_bridge::LimbSlot::RightHand),
            None,
        );
        assert!(thick_src.y < -0.105, "muscular source arm should increase surface clearance");

        let push_avg_src = compute_pole_pushout_offset_for_pair_m(
            backlot_bridge::LimbSlot::LeftHand,
            avg,
            avg.with_torso_depth_mm(320),
            Some("SKEL_Spine1"),
        );
        let push_musc_src = compute_pole_pushout_offset_for_pair_m(
            backlot_bridge::LimbSlot::LeftHand,
            muscular,
            avg.with_torso_depth_mm(320),
            Some("SKEL_Spine1"),
        );
        assert!(push_avg_src.x > 0.02, "deep belly alone must trigger pole pushout: {}", push_avg_src.x);
        assert!(push_musc_src.x > push_avg_src.x, "thicker source arm must increase pole pushout");
    }

    #[test]
    fn resolve_pin_target_ignores_bone_roll_and_rotates_nudges_by_target_heading() {
        use backlot_bridge::{bone_name_to_id, default_biped_bones, LimbSlot, MockBridge, TransformPod};
        use glam::{Quat, Vec3};

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.roll-nudge"
name = "Roll Nudge"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
[[scenes]]
id = "grab"
display_name = "Grab"
entry_node = "hold"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@rn"
  anim_clip = "c"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Spine3"
  offset_local = [0.0, -0.10, 0.0]
  weight_curve = [[0.0, 1.0], [1.0, 1.0]]
"#,
        )
        .unwrap();

        let avg = SkeletonMetrics::preset_average();
        let scene_hash = hash_canonical_str("test.roll-nudge:grab");
        let mut nudges = AlignmentNudgeStore::default();
        nudges.set(
            NudgeKey {
                scene_hash,
                skel_a: avg.hash,
                skel_b: avg.hash,
            },
            AlignmentNudge {
                dx_m: 0.04,
                dy_m: -0.05,
                dz_m: 0.02,
                yaw_rad: 0.0,
            },
        );

        let rot_90 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let mut bridge = MockBridge::new(0.1);
        let src = bridge.spawn_actor(1, TransformPod::from_glam(Vec3::new(0.5, 0.0, 0.0), rot_90), avg, true);
        let dst = bridge.spawn_actor(2, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), rot_90), avg, false);

        // Give SKEL_Spine3 arbitrary bone roll (180 deg around Y + 90 deg around X) while keeping its position fixed.
        let mut dst_bones = default_biped_bones(TransformPod::from_glam(Vec3::ZERO, rot_90), avg);
        let spine3_id = bone_name_to_id("SKEL_Spine3").unwrap();
        let arbitrary_roll = Quat::from_euler(glam::EulerRot::YXZ, 1.7, -0.9, 2.3);
        let spine3_pos = dst_bones
            .iter()
            .find_map(|&(id, tf)| (id == spine3_id).then_some(tf.position_vec3()))
            .unwrap();
        for (id, tf) in &mut dst_bones {
            if *id == spine3_id {
                *tf = TransformPod::from_glam(spine3_pos, arbitrary_roll);
            }
        }
        bridge.set_actor_bones(dst, dst_bones);

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), src);
        roles.insert("target".into(), dst);
        runner.start_scene(&mut manager, scene_hash, roles, None, &mut cmds).unwrap();

        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut snap = WorldSnapshot::with_capacity(4, 32, 2, 2);
        bridge.capture_snapshot(1, &mut snap);
        let mut tcmds = Vec::new();
        runner.tick_with_nudges(&mut manager, &snap, &DummyCtx, Some(&nudges), &mut tcmds);

        let target_world = tcmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetTwoBoneIkPin {
                    limb: LimbSlot::RightHand,
                    target_world,
                    ..
                } => Some(Vec3::from_array(*target_world)),
                _ => None,
            })
            .expect("must emit IK pin");

        // Total local offset = cleared_offset (0, -0.10, 0) + nudge (0.04, -0.05, 0.02) = (0.04, -0.15, 0.02).
        // Under +90 deg Z root rotation, (x, y, z) -> (-y, x, z) = (+0.15, +0.04, +0.02).
        let expected = spine3_pos + rot_90 * Vec3::new(0.04, -0.15, 0.02);
        assert!(
            (target_world - expected).length() < 1e-4,
            "target_world {target_world:?} must ignore bone roll and rotate nudge by dst root rot; expected {expected:?}"
        );
    }

    #[test]
    fn stage1_torso_padded_separation_canonical_heading_and_dz_floor_gate() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.stage1-checks"
name = "Stage 1 Checks"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
[[scenes]]
id = "approach"
display_name = "Approach"
entry_node = "hold"
[scenes.approach]
timeout_sec = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@s1"
  anim_clip = "c"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let heavy = SkeletonMetrics::preset_heavy();
        let skinny = SkeletonMetrics::preset_skinny();
        let spec = &pack.scenes[0];
        let r_heavy = compute_pair_capture_radius_m(spec, heavy, heavy);
        let r_skinny = compute_pair_capture_radius_m(spec, skinny, skinny);
        assert!(
            r_heavy > r_skinny + 0.10,
            "heavy pair capture radius ({r_heavy}) must pad beyond skinny pair ({r_skinny})"
        );

        // 1. Canonical heading check (-Y forward): target at (+3, 0, 0) => +PI/2 rad.
        let mut bridge = backlot_bridge::MockBridge::new(0.1);
        let init = bridge.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, heavy, true);
        let targ = bridge.spawn_actor(
            2,
            backlot_bridge::TransformPod {
                position: [3.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            heavy,
            false,
        );
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let scene_hash = hash_canonical_str("test.stage1-checks:approach");
        let sid = runner.start_scene(&mut manager, scene_hash, roles, None, &mut cmds).unwrap();

        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        bridge.capture_snapshot(1, &mut snap);
        let mut tcmds = Vec::new();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut tcmds);

        let heading = tcmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::NavigateToAnchor { heading_rad, .. } => Some(*heading_rad),
                _ => None,
            })
            .expect("must emit NavigateToAnchor");
        assert!(
            (heading - std::f32::consts::FRAC_PI_2).abs() < 1e-4,
            "canonical -Y forward heading toward +X target must be +PI/2, got {heading}"
        );
        assert!(runner.abort_scene(&mut manager, sid, &mut cmds));

        // 2. Vertical floor separation (dz = 4.0m > 1.5m) must NOT enter Playing even when XY dist is 0.2m.
        let mut b2 = backlot_bridge::MockBridge::new(0.1);
        let a2 = b2.spawn_actor(1, backlot_bridge::TransformPod::IDENTITY, heavy, true);
        let b_up = b2.spawn_actor(
            2,
            backlot_bridge::TransformPod {
                position: [0.0, 0.2, 4.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            heavy,
            false,
        );
        let mut c2 = Vec::new();
        let mut r2 = SceneRunner::default();
        let mut roles2 = BTreeMap::new();
        roles2.insert("initiator".into(), a2);
        roles2.insert("target".into(), b_up);
        let mut m2 = ManifestManager::new(std::slice::from_ref(&pack), &mut c2);
        let sid2 = r2.start_scene(&mut m2, scene_hash, roles2, None, &mut c2).unwrap();
        let st2: Vec<_> = c2
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
            .collect();
        b2.execute_commands(0, &st2);

        let mut snap2 = WorldSnapshot::with_capacity(4, 16, 2, 2);
        b2.capture_snapshot(1, &mut snap2);
        r2.tick(&mut m2, &snap2, &DummyCtx, &mut c2);
        assert!(
            matches!(r2.scene_phase(sid2), Some(ScenePhase::Approaching { .. })),
            "different-floor dz=4.0m must stay in Stage 1 Approaching, got {:?}",
            r2.scene_phase(sid2)
        );
        assert!(r2.abort_scene(&mut m2, sid2, &mut c2));
    }

    #[test]
    fn stage2_pelvis_offset_contact_anchor_and_clean_teardown() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.pelvis-anchor"
name = "Pelvis Anchor"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "lap_sit"
display_name = "Lap Sit"
entry_node = "sit"

[[scenes.roles]]
slot = "initiator"
allow_pelvis_compensation = true
max_knee_flex_deg = 48.0
[[scenes.roles]]
slot = "target"
allow_pelvis_compensation = false

[[scenes.nodes]]
id = "sit"
duration_sec = 0.4
contact_anchor = { source_role = "initiator", target_role = "target", kind = "pelvis_to_thigh", offset_local = [0.0, -0.05, 0.02] }
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@lap"
  anim_clip = "sit_a"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

[[scenes.nodes]]
id = "stand"
duration_sec = 0.4
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@lap"
  anim_clip = "stand_a"
  bone_mask = "full"

[[scenes.edges]]
from = "sit"
to = "stand"
trigger = "on_complete"
"#,
        )
        .unwrap();
        assert!(lint_manifest(&pack).is_empty(), "lint: {:?}", lint_manifest(&pack));

        let mut bridge = backlot_bridge::MockBridge::new(0.25);
        let init = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            SkeletonMetrics::preset_6ft5(),
            true,
        );
        let targ = bridge.spawn_actor(
            2,
            backlot_bridge::TransformPod {
                position: [0.0, 0.20, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_heavy(),
            false,
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        let sid = runner
            .start_scene(&mut manager, hash_canonical_str("test.pelvis-anchor:lap_sit"), roles, None, &mut cmds)
            .unwrap();
        let st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &st);

        let mut snap = WorldSnapshot::with_capacity(4, 32, 2, 2);
        // Tick 1 (Playing, node = "sit"): must emit non-zero SetPelvisOffset for initiator.
        bridge.capture_snapshot(1, &mut snap);
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetPelvisOffset { actor, delta_world, weight }
                if *actor == init && *weight > 0.5 && (delta_world[0].abs() + delta_world[1].abs() + delta_world[2].abs()) > 1e-3
        )));

        // Tick 2 (elapsed = 0.5 >= 0.4 -> transitions to "stand"): the tick's valid offset stands
        // (no zero write may follow it); the dropped offset is zeroed by the NEXT tick.
        cmds.clear();
        bridge.capture_snapshot(2, &mut snap);
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
        assert_eq!(runner.current_node_id(sid), Some("stand"));
        assert!(!cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetPelvisOffset { actor, weight, .. } if *actor == init && *weight == 0.0
        )));
        cmds.clear();
        bridge.capture_snapshot(3, &mut snap);
        runner.tick(&mut manager, &snap, &DummyCtx, &mut cmds);
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetPelvisOffset { actor, delta_world, weight }
                if *actor == init && *weight == 0.0 && *delta_world == [0.0, 0.0, 0.0]
        )));

        // Verify abort also zeros any active SetPelvisOffset cleanly.
        assert!(runner.jump_to_node(sid, "sit", &snap, &DummyCtx, None, None, &mut cmds));
        cmds.clear();
        assert!(runner.abort_scene(&mut manager, sid, &mut cmds));
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetPelvisOffset { actor, delta_world, weight }
                if *actor == init && *weight == 0.0 && *delta_world == [0.0, 0.0, 0.0]
        )));
    }

    #[test]
    fn bone_mask_filtering_preserve_cloth_hair_and_blend_ramps_enforced() {
        use std::sync::Arc;
        use backlot_bridge::bones::{SKEL_HEAD, SKEL_PELVIS, SKEL_R_HAND, SKEL_SPINE3};

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.mask-enforce"
name = "Mask Enforce"
version = "1.0.0"

[bone_masks.spine_only]
mode = "override"
bones = ["SKEL_Spine3"]
include_children = false
preserve_cloth_hair = true

[bone_masks.upper_children]
mode = "override"
bones = ["SKEL_Spine3"]
include_children = true
preserve_cloth_hair = true

[bone_masks.full_with_physics]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
preserve_cloth_hair = false

[[scenes]]
id = "blend_scene"
display_name = "Blend Scene"
entry_node = "only"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "only"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "upper_children"
  bclip_path = "clips/multi.bclip"
  blend_in_sec = 0.2
  blend_out_sec = 0.2
"#,
        )
        .unwrap();

        let bclip = Arc::new(Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 5,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1000,
                clip_id_hash: 0x99,
            },
            tracks: vec![
                BclipTrack { bone_id: SKEL_PELVIS, translations: None, rotations: Some(vec![[0.0, 0.0, 0.0, 1.0]; 2]) },
                BclipTrack { bone_id: SKEL_SPINE3, translations: None, rotations: Some(vec![[0.0, 0.0, 0.0, 1.0]; 2]) },
                BclipTrack { bone_id: SKEL_HEAD, translations: None, rotations: Some(vec![[0.0, 0.0, 0.0, 1.0]; 2]) },
                BclipTrack { bone_id: SKEL_R_HAND, translations: None, rotations: Some(vec![[0.0, 0.0, 0.0, 1.0]; 2]) },
                BclipTrack { bone_id: 9999, translations: None, rotations: Some(vec![[0.0, 0.0, 0.0, 1.0]; 2]) }, // secondary cloth/hair
            ],
            root_motion: None,
            markers: vec![],
        });
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert_for_pack("test.mask-enforce", "clips/multi.bclip", bclip.clone());

        // Direct mask filter checks:
        let sampled = bclip.sample(0.5);
        let spine_only = bclip::filter_pose_overrides_by_mask(
            sampled.bone_poses.clone(),
            pack.bone_masks.get("spine_only"),
        );
        let ids_spine: Vec<u16> = spine_only.iter().map(|p| p.bone_id).collect();
        assert_eq!(ids_spine, vec![SKEL_SPINE3]);

        let upper_children = bclip::filter_pose_overrides_by_mask(
            sampled.bone_poses.clone(),
            pack.bone_masks.get("upper_children"),
        );
        let ids_upper: Vec<u16> = upper_children.iter().map(|p| p.bone_id).collect();
        assert_eq!(ids_upper, vec![SKEL_SPINE3, SKEL_HEAD, SKEL_R_HAND]);
        assert!(!ids_upper.contains(&9999), "preserve_cloth_hair=true must strip bone 9999");

        let full_phys = bclip::filter_pose_overrides_by_mask(
            sampled.bone_poses,
            pack.bone_masks.get("full_with_physics"),
        );
        assert!(full_phys.iter().any(|p| p.bone_id == 9999), "preserve_cloth_hair=false keeps bone 9999");

        // Runtime SceneRunner blend_in / steady / blend_out weight ramp + bone mask filtering:
        let mut bridge = backlot_bridge::MockBridge::new(0.05);
        let actor = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        runner
            .start_scene(&mut manager, hash_canonical_str("test.mask-enforce:blend_scene"), roles, None, &mut cmds)
            .unwrap();
        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);

        let mut weights = Vec::new();
        for t in 1..=18u64 {
            cmds.clear();
            bridge.capture_snapshot(t, &mut snap);
            runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
            if let Some((w, ovs)) = cmds.iter().find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides { weight, overrides, .. } => {
                    Some((*weight, overrides.clone()))
                }
                _ => None,
            }) {
                let b_ids: Vec<u16> = ovs.iter().map(|o| o.bone_id).collect();
                assert_eq!(b_ids, vec![SKEL_SPINE3, SKEL_HEAD, SKEL_R_HAND]);
                weights.push(w);
            }
        }
        assert!(weights.first().copied().unwrap() > 0.0 && weights.first().copied().unwrap() < 0.8);
        assert!(weights.iter().any(|&w| (w - 1.0).abs() < 1e-4));
        assert!(weights.last().copied().unwrap() < 0.9);
    }

    #[test]
    fn runtime_contact_rules_control_zero_offset_pin_pelvis_anchor_and_pole_pushout() {
        use backlot_bridge::{bone_name_to_id, LimbSlot, MockBridge, TransformPod};
        use glam::{Quat, Vec3};

        let make_pack = |contact_block: &str| {
            parse_manifest_toml(&format!(
                r#"
schema_version = 1
[pack]
id = "test.rt-contact"
name = "RT Contact"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[contact_profiles.tight]
rules = [
  {{ part_a = "r_hand", part_b = "chest", mode = "allow_overlap" }},
  {{ part_a = "pelvis", part_b = "pelvis", mode = "allow_overlap" }},
  {{ part_a = "r_forearm", part_b = "chest", mode = "allow_overlap" }},
  {{ part_a = "r_forearm", part_b = "belly", mode = "allow_overlap" }},
]

[[scenes]]
id = "contact_test"
display_name = "Contact Test"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.60

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 1.0
contact_anchor = {{ source_role = "initiator", target_role = "target", kind = "pelvis_to_pelvis", offset_local = [0.0, -0.05, 0.0] }}
{contact_block}
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@rt"
  anim_clip = "hold_a"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Spine3"
  offset_local = [0.0, 0.0, 0.0]
  weight_curve = [[0.0, 1.0], [1.0, 1.0]]
"#
            ))
            .unwrap()
        };

        let run_once = |contact_block: &str| -> (Vec3, Vec3, Vec3, Vec3) {
            let pack = make_pack(contact_block);
            let heavy = SkeletonMetrics::preset_heavy();
            let mut bridge = MockBridge::new(0.1);
            let init = bridge.spawn_actor(
                1,
                TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
                heavy,
                true,
            );
            let targ = bridge.spawn_actor(
                2,
                TransformPod::from_glam(Vec3::new(0.0, 0.35, 0.0), Quat::IDENTITY),
                heavy,
                false,
            );

            let mut cmds = Vec::new();
            let mut manager = ManifestManager::new(&[pack], &mut cmds);
            let mut runner = SceneRunner::default();
            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), init);
            roles.insert("target".into(), targ);
            runner
                .start_scene(
                    &mut manager,
                    hash_canonical_str("test.rt-contact:contact_test"),
                    roles,
                    None,
                    &mut cmds,
                )
                .unwrap();
            let init_st: Vec<_> = cmds
                .drain(..)
                .map(|command| backlot_bridge::StampedCommand {
                    issued_tick: 0,
                    command,
                })
                .collect();
            bridge.execute_commands(0, &init_st);

            let mut snap = WorldSnapshot::with_capacity(4, 32, 2, 2);
            bridge.capture_snapshot(1, &mut snap);
            let mut tick_cmds = Vec::new();
            runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);

            let spine3_pos = snap
                .bones_for(snap.actors.iter().find(|a| a.handle == targ).unwrap())
                .iter()
                .find_map(|&(id, tf)| {
                    (id == bone_name_to_id("SKEL_Spine3").unwrap()).then_some(tf.position_vec3())
                })
                .unwrap();
            let (pin_target, pin_pole) = tick_cmds
                .iter()
                .find_map(|c| match c {
                    SceneCommand::SetTwoBoneIkPin {
                        actor,
                        limb: LimbSlot::RightHand,
                        target_world,
                        pole_world,
                        ..
                    } if *actor == init => {
                        Some((Vec3::from_array(*target_world), Vec3::from_array(*pole_world)))
                    }
                    _ => None,
                })
                .expect("expected SetTwoBoneIkPin");
            let pelvis_delta = tick_cmds
                .iter()
                .find_map(|c| match c {
                    SceneCommand::SetPelvisOffset {
                        actor, delta_world, ..
                    } if *actor == init => Some(Vec3::from_array(*delta_world)),
                    _ => None,
                })
                .expect("expected SetPelvisOffset");
            (spine3_pos, pin_target, pin_pole, pelvis_delta)
        };

        let (spine3_forbid, target_forbid, _pole_forbid, pelvis_forbid) =
            run_once(r#"contact_rules = [{ part_a = "r_hand", part_b = "chest", mode = "forbid" }, { part_a = "pelvis", part_b = "pelvis", mode = "forbid" }]"#);
        let (spine3_allow, target_allow, _pole_allow, pelvis_allow) =
            run_once(r#"contact_profile = "tight""#);
        let (spine3_surface, target_surface, _, _) = run_once(
            r#"contact_rules = [{ part_a = "r_hand", part_b = "chest", mode = "surface_contact", max_depth_mm = 20.0 }]"#,
        );

        // 1. AllowOverlap skips auto-surface pushout on zero-offset pin -> targets exact Spine3 bone!
        assert!(
            (target_allow - spine3_allow).length() < 1e-4,
            "AllowOverlap zero-offset pin must target Spine3 directly: target={target_allow:?}, spine3={spine3_allow:?}"
        );
        // Forbid/default pushes out to the target's surface (> 0.15 m away from Spine3 centerline).
        assert!(
            (target_forbid - spine3_forbid).length() > 0.15,
            "Forbid zero-offset pin must push out to torso surface: dist={}",
            (target_forbid - spine3_forbid).length()
        );
        // SurfaceContact(20mm) pulls inward by min(20*0.25, 10) = 5mm relative to Forbid surface clearance.
        let forbid_dist = (target_forbid - spine3_forbid).length();
        let surface_dist = (target_surface - spine3_surface).length();
        assert!(
            surface_dist < forbid_dist - 0.003 && surface_dist > forbid_dist - 0.012,
            "SurfaceContact(20mm) must apply ~5mm gentle press: forbid={forbid_dist:.4}m, surface={surface_dist:.4}m"
        );

        // 2. AllowOverlap skips exterior torso-depth pushout on PelvisToPelvis contact_anchor:
        // Target at y=0.35 with offset_local=[0,-0.05,0] -> aligned y = 0.30 (delta_y = +0.30).
        // Forbid pushes initiator outward away from target (< 0.15).
        assert!(
            (pelvis_allow.y - 0.30).abs() < 1e-4,
            "AllowOverlap PelvisToPelvis must align directly to y=0.30, got {:?}",
            pelvis_allow
        );
        assert!(
            pelvis_forbid.y < pelvis_allow.y - 0.08,
            "Forbid PelvisToPelvis must push outward to torso surface: forbid={:?}, allow={:?}",
            pelvis_forbid,
            pelvis_allow
        );

        // 3. Verify emit_node_ik_pins runs push_limb_pole_out_of_torso for RoleBone wrapping pins
        // unless AllowOverlap is set on (r_forearm, belly).
        let run_wrap = |rules_line: &str| -> Vec3 {
            let wrap_pack = parse_manifest_toml(&format!(
                r#"
schema_version = 1
[pack]
id = "test.rt-wrap"
name = "RT Wrap"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
[[scenes]]
id = "wrap"
display_name = "Wrap"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.60
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 1.0
{rules_line}
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@wrap"
  anim_clip = "hold_a"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Spine1"
  offset_local = [-0.20, -0.05, -0.10]
  pole_hint_bone = "SKEL_Spine0"
  weight_curve = [[0.0, 1.0], [1.0, 1.0]]
"#
            ))
            .unwrap();
            let heavy = SkeletonMetrics::preset_heavy();
            let mut bridge = MockBridge::new(0.1);
            let init = bridge.spawn_actor(
                1,
                TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
                heavy,
                true,
            );
            let targ = bridge.spawn_actor(
                2,
                TransformPod::from_glam(Vec3::new(0.0, 0.35, 0.0), Quat::IDENTITY),
                heavy,
                false,
            );
            let mut cmds = Vec::new();
            let mut manager = ManifestManager::new(&[wrap_pack], &mut cmds);
            let mut runner = SceneRunner::default();
            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), init);
            roles.insert("target".into(), targ);
            runner
                .start_scene(&mut manager, hash_canonical_str("test.rt-wrap:wrap"), roles, None, &mut cmds)
                .unwrap();
            let init_st: Vec<_> = cmds
                .drain(..)
                .map(|command| backlot_bridge::StampedCommand { issued_tick: 0, command })
                .collect();
            bridge.execute_commands(0, &init_st);
            let mut snap = WorldSnapshot::with_capacity(4, 32, 2, 2);
            bridge.capture_snapshot(1, &mut snap);
            let mut tick_cmds = Vec::new();
            runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);
            tick_cmds
                .iter()
                .find_map(|c| match c {
                    SceneCommand::SetTwoBoneIkPin {
                        actor,
                        limb: LimbSlot::RightHand,
                        pole_world,
                        ..
                    } if *actor == init => Some(Vec3::from_array(*pole_world)),
                    _ => None,
                })
                .expect("expected RightHand IK pin")
        };

        let pole_default = run_wrap("");
        let pole_allow_forearm = run_wrap(
            r#"contact_rules = [{ part_a = "r_forearm", part_b = "belly", mode = "allow_overlap" }]"#,
        );
        assert!(
            (pole_default - pole_allow_forearm).length() > 0.02,
            "emit_node_ik_pins must push pole outward around heavy belly unless AllowOverlap is set on (r_forearm, belly): default={pole_default:?}, allow={pole_allow_forearm:?}"
        );
    }

    #[test]
    fn bone_to_bone_with_named_sockets_across_5ft0_and_6ft5_respects_allow_overlap_and_teardown() {
        use backlot_bridge::{bone_name_to_id, MockBridge, TransformPod};
        use glam::{Quat, Vec3};

        let make_pack = |rules_line: &str| {
            parse_manifest_toml(&format!(
                r#"
schema_version = 1
[pack]
id = "test.b2b"
name = "Bone To Bone"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.mouth_center]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.09, -0.04]
proxy_part = "head"

[sockets.pelvis_target]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.12, 0.0]
proxy_part = "pelvis"

[[scenes]]
id = "oral_contact"
display_name = "Oral Contact"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.80

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 0.4
contact_anchor = {{ source_role = "initiator", target_role = "target", kind = "bone_to_bone", source_bone = "mouth_center", target_bone = "pelvis_target" }}
{rules_line}
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@b2b"
  anim_clip = "hold_a"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#
            ))
            .unwrap()
        };

        let run_pair = |init_skel: SkeletonMetrics,
                        targ_skel: SkeletonMetrics,
                        rules_line: &str|
         -> (Vec3, Vec3, Vec3) {
            let pack = make_pack(rules_line);
            let mut bridge = MockBridge::new(0.2);
            let init_rot = Quat::from_rotation_z(std::f32::consts::PI);
            let targ_rot = Quat::IDENTITY;
            let init = bridge.spawn_actor(
                1,
                TransformPod::from_glam(Vec3::ZERO, init_rot),
                init_skel,
                true,
            );
            let targ = bridge.spawn_actor(
                2,
                TransformPod::from_glam(Vec3::new(0.0, 0.45, 0.0), targ_rot),
                targ_skel,
                false,
            );

            let mut cmds = Vec::new();
            let mut manager = ManifestManager::new(&[pack], &mut cmds);
            let mut runner = SceneRunner::default();
            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), init);
            roles.insert("target".into(), targ);
            runner
                .start_scene(
                    &mut manager,
                    hash_canonical_str("test.b2b:oral_contact"),
                    roles,
                    None,
                    &mut cmds,
                )
                .unwrap();
            let init_st: Vec<_> = cmds
                .drain(..)
                .map(|command| backlot_bridge::StampedCommand {
                    issued_tick: 0,
                    command,
                })
                .collect();
            bridge.execute_commands(0, &init_st);

            let mut snap = WorldSnapshot::with_capacity(4, 32, 2, 2);
            bridge.capture_snapshot(1, &mut snap);
            let mut tick_cmds = Vec::new();
            runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);

            let head_pos = snap
                .bones_for(snap.actors.iter().find(|a| a.handle == init).unwrap())
                .iter()
                .find_map(|&(id, tf)| {
                    (id == bone_name_to_id("SKEL_Head").unwrap()).then_some(tf.position_vec3())
                })
                .unwrap();
            let pelvis_pos = snap
                .bones_for(snap.actors.iter().find(|a| a.handle == targ).unwrap())
                .iter()
                .find_map(|&(id, tf)| {
                    (id == bone_name_to_id("SKEL_Pelvis").unwrap()).then_some(tf.position_vec3())
                })
                .unwrap();
            let src_socket_world = head_pos + init_rot * Vec3::new(0.0, -0.09, -0.04);
            let dst_socket_world = pelvis_pos + targ_rot * Vec3::new(0.0, -0.12, 0.0);

            let pelvis_delta = tick_cmds
                .iter()
                .find_map(|c| match c {
                    SceneCommand::SetPelvisOffset {
                        actor,
                        delta_world,
                        weight,
                    } if *actor == init && *weight > 0.9 => Some(Vec3::from_array(*delta_world)),
                    _ => None,
                })
                .expect("expected active SetPelvisOffset on tick 1");

            // Advance until natural completion and verify zero-weight teardown!
            let mut teardown_cmds = Vec::new();
            for t in 2..=4u64 {
                bridge.capture_snapshot(t, &mut snap);
                runner.tick(&mut manager, &snap, &DummyCtx, &mut teardown_cmds);
            }
            assert_eq!(runner.active_count(), 0, "scene should finish cleanly");
            assert!(
                teardown_cmds.iter().any(|c| matches!(
                    c,
                    SceneCommand::SetPelvisOffset { actor, delta_world, weight }
                        if *actor == init && *weight == 0.0 && *delta_world == [0.0, 0.0, 0.0]
                )),
                "expected zero-weight SetPelvisOffset teardown, got {teardown_cmds:?}"
            );

            (src_socket_world, dst_socket_world, pelvis_delta)
        };

        let short = SkeletonMetrics::preset_5ft0();
        let tall = SkeletonMetrics::preset_6ft5();
        let allow_rules =
            r#"contact_rules = [{ part_a = "head", part_b = "pelvis", mode = "allow_overlap" }]"#;

        // 1. 5'0" initiator -> 6'5" target with AllowOverlap: direct clamped socket-to-socket alignment.
        let (src_5to6, dst_5to6, delta_allow_5to6) = run_pair(short, tall, allow_rules);
        let raw_5to6 = dst_5to6 - src_5to6;
        let expected_5to6 = Vec3::new(
            raw_5to6.x.clamp(-0.85, 0.85),
            raw_5to6.y.clamp(-0.85, 0.85),
            raw_5to6.z.clamp(-0.85, 0.85),
        );
        assert!(
            (delta_allow_5to6 - expected_5to6).length() < 1e-4,
            "AllowOverlap 5'0\"->6'5\" must align mouth_center onto pelvis_target: got {delta_allow_5to6:?}, expected {expected_5to6:?}"
        );

        // 2. 6'5" initiator -> 5'0" target with AllowOverlap: negative Z clamped cleanly at -0.85 m.
        let (src_6to5, dst_6to5, delta_allow_6to5) = run_pair(tall, short, allow_rules);
        let raw_6to5 = dst_6to5 - src_6to5;
        let expected_6to5 = Vec3::new(
            raw_6to5.x.clamp(-0.85, 0.85),
            raw_6to5.y.clamp(-0.85, 0.85),
            raw_6to5.z.clamp(-0.85, 0.85),
        );
        assert!(
            (delta_allow_6to5 - expected_6to5).length() < 1e-4,
            "AllowOverlap 6'5\"->5'0\" must align cleanly: got {delta_allow_6to5:?}, expected {expected_6to5:?}"
        );
        assert!(
            delta_allow_5to6.z > delta_allow_6to5.z + 0.30,
            "5'0\"->6'5\" vs 6'5\"->5'0\" Z offsets must adapt across height difference"
        );

        // 3. Default (Forbid) applies horizontal surface clearance so initiator does not bury inside Heavy target!
        let heavy = SkeletonMetrics::preset_heavy();
        let (_src_f, _dst_f, delta_forbid) = run_pair(short, heavy, "");
        let (_src_a, _dst_a, delta_allow_heavy) = run_pair(short, heavy, allow_rules);
        assert!(
            delta_forbid.y < delta_allow_heavy.y - 0.05,
            "default/Forbid BoneToBone must back off along approach vector for Heavy surface clearance: forbid={delta_forbid:?}, allow={delta_allow_heavy:?}"
        );
    }

    #[test]
    fn ik_pin_targeting_named_socket_and_custom_extra_bone_resolves_exact_world_positions() {
        use backlot_bridge::{bone_name_to_id, resolve_bone_id, LimbSlot, MockBridge, TransformPod};
        use glam::{Quat, Vec3};

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "my.framework"
name = "Framework"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT", "FACIAL_jaw"]

[sockets.mouth_center]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.09, -0.04]
proxy_part = "head"

[[scenes]]
id = "socket_and_custom_bone"
display_name = "Socket And Custom Bone"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.80

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
contact_rules = [
  { part_a = "r_hand", part_b = "head", mode = "allow_overlap" },
]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@sock"
  anim_clip = "c1"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "my.framework:mouth_center"
  offset_local = [0.0, 0.0, 0.0]
  weight_curve = [[0.0, 1.0], [0.5, 1.0]]
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "FACIAL_jaw"
  offset_local = [0.0, 0.0, 0.0]
  weight_curve = [[0.0, 1.0], [0.5, 1.0]]
"#,
        )
        .unwrap();

        let avg = SkeletonMetrics::preset_average();
        let mut bridge = MockBridge::new(0.1);
        let init = bridge.spawn_actor(1, TransformPod::IDENTITY, avg, true);
        let targ_rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let targ = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.40, 0.15, 0.0), targ_rot),
            avg,
            false,
        );

        // Populate live custom bone FACIAL_jaw on target actor via resolve_bone_id!
        let mut custom_bones = backlot_bridge::default_biped_bones(
            TransformPod::from_glam(Vec3::new(0.40, 0.15, 0.0), targ_rot),
            avg,
        );
        let jaw_world = Vec3::new(0.44, 0.11, 1.59);
        custom_bones.push((
            resolve_bone_id("FACIAL_jaw"),
            TransformPod::from_glam(jaw_world, targ_rot),
        ));
        assert!(bridge.set_actor_bones(targ, custom_bones));

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), init);
        roles.insert("target".into(), targ);
        runner
            .start_scene(
                &mut manager,
                hash_canonical_str("my.framework:socket_and_custom_bone"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();
        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| backlot_bridge::StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut snap = WorldSnapshot::with_capacity(4, 64, 2, 2);
        bridge.capture_snapshot(1, &mut snap);
        let mut tick_cmds = Vec::new();
        runner.tick(&mut manager, &snap, &DummyCtx, &mut tick_cmds);

        let head_world = snap
            .bones_for(snap.actors.iter().find(|a| a.handle == targ).unwrap())
            .iter()
            .find_map(|&(id, tf)| {
                (id == bone_name_to_id("SKEL_Head").unwrap()).then_some(tf.position_vec3())
            })
            .unwrap();
        let expected_mouth_world = head_world + targ_rot * Vec3::new(0.0, -0.09, -0.04);

        let l_hand_target = tick_cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb: LimbSlot::LeftHand,
                    target_world,
                    ..
                } if *actor == init => Some(Vec3::from_array(*target_world)),
                _ => None,
            })
            .expect("expected LeftHand IK pin targeting my.framework:mouth_center");
        assert!(
            (l_hand_target - expected_mouth_world).length() < 1e-4,
            "named socket with own offset_local must resolve exact rotated surface point without double-pushout: got {l_hand_target:?}, expected {expected_mouth_world:?}"
        );

        let r_hand_target = tick_cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb: LimbSlot::RightHand,
                    target_world,
                    ..
                } if *actor == init => Some(Vec3::from_array(*target_world)),
                _ => None,
            })
            .expect("expected RightHand IK pin targeting custom FACIAL_jaw");
        assert!(
            (r_hand_target - jaw_world).length() < 1e-4,
            "custom extra bone FACIAL_jaw must resolve exact world position: got {r_hand_target:?}, expected {jaw_world:?}"
        );

        // Also check direct helper return tuple (`world_pos`, `parent_bone`, `proxy_part`) and mask filtering on FACIAL_jaw.
        let targ_snap = snap.actors.iter().find(|a| a.handle == targ).unwrap();
        let current_snap = manager.current();
        let (resolved_pos, resolved_bone, resolved_proxy) = resolve_actor_bone_or_socket(
            targ_snap,
            "my.framework:mouth_center",
            "my.framework",
            &current_snap,
            &snap,
        );
        assert!((resolved_pos - expected_mouth_world).length() < 1e-5);
        assert_eq!(resolved_bone, Some("SKEL_Head"));
        assert_eq!(resolved_proxy, Some("head"));

        let mask = &current_snap.bone_masks["full"];
        let filtered = bclip::filter_pose_overrides_by_mask(
            vec![backlot_bridge::BonePoseOverride {
                bone_id: resolve_bone_id("FACIAL_jaw"),
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            }],
            Some(mask),
        );
        assert_eq!(filtered.len(), 1);
    }

    #[test]
    fn zero_pop_mid_clip_node_switch_continuity() {
        use std::sync::Arc;
        use backlot_bridge::{MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "test.inertialize"
name = "Inertialize Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "switch_test"
display_name = "Switch Test"
entry_node = "node_a"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "node_a"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_a"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  bclip_path = "clips/a.bclip"

[[scenes.nodes]]
id = "node_b"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_b"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  bclip_path = "clips/b.bclip"

[[scenes.edges]]
from = "node_a"
to = "node_b"
trigger = "on_input"
input_action = "switch"
inertialize_half_life_sec = 0.15
"#;
        let pack = parse_manifest_toml(toml).unwrap();
        assert!(lint_manifest(&pack).is_empty());

        let clip_a = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 2000,
                clip_id_hash: bclip::fnv1a_64(b"clip_a"),
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]]),
                rotations: Some(vec![Quat::IDENTITY.to_array(), Quat::IDENTITY.to_array()]),
            }],
            root_motion: None,
            markers: vec![],
        };
        let target_rot = Quat::from_rotation_z(1.2);
        let clip_b = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 2000,
                clip_id_hash: bclip::fnv1a_64(b"clip_b"),
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: Some(vec![[0.6, 0.0, 0.0], [0.6, 0.0, 0.0]]),
                rotations: Some(vec![target_rot.to_array(), target_rot.to_array()]),
            }],
            root_motion: None,
            markers: vec![],
        };
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert("clips/a.bclip", Arc::new(clip_a));
        clip_lib.insert("clips/b.bclip", Arc::new(clip_b));

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.inertialize:switch_test"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();
        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut tick_id = 1u64;
        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
        for _ in 0..5 {
            bridge.capture_snapshot(tick_id, &mut snap);
            snap.delta_sec = 1.0 / 60.0;
            runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
            let st: Vec<_> = cmds
                .drain(..)
                .map(|command| StampedCommand { issued_tick: tick_id, command })
                .collect();
            bridge.execute_commands(tick_id, &st);
            tick_id += 1;
        }
        assert_eq!(runner.active_scene_info(sid).unwrap().current_node_id, "node_a");

        // Trigger switch on input -> transitions to node_b at the end of this tick.
        assert!(runner.submit_input(sid, "initiator", "switch"));
        bridge.capture_snapshot(tick_id, &mut snap);
        snap.delta_sec = 1.0 / 60.0;
        runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
        let st: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand { issued_tick: tick_id, command })
            .collect();
        bridge.execute_commands(tick_id, &st);
        tick_id += 1;
        assert_eq!(runner.active_scene_info(sid).unwrap().current_node_id, "node_b");

        // First tick in node_b: inertialized output must stay close to node_a (0.0), not pop to 0.6.
        bridge.capture_snapshot(tick_id, &mut snap);
        snap.delta_sec = 1.0 / 60.0;
        runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
        let first_b_ov = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides { overrides, .. } => Some(overrides),
                _ => None,
            })
            .expect("expected ApplyBonePoseOverrides on first tick of node_b");
        let first_x = first_b_ov[0].local_translation.unwrap()[0];
        assert!(
            first_x < 0.15,
            "inertialized transition should stay continuous near 0.0, got {first_x}"
        );
        assert!(
            !runner.actor_tracked_velocities(sid, actor).is_empty(),
            "actor_tracked_velocities should report tracked bones"
        );
        let st: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand { issued_tick: tick_id, command })
            .collect();
        bridge.execute_commands(tick_id, &st);
        tick_id += 1;

        // After ~1.0s (60 ticks, > 6 half-lives), output should converge smoothly to 0.6.
        for _ in 0..60 {
            bridge.capture_snapshot(tick_id, &mut snap);
            snap.delta_sec = 1.0 / 60.0;
            runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
            if let Some(ov) = cmds.iter().rev().find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides {
                    clip_hash,
                    additive: false,
                    overrides,
                    ..
                } if !backlot_bridge::is_pre_expr_ik_clip_hash(*clip_hash) => {
                    Some(overrides.clone())
                }
                _ => None,
            }) {
                let x = ov[0].local_translation.unwrap()[0];
                if x > 0.59 {
                    return;
                }
            }
            let st: Vec<_> = cmds
                .drain(..)
                .map(|command| StampedCommand { issued_tick: tick_id, command })
                .collect();
            bridge.execute_commands(tick_id, &st);
            tick_id += 1;
        }
        panic!("inertialized pose did not converge to target 0.6 within 60 ticks");
    }

    #[test]
    fn best_pose_transition_matching_selects_non_zero_timestamp() {
        use std::sync::Arc;
        use backlot_bridge::{resolve_bone_id, MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "test.pose-match"
name = "Pose Match Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "match_scene"
display_name = "Match Scene"
entry_node = "node_a"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "node_a"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_a"
  bone_mask = "full"
  bclip_path = "clips/a.bclip"

[[scenes.nodes]]
id = "node_b"
duration_sec = 2.0
entry_match = "best_pose"
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_b"
  bone_mask = "full"
  bclip_path = "clips/b.bclip"

[[scenes.edges]]
from = "node_a"
to = "node_b"
trigger = "on_complete"
"#;
        let pack = parse_manifest_toml(toml).unwrap();
        assert!(lint_manifest(&pack).is_empty());

        let raised_rot = Quat::from_rotation_x(1.2);
        let r_upperarm = resolve_bone_id("SKEL_R_UpperArm");
        let clip_a = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 2000,
                clip_id_hash: bclip::fnv1a_64(b"pm_clip_a"),
            },
            tracks: vec![BclipTrack {
                bone_id: r_upperarm,
                translations: None,
                rotations: Some(vec![raised_rot.to_array(), raised_rot.to_array()]),
            }],
            root_motion: None,
            markers: vec![],
        };
        // clip_b: frame 0..15 neutral, frame 20..40 raised_rot, frame 41..60 neutral.
        let mut rots_b = Vec::with_capacity(61);
        for i in 0..=60 {
            let t = if (20..=40).contains(&i) { 1.0 } else { 0.0 };
            rots_b.push(Quat::IDENTITY.slerp(raised_rot, t).to_array());
        }
        let clip_b = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 61,
                marker_count: 0,
                reserved: 0,
                duration_ms: 2000,
                clip_id_hash: bclip::fnv1a_64(b"pm_clip_b"),
            },
            tracks: vec![BclipTrack {
                bone_id: r_upperarm,
                translations: None,
                rotations: Some(rots_b),
            }],
            root_motion: None,
            markers: vec![],
        };
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert("clips/a.bclip", Arc::new(clip_a));
        clip_lib.insert("clips/b.bclip", Arc::new(clip_b));

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), actor);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.pose-match:match_scene"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();
        let init_st: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &init_st);

        // Tick in node_a for 60 ticks (~1.0s) so entry inertialization settles to the raised arm pose.
        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
        for tick_id in 1..=60u64 {
            bridge.capture_snapshot(tick_id, &mut snap);
            snap.delta_sec = 1.0 / 60.0;
            runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
            let st: Vec<_> = cmds
                .drain(..)
                .map(|command| StampedCommand { issued_tick: tick_id, command })
                .collect();
            bridge.execute_commands(tick_id, &st);
        }

        runner
            .jump_to_node_with_match(sid, "node_b", EntryMatchMode::BestPose, Some(&clip_lib), &snap)
            .unwrap();

        let mut snap2 = WorldSnapshot::with_capacity(2, 32, 1, 1);
        bridge.capture_snapshot(61, &mut snap2);
        snap2.delta_sec = 1.0 / 60.0;
        runner.tick_with_clips(&snap2, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);
        let ov = cmds
            .iter()
            .find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides { overrides, .. } => Some(overrides),
                _ => None,
            })
            .expect("expected ApplyBonePoseOverrides after jump_to_node_with_match");
        let q = Quat::from_array(ov[0].local_rotation.unwrap());
        let angle_to_raised = q.angle_between(raised_rot);
        assert!(
            angle_to_raised < 0.25,
            "best_pose should jump into the raised-arm region (~0.67s..1.33s), angle diff={angle_to_raised}"
        );
    }

    #[test]
    fn deterministic_replay_across_identical_seeds() {
        use std::sync::Arc;
        use backlot_bridge::{resolve_bone_id, MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "test.determinism"
name = "Determinism Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "det_scene"
display_name = "Det Scene"
entry_node = "node_a"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "node_a"
duration_sec = 0.2
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_a"
  bone_mask = "full"
  bclip_path = "clips/a.bclip"

[[scenes.nodes]]
id = "node_b"
duration_sec = 0.5
entry_match = "best_pose"
inertialize_half_life_sec = 0.12
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_b"
  bone_mask = "full"
  bclip_path = "clips/b.bclip"

[[scenes.edges]]
from = "node_a"
to = "node_b"
trigger = "on_complete"
entry_match = "best_pose"
inertialize_half_life_sec = 0.12
"#;
        let pack = parse_manifest_toml(toml).unwrap();
        let r_hand = resolve_bone_id("SKEL_R_Hand");
        let clip_a = Arc::new(Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 200,
                clip_id_hash: bclip::fnv1a_64(b"det_a"),
            },
            tracks: vec![BclipTrack {
                bone_id: r_hand,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.1, 0.2, 0.0]]),
                rotations: Some(vec![Quat::IDENTITY.to_array(), Quat::from_rotation_z(0.5).to_array()]),
            }],
            root_motion: None,
            markers: vec![],
        });
        let clip_b = Arc::new(Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 500,
                clip_id_hash: bclip::fnv1a_64(b"det_b"),
            },
            tracks: vec![BclipTrack {
                bone_id: r_hand,
                translations: Some(vec![[0.2, 0.1, 0.0], [0.1, 0.2, 0.0]]),
                rotations: Some(vec![Quat::from_rotation_z(0.1).to_array(), Quat::from_rotation_z(0.5).to_array()]),
            }],
            root_motion: None,
            markers: vec![],
        });
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert("clips/a.bclip", clip_a);
        clip_lib.insert("clips/b.bclip", clip_b);

        let run_once = || -> Vec<Vec<SceneCommand>> {
            let mut bridge = MockBridge::new(1.0 / 60.0);
            let actor = bridge.spawn_actor(
                42,
                TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
                SkeletonMetrics::preset_average(),
                false,
            );
            let mut cmds = Vec::new();
            let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
            let mut runner = SceneRunner::default();
            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), actor);
            runner
                .start_scene(
                    &mut manager,
                    hash_canonical_str("test.determinism:det_scene"),
                    roles,
                    None,
                    &mut cmds,
                )
                .unwrap();
            let init_st: Vec<_> = cmds
                .iter()
                .cloned()
                .map(|command| StampedCommand { issued_tick: 0, command })
                .collect();
            bridge.execute_commands(0, &init_st);
            let mut trace = vec![cmds];
            let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
            for tick_id in 1..=30u64 {
                let mut tick_cmds = Vec::new();
                bridge.capture_snapshot(tick_id, &mut snap);
                snap.delta_sec = 1.0 / 60.0;
                runner.tick_with_clips(&snap, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut tick_cmds);
                let st: Vec<_> = tick_cmds
                    .iter()
                    .cloned()
                    .map(|command| StampedCommand { issued_tick: tick_id, command })
                    .collect();
                bridge.execute_commands(tick_id, &st);
                trace.push(tick_cmds);
            }
            trace
        };

        let trace_1 = run_once();
        let trace_2 = run_once();
        assert_eq!(trace_1, trace_2, "identical seeds must produce bit-identical command traces");
    }

    #[test]
    fn corridor_align_headless_insertion_clamps_depth_centers_radially_and_updates_telemetry() {
        use backlot_bridge::{MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let manifest_toml = r#"
schema_version = 1

[pack]
id = "acme.corridor-test"
name = "Acme Corridor"
version = "1.0.0"

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.probe_chain]
parent_bone = "SKEL_Pelvis"
kind = "chain"
offset_local = [0.0, 0.0, 0.0]
chain_bones = ["SKEL_Spine0", "SKEL_Spine1", "SKEL_Spine2"]
segment_radii_m = [0.02, 0.018, 0.015]
max_bend_per_joint_deg = 20.0
compliance = 0.8

[sockets.target_corridor]
parent_bone = "SKEL_Pelvis"
kind = "corridor"
offset_local = [0.0, 0.0, 0.0]
entry_radius_m = 0.04
min_depth_m = 0.02
max_depth_m = 0.14
curve_bend_deg = [18.0, 0.0]
compliance = 0.2

[[scenes]]
id = "corridor_scene"
display_name = "Corridor Scene"
entry_node = "insert"

[[scenes.roles]]
slot = "initiator"

[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "insert"
duration_sec = 1.0
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_chain"
  target_bone = "target_corridor"
  max_cone_deg = 25.0
  min_depth_m = 0.02
  max_depth_m = 0.14

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "acme@corridor@v1"
  anim_clip = "probe_a"
  bone_mask = "full_body"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "acme@corridor@v1"
  anim_clip = "corridor_b"
  bone_mask = "full_body"
"#;

        let manifest = parse_manifest_toml(manifest_toml).expect("manifest should parse");
        let issues = lint_manifest(&manifest);
        assert!(
            !issues.iter().any(|i| i.severity == LintSeverity::Error),
            "expected no lint errors, got: {issues:?}"
        );

        let mut bridge = MockBridge::new(1.0 / 60.0);
        // Place probe at off-center (x=0.05) and too deep (y=0.25 > max_depth 0.14), target at origin.
        let h1 = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.05, 0.25, 0.0), Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let h2 = bridge.spawn_actor(
            2,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&manifest), &mut init_cmds);

        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), h1);
        roles.insert("target".to_string(), h2);

        let scene_id = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.corridor-test:corridor_scene"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("scene should start");
        let stamped: Vec<_> = init_cmds
            .iter()
            .cloned()
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &stamped);

        let mut world = WorldSnapshot::with_capacity(2, 32, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;

        let mut tick_cmds = Vec::new();
        runner.tick(&mut manager, &world, &DummyCtx, &mut tick_cmds);

        let telem = runner
            .corridor_telemetry(scene_id, "target_corridor")
            .expect("live corridor telemetry must be populated");
        // Probe at y=0.25 exceeds `max_depth + 0.02 = 0.16`, so entry_contact is false
        // while depth still clamps to max_depth (normalized_depth == 1.0).
        assert!(
            !telem.entry_contact,
            "probe at y=0.25 (> max_depth + 0.02) must report !entry_contact"
        );
        assert_eq!(telem.radial_strain, 0.0);
        assert!((telem.depth_m - 0.25).abs() < 1e-4);
        assert!(
            (telem.normalized_depth - 1.0).abs() < 1e-4,
            "clamped depth at >= max_depth must normalize to 1.0, got {}",
            telem.normalized_depth
        );
        assert!(
            (telem.radial_offset_m[0] - 0.05).abs() < 1e-4,
            "expected radial offset x=0.05, got {:?}",
            telem.radial_offset_m
        );
        assert!(
            runner.all_corridor_telemetry(scene_id).len() == 1,
            "expected 1 corridor telemetry entry"
        );

        let has_pelvis_corr = tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetPelvisOffset { actor, delta_world, .. }
                if *actor == h1 && delta_world[0] < -0.01 && delta_world[1] < -0.05
        ));
        assert!(
            has_pelvis_corr,
            "expected SetPelvisOffset centering x and clamping depth y on initiator: {tick_cmds:?}"
        );

        let has_effector = tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetSixDofEffector { actor, .. } if *actor == h1
        ));
        assert!(has_effector, "expected SetSixDofEffector for probe: {tick_cmds:?}");

        let has_chain_overrides = tick_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { actor, overrides, .. }
                if *actor == h1 && overrides.len() == 3
        ));
        assert!(
            has_chain_overrides,
            "expected ApplyBonePoseOverrides with 3 chain bones: {tick_cmds:?}"
        );

        // Now place probe cleanly inside corridor bounds (x=0.02 <= 1.5*0.04, y=0.10 <= 0.14+0.02)
        // and confirm entry_contact == true and dynamic radial_strain > 0.
        let engaged_root = TransformPod::from_glam(Vec3::new(0.02, 0.10, 0.0), Quat::IDENTITY);
        bridge.set_actor_bones(
            h1,
            backlot_bridge::default_biped_bones(engaged_root, SkeletonMetrics::preset_average()),
        );
        bridge.capture_snapshot(2, &mut world);
        if let Some(a) = world.actors.iter_mut().find(|a| a.handle == h1) {
            a.root = engaged_root;
        }
        world.delta_sec = 1.0 / 60.0;
        tick_cmds.clear();
        runner.tick(&mut manager, &world, &DummyCtx, &mut tick_cmds);
        let engaged = runner
            .corridor_telemetry(scene_id, "target_corridor")
            .expect("engaged corridor telemetry");
        assert!(
            engaged.entry_contact,
            "probe within radial & depth bounds must report entry_contact"
        );
        assert!(engaged.radial_strain > 0.0);
    }

    #[test]
    fn local_sdf_refinement_and_bidirectional_yield_pushout_verify_bsdf_roundtrip() {
        use std::path::Path;
        use backlot_bridge::TransformPod;
        use glam::{Quat, Vec3};

        // Cross-language check if /tmp/backlot_demo_p3/sdfs/demo_sphere.bsdf exists,
        // otherwise bake a deterministic sphere SDF grid in-memory and roundtrip via bytes.
        let demo_path = Path::new("/tmp/backlot_demo_p3/sdfs/demo_sphere.bsdf");
        let grid = if demo_path.exists() {
            LocalSdfGrid::load_from_file(demo_path).expect("demo_sphere.bsdf should decode")
        } else {
            let baked = LocalSdfGrid::bake_from_fn(
                [16, 16, 16],
                10.0,
                [-0.075, -0.075, -0.075],
                0,
                |p| p.length() - 0.04,
            )
            .expect("bake sphere SDF");
            let bytes = baked.to_bytes();
            LocalSdfGrid::from_bytes(&bytes).expect("roundtrip .bsdf bytes")
        };

        let bone_world = TransformPod::from_glam(Vec3::new(1.0, 2.0, 0.5), Quat::IDENTITY);
        // Query 10mm inside the +X surface of the 40mm-radius sphere (at +30mm X).
        let query_world = Vec3::new(1.03, 2.0, 0.5);
        let refined = refine_contact_with_local_sdf(None, &grid, bone_world, query_world)
            .expect("query inside SDF must produce refined contact");

        assert!(
            refined.signed_distance_m < 0.0 && refined.penetration_mm > 5.0,
            "expected negative SDF distance and >5mm penetration, got {refined:?}"
        );
        assert!(
            refined.normal[0] > 0.8,
            "expected outward +X normal, got {:?}",
            refined.normal
        );

        // Bidirectional yield push-out: penetration exceeds max_squish_mm = 4.0
        let (push_a, push_b) =
            compute_bidirectional_yield_pushout(&refined, 0.75, 0.25, 4.0);
        assert!(push_a.length() > 0.0 && push_b.length() > 0.0);
        let ratio = push_a.length() / push_b.length();
        assert!(
            (ratio - 3.0).abs() < 1e-3,
            "expected 3:1 push-out ratio for compliance 0.75 vs 0.25, got {ratio}"
        );
        assert!(
            push_a.dot(push_b) < 0.0,
            "push-out vectors must oppose each other"
        );

        // When penetration <= max_squish_mm, push-out is zero.
        let (zero_a, zero_b) =
            compute_bidirectional_yield_pushout(&refined, 0.5, 0.5, refined.penetration_mm + 1.0);
        assert_eq!(zero_a, Vec3::ZERO);
        assert_eq!(zero_b, Vec3::ZERO);
    }

    #[test]
    fn phase4_reactive_drivers_spring_bones_phase_warp_and_scale() {
        use backlot_bridge::{MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let toml_src = r#"
schema_version = 1

[pack]
id = "acme.phase4-test"
name = "Phase 4 Test"
version = "1.0.0"

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.mouth]
parent_bone = "SKEL_Head"
kind = "corridor"

[[contact_drivers]]
id = "jaw_open"
source_socket = "mouth"
inputs = ["normalized_depth"]
  [[contact_drivers.targets]]
  bone = "FACIAL_jaw"
  channel = "rot_x_deg"
  curve = [[0.0, 5.0], [1.0, 30.0]]

[[spring_bones]]
id = "chest_jiggle"
bone = "SKEL_Spine2"
freq_hz = 4.0
damping = 0.5
max_offset_mm = 20.0
max_rot_deg = 12.0
gravity_bias = [0.0, 0.0, -9.81]

[[scenes]]
id = "reactive_scene"
display_name = "Reactive Scene"
entry_node = "idle"
  [[scenes.roles]]
  slot = "initiator"
  [[scenes.nodes]]
  id = "idle"
  duration_sec = 1.0
  looping = true
    [[scenes.nodes.clips]]
    role = "initiator"
    anim_dict = "acme@test"
    anim_clip = "idle_a"
    bone_mask = "full_body"
"#;

        let manifest = parse_manifest_toml(toml_src).expect("parse phase4 manifest");
        let issues = lint_manifest(&manifest);
        assert!(
            issues.iter().all(|i| i.severity != LintSeverity::Error),
            "unexpected lint errors: {issues:?}"
        );

        // Standalone contact_drivers-only pack passes E0203.
        let drivers_only = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.drivers-only"
name = "Drivers Only"
version = "1.0.0"
[sockets.mouth]
parent_bone = "SKEL_Head"
[[contact_drivers]]
id = "jaw_open"
source_socket = "mouth"
  [[contact_drivers.targets]]
  bone = "FACIAL_jaw"
  channel = "rot_x_deg"
  curve = [[0.0, 0.0], [1.0, 20.0]]
"#,
        )
        .unwrap();
        assert!(!lint_manifest(&drivers_only).iter().any(|i| i.code == "E0203"));

        // Invalid source_socket -> E0229, invalid spring freq_hz -> E0209.
        let bad_manifest = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.bad-phase4"
name = "Bad Phase 4"
version = "1.0.0"
[[contact_drivers]]
id = "d1"
source_socket = "missing_socket"
  [[contact_drivers.targets]]
  bone = "FACIAL_jaw"
  channel = "rot_x_deg"
[[spring_bones]]
id = "s1"
bone = "SKEL_Spine2"
freq_hz = 0.0
"#,
        )
        .unwrap();
        let bad_issues = lint_manifest(&bad_manifest);
        assert!(bad_issues.iter().any(|i| i.code == "E0229"));
        assert!(bad_issues.iter().any(|i| i.code == "E0209"));

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        let scene_hash = hash_canonical_str("acme.phase4-test:reactive_scene");
        let sid = runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut init_cmds)
            .expect("start scene");

        runner
            .set_scene_phase_warp(sid, PhaseWarpProfile::SnapApex)
            .expect("set phase warp");
        runner
            .set_spring_bone_scale(sid, 0.75)
            .expect("set spring bone scale");
        assert!(runner.set_spring_bone_scale(sid, -1.0).is_err());
        assert!(runner.set_spring_bone_scale(sid, f32::NAN).is_err());

        let init_st: Vec<_> = init_cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut world = WorldSnapshot::default();
        bridge.capture_snapshot(1, &mut world);

        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        cmds.clear();
        bridge.capture_snapshot(2, &mut world);
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);

        let driver_hash = hash_canonical_str("__backlot_reactive_drivers");
        let spring_hash = hash_canonical_str("__backlot_spring_bones");
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::ApplyBonePoseOverrides { actor: a, bone_mask, additive: true, overrides, .. }
                if *a == actor && *bone_mask == driver_hash && !overrides.is_empty()
            )),
            "expected reactive driver ApplyBonePoseOverrides: {cmds:?}"
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::ApplyBonePoseOverrides { actor: a, bone_mask, additive: true, overrides, .. }
                if *a == actor && *bone_mask == spring_hash && !overrides.is_empty()
            )),
            "expected spring bone ApplyBonePoseOverrides: {cmds:?}"
        );

        // Verify apply_reactive_bone_layers works cleanly on ActorRigPose.
        let base_pose = evaluate_actor_rig_pose(
            "initiator",
            actor,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let breathing = compute_procedural_breathing(0.5, 0.8, 0.4, 0.9);
        let layered = apply_reactive_bone_layers(
            &base_pose,
            SkeletonMetrics::preset_average(),
            &[PoseOverrideLayer {
                additive: true,
                weight: 1.0,
                overrides: breathing,
            }],
        );
        assert_eq!(layered.bones.len(), base_pose.bones.len());
    }

    #[test]
    fn phase5_garment_state_keyframe_emits_garment_and_wearable_cmds_and_resolves_garment_sockets() {
        use backlot_bridge::{MockBridge, StampedCommand, TransformPod, WearableFlags};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "acme.phase5-garment"
name = "Phase 5 Garment Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[garment_states.jacket]
slot = "outerwear"
worn_drawable_id = 0
worn_thickness_mm = 12.0
  [garment_states.jacket.open]
  drawable_id = 5
  texture_id = 2
  thickness_mm = 8.0
  exposes_flags = ["exposed_torso"]

[[scenes]]
id = "garment_scene"
display_name = "Garment Scene"
entry_node = "open_jacket"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "open_jacket"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_a"
  bone_mask = "full"
  [[scenes.nodes.keyframes]]
  time_sec = 0.0
  role = "initiator"
  kind = "garment_state"
  garment_slot = "outerwear"
  garment_state = "open"
"#;

        let manifest = parse_manifest_toml(toml).expect("valid phase5 garment manifest");
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        let scene_hash = hash_canonical_str("acme.phase5-garment:garment_scene");
        runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut init_cmds)
            .expect("start scene");

        let init_st: Vec<_> = init_cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut world = WorldSnapshot::default();
        let mut cmds = Vec::new();
        for tick in 1..=3 {
            bridge.capture_snapshot(tick, &mut world);
            runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        }

        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetGarmentState {
                    actor: a,
                    slot,
                    state,
                    drawable: 5,
                    texture: 2,
                    thickness_mm,
                } if *a == actor
                    && *slot == GarmentSlot::Outerwear.as_u8()
                    && *state == GarmentState::Open.as_u8()
                    && (*thickness_mm - 8.0).abs() < 1e-4
            )),
            "expected SetGarmentState for outerwear -> open: {cmds:?}"
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetWearableProp {
                    actor: a,
                    wearable,
                    equipped: true,
                    ..
                } if *a == actor && *wearable == WearableFlags::EXPOSED_TORSO
            )),
            "expected SetWearableProp EXPOSED_TORSO = true: {cmds:?}"
        );

        let snap_ref = manager.current();
        let actor_snap = world.actors.iter().find(|a| a.handle == actor).unwrap();
        let (pos, bone, proxy) = resolve_actor_bone_or_socket(
            actor_snap,
            "garment:zipper",
            "acme.phase5-garment",
            &snap_ref,
            &world,
        );
        assert!(pos.is_finite());
        assert_eq!(bone, Some("SKEL_Spine2"));
        assert_eq!(proxy, Some("chest"));
    }

    #[test]
    fn rule_less_garment_removal_names_the_slot_and_leaves_the_category_to_the_backend() {
        use backlot_bridge::{
            GarmentActionKind, GarmentSlotId, MockBridge, StampedCommand, TransformPod,
        };
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "acme.rule-less-removal"
name = "Rule-less Removal Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "strip"
display_name = "Strip"
entry_node = "only"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "only"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_a"
  bone_mask = "full"
  [[scenes.nodes.keyframes]]
  time_sec = 0.0
  role = "initiator"
  kind = "garment_state"
  garment_slot = "bottom"
  garment_state = "removed"
"#;

        let manifest = parse_manifest_toml(toml).expect("valid manifest");
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.rule-less-removal:strip"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start scene");
        let init_st: Vec<_> = init_cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut world = WorldSnapshot::default();
        let mut cmds = Vec::new();
        for tick in 1..=3 {
            bridge.capture_snapshot(tick, &mut world);
            runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        }

        // No garment rule covers the slot, so the stage has no engine category to name. It must
        // send the canonical slot id with `category_hash: 0` and let the backend resolve it; a
        // hash of the slot's own name is not a category any engine knows.
        let actions: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                SceneCommand::ApplyGarmentAction {
                    actor: a,
                    slot_id,
                    state_id,
                    action,
                    ..
                } if *a == actor => Some((*slot_id, *state_id, *action)),
                _ => None,
            })
            .collect();
        assert_eq!(
            actions,
            vec![(
                GarmentSlotId::Bottom.as_u8(),
                GarmentState::Removed.as_u8(),
                GarmentActionKind::RemoveCategory {
                    category_hash: 0,
                    drop_as_prop: false,
                },
            )],
            "{cmds:?}"
        );
    }

    #[test]
    fn phase5_mock_bridge_appearance_snapshot_and_restore_on_abort() {
        use backlot_bridge::{MockBridge, StampedCommand, TransformPod, WearableFlags};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "acme.phase5-restore"
name = "Phase 5 Restore Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[garment_states.jacket]
slot = "outerwear"
worn_drawable_id = 0
worn_thickness_mm = 10.0
  [garment_states.jacket.removed]
  drawable_id = 15
  texture_id = 0
  thickness_mm = 0.0

[[scenes]]
id = "strip_scene"
display_name = "Strip Scene"
entry_node = "strip"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "strip"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_a"
  bone_mask = "full"
  [[scenes.nodes.keyframes]]
  time_sec = 0.0
  role = "initiator"
  kind = "garment_state"
  garment_slot = "outerwear"
  garment_state = "removed"
"#;

        let manifest = parse_manifest_toml(toml).expect("valid manifest");
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );

        // Equip JACKET before starting the scene.
        bridge.execute_commands(
            0,
            &[StampedCommand {
                issued_tick: 0,
                command: SceneCommand::SetWearableProp {
                    actor,
                    wearable: WearableFlags::JACKET,
                    equipped: true,
                    prop_hash: 0,
                },
            }],
        );
        let mut pre_world = WorldSnapshot::default();
        bridge.capture_snapshot(0, &mut pre_world);
        assert!(pre_world.actors[0].wearables.contains(WearableFlags::JACKET));

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        let scene_hash = hash_canonical_str("acme.phase5-restore:strip_scene");
        let sid = runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut init_cmds)
            .expect("start scene");

        let init_st: Vec<_> = init_cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 1,
                command,
            })
            .collect();
        bridge.execute_commands(1, &init_st);

        let mut world = WorldSnapshot::default();
        let mut cmds = Vec::new();
        for tick in 2..=4 {
            bridge.capture_snapshot(tick, &mut world);
            runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        }

        let tick_st: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 3,
                command,
            })
            .collect();
        bridge.execute_commands(3, &tick_st);

        let mut mid_world = WorldSnapshot::default();
        bridge.capture_snapshot(4, &mut mid_world);
        assert!(
            !mid_world.actors[0].wearables.contains(WearableFlags::JACKET),
            "JACKET should be removed during scene"
        );

        let mut abort_cmds = Vec::new();
        assert!(runner.abort_scene(&mut manager, sid, &mut abort_cmds));
        let abort_st: Vec<_> = abort_cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 5,
                command,
            })
            .collect();
        bridge.execute_commands(5, &abort_st);

        let mut post_world = WorldSnapshot::default();
        bridge.capture_snapshot(6, &mut post_world);
        assert!(
            post_world.actors[0].wearables.contains(WearableFlags::JACKET),
            "MockBridge must restore JACKET wearable on scene abort"
        );
    }

    #[test]
    fn phase5_two_actor_scene_emits_inject_cloth_colliders() {
        use backlot_bridge::{MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "acme.phase5-cloth"
name = "Phase 5 Cloth Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "two_actor"
display_name = "Two Actor"
entry_node = "idle"

[[scenes.roles]]
slot = "initiator"

[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "idle"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_a"
  bone_mask = "full"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "dict_b"
  anim_clip = "clip_b"
  bone_mask = "full"
"#;

        let manifest = parse_manifest_toml(toml).expect("valid manifest");
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let init_h = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, -0.6, 0.0), Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let targ_h = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), init_h);
        roles.insert("target".to_string(), targ_h);
        let scene_hash = hash_canonical_str("acme.phase5-cloth:two_actor");
        runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut init_cmds)
            .expect("start scene");

        let init_st: Vec<_> = init_cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut world = WorldSnapshot::default();
        let mut cmds = Vec::new();
        for tick in 1..=3 {
            bridge.capture_snapshot(tick, &mut world);
            runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        }

        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::InjectClothColliders {
                    target_actor,
                    source_actor,
                    capsules,
                } if *target_actor == targ_h && *source_actor == init_h && capsules.len() == 6
            )),
            "expected InjectClothColliders from initiator to target: {cmds:?}"
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::InjectClothColliders {
                    target_actor,
                    source_actor,
                    capsules,
                } if *target_actor == init_h && *source_actor == targ_h && capsules.len() == 6
            )),
            "expected InjectClothColliders from target to initiator: {cmds:?}"
        );
    }

    #[test]
    fn phase5_emergency_abort_emits_euphoria_velocity_handoff() {
        use backlot_bridge::{ActorStateFlags, MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "acme.phase5-abort"
name = "Phase 5 Abort Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "abort_scene"
display_name = "Abort Scene"
entry_node = "idle"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "idle"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "dict_a"
  anim_clip = "clip_a"
  bone_mask = "full"
"#;

        let manifest = parse_manifest_toml(toml).expect("valid manifest");
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[manifest], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        let scene_hash = hash_canonical_str("acme.phase5-abort:abort_scene");
        runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut init_cmds)
            .expect("start scene");

        let init_st: Vec<_> = init_cmds
            .drain(..)
            .map(|command| StampedCommand {
                issued_tick: 0,
                command,
            })
            .collect();
        bridge.execute_commands(0, &init_st);

        let mut world = WorldSnapshot::default();
        let mut cmds = Vec::new();
        for tick in 1..=3 {
            bridge.capture_snapshot(tick, &mut world);
            runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);
        }

        // Simulate emergency combat flag on the actor.
        cmds.clear();
        world.actors[0].flags.insert(ActorStateFlags::IN_COMBAT);
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);

        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetEuphoriaVelocityHandoff {
                    actor: a,
                    stiffness,
                    ..
                } if *a == actor && (*stiffness - 0.35).abs() < 1e-6
            )),
            "expected SetEuphoriaVelocityHandoff on emergency combat abort: {cmds:?}"
        );
    }

    #[test]
    fn multi_mod_5_stage_pose_layer_stack_and_scratch_capacity_invariance() {
        use backlot_bridge::bones::{SKEL_HEAD, SKEL_L_HAND, SKEL_SPINE2, SKEL_SPINE3};
        use backlot_bridge::{BonePoseOverride, TransformPod};
        use glam::{Quat, Vec3};

        const SKEL_EYE_L: u16 = 25260;
        const SKEL_JAW: u16 = 20623;

        let skel = SkeletonMetrics::preset_average();
        let actor = EntityHandle::new(11, 1);

        // Stage 1: Base Scene layer.
        let base_layers = [PoseOverrideLayer {
            additive: false,
            weight: 1.0,
            overrides: vec![BonePoseOverride {
                bone_id: SKEL_SPINE2,
                local_translation: None,
                local_rotation: Some(Quat::from_rotation_x(0.08).to_array()),
                local_scale: None,
                weight: 1.0,
            }],
        }];

        // Stage 2: Additive Layer + Corridor output (simulated spine/hand additive delta).
        let corridor_out = solve_corridor_contact(&CorridorSolveInput {
            corridor_world: TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.9), Quat::IDENTITY),
            corridor: CorridorGeometry {
                entry_radius_m: 0.14,
                min_depth_m: 0.0,
                max_depth_m: 0.4,
                curve_bend_deg: [0.0, 0.0],
                max_cone_deg: 35.0,
            },
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.25, 0.9), Quat::IDENTITY),
            probe_tip_world: Vec3::new(0.0, 0.05, 0.9),
            probe_radius_m: 0.04,
            chain: None,
            prev_depth_m: Some(0.0),
            dt: 1.0 / 60.0,
            probe_yield: 0.5,
            corridor_yield: 0.5,
        });
        assert!(corridor_out.telemetry.depth_m.is_finite());

        let additive_layers = [PoseOverrideLayer {
            additive: true,
            weight: 1.0,
            overrides: vec![BonePoseOverride {
                bone_id: SKEL_SPINE3,
                local_translation: None,
                local_rotation: Some(Quat::from_rotation_z(0.05).to_array()),
                local_scale: None,
                weight: 1.0,
            }],
        }];

        // Stage 3: Multi-Chain 6-DoF effector.
        let effectors = [EffectorTarget {
            source_bone_id: SKEL_L_HAND,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: Vec3::new(0.25, -0.35, 1.15),
            target_rot: None,
            position_weight: 0.85,
            orientation_weight: 0.0,
            align_mode: EffectorAlignMode::PositionOnly,
        }];

        // Stage 4: Contact Driver + Spring Bone reactive layer.
        let driver_val = eval_driver_curve(&[[0.0, 0.0], [1.0, 0.04]], 0.5);
        let mut spring_rt = ActorSpringBoneRuntime::new();
        let spring_overrides = spring_rt.step(
            &[SpringBoneSpec {
                id: "head_bob".into(),
                bone: "SKEL_Head".into(),
                freq_hz: 4.0,
                damping: 0.7,
                response: 1.0,
                max_offset_mm: 40.0,
                max_rot_deg: 8.0,
                gravity_bias: [0.0; 3],
                ..SpringBoneSpec::default()
            }],
            &[(SKEL_HEAD, TransformPod::IDENTITY)],
            &[(SKEL_HEAD, Vec3::new(0.0, 0.0, driver_val))],
            1.0 / 60.0,
        );
        let reactive_layers = [PoseOverrideLayer {
            additive: true,
            weight: 1.0,
            overrides: spring_overrides,
        }];

        // Stage 5: Facial arbitration (EyesGaze + MouthContact overriding MouthAudio).
        let eye_rot = Quat::from_rotation_z(0.12).to_array();
        let mouth_audio_rot = Quat::from_rotation_x(0.45).to_array();
        let mouth_contact_rot = Quat::from_rotation_x(-0.18).to_array();
        let facial_layers = [
            (
                FacialSubScope::EyesGaze,
                vec![BonePoseOverride {
                    bone_id: SKEL_EYE_L,
                    local_translation: None,
                    local_rotation: Some(eye_rot),
                    local_scale: None,
                    weight: 1.0,
                }],
            ),
            (
                FacialSubScope::MouthAudio,
                vec![BonePoseOverride {
                    bone_id: SKEL_JAW,
                    local_translation: None,
                    local_rotation: Some(mouth_audio_rot),
                    local_scale: None,
                    weight: 1.0,
                }],
            ),
            (
                FacialSubScope::MouthContact,
                vec![BonePoseOverride {
                    bone_id: SKEL_JAW,
                    local_translation: None,
                    local_rotation: Some(mouth_contact_rot),
                    local_scale: None,
                    weight: 1.0,
                }],
            ),
        ];

        let facial_state = FacialArbitrationState {
            mouth_contact_active: true,
        };
        let arbitrated = facial_state.arbitrate_facial_overrides(&facial_layers);
        assert_eq!(arbitrated.len(), 2, "MouthAudio must be suppressed");
        assert_eq!(arbitrated[0].bone_id, SKEL_EYE_L);
        assert_eq!(arbitrated[1].bone_id, SKEL_JAW);
        assert_eq!(arbitrated[1].local_rotation, Some(mouth_contact_rot));

        let input = PoseLayerStackInput {
            role: "initiator",
            actor,
            root: TransformPod::IDENTITY,
            skel,
            posture: PostureState::Standing,
            base_layers: &base_layers,
            pre_expr_ik_layer: None,
            additive_layers: &additive_layers,
            pelvis_offset_m: [0.0; 3],
            ik_pins: &[],
            effectors: &effectors,
            reactive_layers: &reactive_layers,
            facial_state,
            facial_layers: &facial_layers,
        };

        let mut scratch = PoseEvalScratch::default();
        // Call 1: warm-up scratch capacities.
        let pose1 = evaluate_pose_layer_stack_into(&mut scratch, &input);
        let cap_layers = scratch.layers.capacity();
        let cap_bones = scratch.bones.capacity();
        let cap_effectors = scratch.effectors.capacity();
        let cap_final = scratch.final_overrides.capacity();

        // Calls 2 & 3: capacities must remain strictly invariant (zero reallocations).
        let pose2 = evaluate_pose_layer_stack_into(&mut scratch, &input);
        let pose3 = evaluate_pose_layer_stack_into(&mut scratch, &input);

        assert_eq!(scratch.layers.capacity(), cap_layers);
        assert_eq!(scratch.bones.capacity(), cap_bones);
        assert_eq!(scratch.effectors.capacity(), cap_effectors);
        assert_eq!(scratch.final_overrides.capacity(), cap_final);
        assert_eq!(pose1.bones, pose2.bones);
        assert_eq!(pose2.bones, pose3.bones);
    }

    #[test]
    fn legacy_bclip_v1_and_minimal_manifest_deserialization_regression() {
        // 1. Legacy minimal manifest.toml without Pass 6 taxonomy fields.
        let legacy_toml = r#"
schema_version = 1

[pack]
id = "legacy.minimal"
name = "Legacy Minimal"
version = "1.0.0"

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "idle_stand"
display_name = "Idle Stand"
entry_node = "loop_node"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "loop_node"
duration_sec = 2.0
looping = true

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "amb@world_human_stand@male@idle_a"
anim_clip = "idle_a"
bone_mask = "full_body"
"#;
        let parsed = parse_manifest_toml(legacy_toml).expect("legacy manifest must parse");
        assert_eq!(parsed.pack.content_rating, ContentRating::Sfw);
        assert!(parsed.pack.categories.is_empty());
        assert_eq!(parsed.scenes[0].content_rating, ContentRating::Sfw);
        assert!(parsed.scenes[0].categories.is_empty());

        // 2. Legacy .bclip v1 binary round-trip.
        let clip = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::LOOPING,
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 33,
                clip_id_hash: 1,
            },
            tracks: vec![BclipTrack {
                bone_id: backlot_bridge::bones::SKEL_PELVIS,
                translations: Some(vec![[0.0, 0.0, 0.95], [0.0, 0.0, 0.96]]),
                rotations: Some(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]]),
            }],
            root_motion: None,
            markers: Vec::new(),
        };
        let bytes = clip.to_bytes();
        let decoded = Bclip::from_bytes(&bytes).expect("legacy bclip v1 must decode");
        assert_eq!(decoded.header.version, 1);
        assert_eq!(decoded.tracks.len(), 1);
        assert_eq!(decoded.tracks[0].bone_id, backlot_bridge::bones::SKEL_PELVIS);
    }

    #[test]
    fn golden_deterministic_trace_lifecycle_byte_identical() {
        use backlot_bridge::{ActorStateFlags, MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let toml = r#"
schema_version = 1

[pack]
id = "acme.golden-trace"
name = "Golden Trace"
version = "1.0.0"
content_rating = "sfw"
categories = ["social", "duo"]

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "golden_duo"
display_name = "Golden Duo"
entry_node = "entry"
content_rating = "sfw"
categories = ["social"]

[scenes.approach]
capture_radius_m = 0.95
move_speed = "walk"
timeout_sec = 4.0

[[scenes.roles]]
slot = "initiator"

[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "entry"
duration_sec = 0.5
looping = false

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "dict_a"
anim_clip = "clip_entry"
bone_mask = "full_body"

[[scenes.nodes.clips]]
role = "target"
anim_dict = "dict_a"
anim_clip = "clip_entry_t"
bone_mask = "full_body"

[[scenes.nodes.keyframes]]
time_sec = 0.1
kind = "garment_state"
role = "initiator"
garment_slot = "outerwear"
garment_state = "open"

[[scenes.nodes]]
id = "phase_two"
duration_sec = 1.0
looping = true

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "dict_a"
anim_clip = "clip_phase_two"
bone_mask = "full_body"

[[scenes.nodes.clips]]
role = "target"
anim_dict = "dict_a"
anim_clip = "clip_phase_two_t"
bone_mask = "full_body"

[[scenes.edges]]
from = "entry"
to = "phase_two"
trigger = "on_complete"
"#;
        let pack = parse_manifest_toml(toml).expect("golden manifest");
        let run_once = || -> Vec<u8> {
            let mut bridge = MockBridge::default();
            let a1 = bridge.spawn_actor(
                1,
                TransformPod::from_glam(Vec3::new(0.0, -1.5, 0.0), Quat::IDENTITY),
                SkeletonMetrics::preset_average(),
                false,
            );
            let a2 = bridge.spawn_actor(
                2,
                TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
                SkeletonMetrics::preset_average(),
                true,
            );

            let mut trace: Vec<SceneCommand> = Vec::new();
            let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut trace);
            let mut runner = SceneRunner::new(4);
            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), a1);
            roles.insert("target".into(), a2);
            let scene_hash = hash_canonical_str("acme.golden-trace:golden_duo");
            let id = runner
                .start_scene(&mut manager, scene_hash, roles, None, &mut trace)
                .expect("start_scene");
            let init_stamped: Vec<_> = trace
                .iter()
                .cloned()
                .map(|command| StampedCommand {
                    issued_tick: 0,
                    command,
                })
                .collect();
            bridge.execute_commands(0, &init_stamped);

            let mut world = WorldSnapshot {
                delta_sec: 0.05,
                ..Default::default()
            };

            // 1. Approach ticks, then move initiator within capture radius.
            for tick in 1..=20 {
                bridge.capture_snapshot(tick, &mut world);
                if tick >= 4 {
                    world.actors[0].root =
                        TransformPod::from_glam(Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY);
                }
                world.delta_sec = 0.05;
                let before = trace.len();
                runner.tick(&mut manager, &world, &DummyCtx, &mut trace);
                let stamped: Vec<_> = trace[before..]
                    .iter()
                    .cloned()
                    .map(|command| StampedCommand {
                        issued_tick: tick,
                        command,
                    })
                    .collect();
                bridge.execute_commands(tick, &stamped);
            }

            // Should have switched to phase_two by now and emitted SetGarmentState.
            assert_eq!(runner.current_node_id(id), Some("phase_two"));
            assert!(trace.iter().any(|c| matches!(
                c,
                SceneCommand::SetGarmentState {
                    actor,
                    state: 1,
                    ..
                } if *actor == a1
            )));

            // 2. Emergency combat abort -> exact appearance restoration.
            world.actors[0].flags.insert(ActorStateFlags::IN_COMBAT);
            runner.tick(&mut manager, &world, &DummyCtx, &mut trace);
            assert!(trace.iter().any(|c| matches!(
                c,
                SceneCommand::RestoreActorAppearance { actor, .. } if *actor == a1
            )));

            serde_json::to_vec(&trace).expect("serialize golden trace")
        };

        let bytes_run1 = run_once();
        let bytes_run2 = run_once();
        assert_eq!(
            bytes_run1, bytes_run2,
            "SceneCommand trace must be byte-identical across 2 independent runs"
        );
    }

    #[test]
    fn phase_a2_socket_rotates_by_tilted_parent_bone_and_falls_back_to_root() {
        use backlot_bridge::{bone_name_to_id, default_biped_bones, MockBridge, TransformPod};
        use glam::{Quat, Vec3};

        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.socket-parent-rot"
name = "Socket Parent Rot"
version = "1.0.0"
[sockets.brow_tip]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.10, 0.0]
proxy_part = "head"
"#,
        )
        .unwrap();
        let mut cmds = Vec::new();
        let manager = ManifestManager::new(&[pack], &mut cmds);
        let snap_manifest = manager.current();

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let avg = SkeletonMetrics::preset_average();
        let actor = bridge.spawn_actor(1, TransformPod::IDENTITY, avg, false);

        // Pitch SKEL_Head upward +90 deg around +X while actor root remains identity.
        // Local -Y rotated by +90 deg around +X becomes world -Z? Wait:
        // (+X) x (-Y) = -Z, so +90 deg around +X maps (0, -0.10, 0) -> (0, 0, -0.10).
        let head_pitch = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let head_id = bone_name_to_id("SKEL_Head").unwrap();
        let mut bones = default_biped_bones(TransformPod::IDENTITY, avg);
        let head_pos = bones
            .iter()
            .find_map(|&(id, tf)| (id == head_id).then_some(tf.position_vec3()))
            .unwrap();
        for (id, tf) in &mut bones {
            if *id == head_id {
                *tf = TransformPod::from_glam(head_pos, head_pitch);
            }
        }
        bridge.set_actor_bones(actor, bones);

        let mut world = WorldSnapshot::with_capacity(2, 32, 1, 1);
        bridge.capture_snapshot(1, &mut world);
        let actor_snap = world.actors.iter().find(|a| a.handle == actor).unwrap();

        let (resolved_pos, _, _) = resolve_actor_bone_or_socket(
            actor_snap,
            "acme.socket-parent-rot:brow_tip",
            "acme.socket-parent-rot",
            &snap_manifest,
            &world,
        );
        let expected_tilted = head_pos + head_pitch * Vec3::new(0.0, -0.10, 0.0);
        assert!(
            (resolved_pos - expected_tilted).length() < 1e-4,
            "socket offset must rotate by tilted parent bone rotation: got {resolved_pos:?}, expected {expected_tilted:?}"
        );

        // Garment socket on tilted SKEL_Neck_1 also rotates by parent bone rotation.
        let neck_id = bone_name_to_id("SKEL_Neck_1").unwrap();
        let mut bones_neck = default_biped_bones(TransformPod::IDENTITY, avg);
        let neck_pos = bones_neck
            .iter()
            .find_map(|&(id, tf)| (id == neck_id).then_some(tf.position_vec3()))
            .unwrap();
        for (id, tf) in &mut bones_neck {
            if *id == neck_id {
                *tf = TransformPod::from_glam(neck_pos, head_pitch);
            }
        }
        bridge.set_actor_bones(actor, bones_neck);
        bridge.capture_snapshot(2, &mut world);
        let actor_snap2 = world.actors.iter().find(|a| a.handle == actor).unwrap();
        let (garment_pos, _, _) = resolve_actor_bone_or_socket(
            actor_snap2,
            "garment:collar",
            "acme.socket-parent-rot",
            &snap_manifest,
            &world,
        );
        assert!(
            (garment_pos.z - neck_pos.z) < -0.04,
            "garment:collar must rotate with tilted SKEL_Neck_1: neck={neck_pos:?}, collar={garment_pos:?}"
        );

        // When parent bone is missing from snapshot, fall back cleanly to actor root rotation.
        let root_rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let actor_no_bones = bridge.spawn_actor(2, TransformPod::from_glam(Vec3::ZERO, root_rot), avg, false);
        bridge.set_actor_bones(actor_no_bones, Vec::new());
        bridge.capture_snapshot(3, &mut world);
        let snap_nb = world.actors.iter().find(|a| a.handle == actor_no_bones).unwrap();
        let (fallback_pos, _, _) = resolve_actor_bone_or_socket(
            snap_nb,
            "acme.socket-parent-rot:brow_tip",
            "acme.socket-parent-rot",
            &snap_manifest,
            &world,
        );
        // Local (0, -0.10, 0) rotated +90 deg around Z -> (+0.10, 0, 0).
        assert!(
            (fallback_pos.x - 0.10).abs() < 1e-4,
            "missing parent bone must fall back to root rotation: got {fallback_pos:?}"
        );
    }

    #[test]
    fn phase_a2_breathing_without_spring_bones_layer_xor_and_dedup() {
        use backlot_bridge::{MockBridge, StampedCommand, TransformPod};
        use std::collections::BTreeSet;

        // 1. Pack with NO spring_bones still emits procedural breathing & non-zero layer XOR.
        let pack_no_spring = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.breath-only"
name = "Breath Only"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "idle_scene"
display_name = "Idle"
entry_node = "idle"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "idle"
duration_sec = 2.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack_no_spring], &mut init_cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        runner
            .start_scene(&mut manager, hash_canonical_str("acme.breath-only:idle_scene"), roles, None, &mut init_cmds)
            .unwrap();
        let init_st: Vec<_> = init_cmds.drain(..).map(|command| StampedCommand { issued_tick: 0, command }).collect();
        bridge.execute_commands(0, &init_st);

        let mut world = WorldSnapshot::default();
        bridge.capture_snapshot(1, &mut world);
        world.delta_sec = 1.0 / 60.0;
        let mut cmds = Vec::new();
        runner.tick(&mut manager, &world, &DummyCtx, &mut cmds);

        let spring_mask = hash_canonical_str("__backlot_spring_bones");
        let breath_cmd = cmds.iter().find_map(|c| match c {
            SceneCommand::ApplyBonePoseOverrides {
                actor: a,
                clip_hash,
                bone_mask,
                additive: true,
                overrides,
                ..
            } if *a == actor && *bone_mask == spring_mask => Some((*clip_hash, *bone_mask, overrides.clone())),
            _ => None,
        }).expect("procedural breathing must run even when snapshot.spring_bones is empty");
        assert_ne!(breath_cmd.0 ^ breath_cmd.1, 0, "spring/breathing layer_id XOR must be non-zero");
        assert_eq!(breath_cmd.2.len(), 2, "expected SKEL_Spine2 + SKEL_Spine3 breathing overrides");

        // 2. Pack with spring bone ALSO targeting SKEL_Spine3 + contact_driver must deduplicate bone_id
        // and produce distinct non-zero layer_id XORs for drivers vs spring/breathing.
        let pack_overlap = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.spring-dedup"
name = "Spring Dedup"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[sockets.mouth]
parent_bone = "SKEL_Head"
[[spring_bones]]
id = "chest_jiggle"
bone = "SKEL_Spine3"
freq_hz = 4.0
damping = 0.55
[[contact_drivers]]
id = "jaw_driver"
source_socket = "mouth"
[[contact_drivers.targets]]
bone = "FACIAL_jaw"
channel = "rot_x_deg"
curve = [[0.0, 5.0], [1.0, 20.0]]
[[scenes]]
id = "s1"
display_name = "S1"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
"#,
        )
        .unwrap();
        let mut init2 = Vec::new();
        let mut mgr2 = ManifestManager::new(&[pack_overlap], &mut init2);
        let mut runner2 = SceneRunner::default();
        let mut roles2 = BTreeMap::new();
        roles2.insert("initiator".to_string(), actor);
        runner2
            .start_scene(&mut mgr2, hash_canonical_str("acme.spring-dedup:s1"), roles2, None, &mut init2)
            .unwrap();
        let mut cmds2 = Vec::new();
        runner2.tick(&mut mgr2, &world, &DummyCtx, &mut cmds2);

        let driver_mask = hash_canonical_str("__backlot_reactive_drivers");
        let driver_xor = cmds2.iter().find_map(|c| match c {
            SceneCommand::ApplyBonePoseOverrides { clip_hash, bone_mask, .. } if *bone_mask == driver_mask => {
                Some(*clip_hash ^ *bone_mask)
            }
            _ => None,
        }).expect("expected reactive driver command");
        let (spring_xor, spring_ovs) = cmds2.iter().find_map(|c| match c {
            SceneCommand::ApplyBonePoseOverrides { clip_hash, bone_mask, overrides, .. } if *bone_mask == spring_mask => {
                Some((*clip_hash ^ *bone_mask, overrides.clone()))
            }
            _ => None,
        }).expect("expected spring+breathing command");
        assert_ne!(driver_xor, 0);
        assert_ne!(spring_xor, 0);
        assert_ne!(driver_xor, spring_xor, "reactive drivers and spring/breathing must have distinct XOR layer IDs");
        let unique_bones: BTreeSet<u16> = spring_ovs.iter().map(|o| o.bone_id).collect();
        assert_eq!(
            unique_bones.len(),
            spring_ovs.len(),
            "duplicate SKEL_Spine3 from spring + breathing must be deduplicated: {spring_ovs:?}"
        );
    }

    #[test]
    fn phase_a2_edge_transition_teardown_stage2_warp_non_looping_warp_and_multi_bclip_inertializers() {
        use backlot_bridge::{
            bones::{SKEL_R_HAND, SKEL_SPINE2},
            MockBridge, StampedCommand, TransformPod,
        };
        use glam::{Quat, Vec3};
        use std::sync::Arc;

        // 1. Edge transition teardown (including corridor chain_bone_overrides, IK pins, bclips, telemetry)
        // + Multi-.bclip independent inertializers + non-looping phase_warp clamp + jump_to_node start_elapsed.
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.phase-a2-runner"
name = "Phase A2 Runner"
version = "1.0.0"

[bone_masks.base_body]
mode = "override"
bones = ["SKEL_R_Hand"]
include_children = false

[bone_masks.add_torso]
mode = "additive"
bones = ["SKEL_Spine2"]
include_children = false

[sockets.probe_chain]
parent_bone = "SKEL_Pelvis"
kind = "chain"
offset_local = [0.0, 0.0, 0.0]
chain_bones = ["SKEL_Spine0", "SKEL_Spine1"]
segment_radii_m = [0.03, 0.02]
max_bend_per_joint_deg = 12.0

[sockets.target_corridor]
parent_bone = "SKEL_Pelvis"
kind = "corridor"
offset_local = [0.0, 0.0, 0.0]
entry_radius_m = 0.05
min_depth_m = 0.0
max_depth_m = 0.20
curve_bend_deg = [16.0, 0.0]

[[scenes]]
id = "runner_check"
display_name = "Runner Check"
entry_node = "node_a"

[scenes.approach]
capture_radius_m = 1.5
warp_duration_sec = 0.25

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "node_a"
duration_sec = 0.5
looping = false
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_chain"
  target_bone = "target_corridor"
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/base_a.bclip"
  bone_mask = "base_body"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/add_a.bclip"
  bone_mask = "add_torso"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_hand"
  target_kind = "world_ground"
  offset_local = [0.0, -0.2, 0.5]
  weight_curve = [[0.0, 1.0], [0.5, 1.0]]

[[scenes.nodes]]
id = "node_b"
duration_sec = 1.0
looping = false
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "d@b"
  anim_clip = "c_b"
  bone_mask = "base_body"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "world_ground"
  offset_local = [0.0, -0.2, 0.5]
  weight_curve = [[0.0, 0.0], [0.5, 1.0], [1.0, 1.0]]

[[scenes.edges]]
from = "node_a"
to = "node_b"
trigger = "on_complete"
"#,
        )
        .unwrap();

        let make_non_loop_clip = |bone_id: u16, x0: f32, x1: f32, additive: bool, name: &str| {
            Arc::new(Bclip {
                header: BclipHeader {
                    version: BCLIP_VERSION,
                    flags: if additive { BclipFlags::ADDITIVE } else { BclipFlags::empty() },
                    fps: 10,
                    bone_count: 1,
                    frame_count: 6,
                    marker_count: 0,
                    reserved: 0,
                    duration_ms: 500,
                    clip_id_hash: bclip::fnv1a_64(name.as_bytes()),
                },
                tracks: vec![BclipTrack {
                    bone_id,
                    translations: Some((0..6).map(|i| [x0 + (x1 - x0) * (i as f32 / 5.0), 0.0, 0.0]).collect()),
                    rotations: Some(vec![Quat::IDENTITY.to_array(); 6]),
                }],
                root_motion: None,
                markers: Vec::new(),
            })
        };

        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert_for_pack(
            "acme.phase-a2-runner",
            "clips/base_a.bclip",
            make_non_loop_clip(SKEL_R_HAND, 0.0, 1.0, false, "base_a"),
        );
        clip_lib.insert_for_pack(
            "acme.phase-a2-runner",
            "clips/add_a.bclip",
            make_non_loop_clip(SKEL_SPINE2, 0.0, 0.2, true, "add_a"),
        );

        let mut bridge = MockBridge::new(0.1);
        let h1 = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, 0.10, 0.0), Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let h2 = bridge.spawn_actor(
            2,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), h1);
        roles.insert("target".to_string(), h2);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("acme.phase-a2-runner:runner_check"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();
        runner.set_scene_phase_warp(sid, PhaseWarpProfile::SnapApex).unwrap();

        let init_st: Vec<_> = cmds.drain(..).map(|command| StampedCommand { issued_tick: 0, command }).collect();
        bridge.execute_commands(0, &init_st);

        let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
        let base_mask = hash_canonical_str("base_body");
        let add_mask = hash_canonical_str("add_torso");

        // Tick through node_a (0.1s..0.5s). On final tick (0.5s), non-looping phase_warp must
        // clamp u to 1.0 (base_a x == 1.0, NOT wrapped back to 0.0!) and transition_to_edge must
        // cleanly zero dropped IK pins, bclips (including corridor chain_bone_overrides), and telemetry.
        let mut saw_clamped_end = false;
        let mut edge_cmds = Vec::new();
        for tick in 1..=10u64 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 0.1;
            cmds.clear();
            runner.tick_with_clips(&world, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut cmds);

            // Base and additive .bclip tracks must stay independent (no cross-bone bleed).
            let base_ov = cmds.iter().find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides { bone_mask, weight, overrides, .. }
                    if *bone_mask == base_mask && *weight > 0.0 => Some(overrides.clone()),
                _ => None,
            });
            let add_ov = cmds.iter().find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides { bone_mask, weight, overrides, .. }
                    if *bone_mask == add_mask && *weight > 0.0 => Some(overrides.clone()),
                _ => None,
            });
            if let (Some(b), Some(a)) = (base_ov, add_ov) {
                assert!(b.iter().all(|o| o.bone_id == SKEL_R_HAND), "base inertializer leaked spine bone: {b:?}");
                assert!(a.iter().all(|o| o.bone_id == SKEL_SPINE2), "additive inertializer leaked hand bone: {a:?}");
                if runner.current_node_id(sid) == Some("node_b") {
                    // On the final tick of node_a (`elapsed_sec >= duration_sec = 0.5s`),
                    // non-looping phase_warp must clamp `u` to `1.0` (`bx ~ 1.0`), NEVER wrap to `0.0`!
                    let bx = b[0].local_translation.unwrap()[0];
                    assert!(
                        bx > 0.9,
                        "non-looping phase_warp at t>=dur must clamp to end (~1.0), not wrap to 0.0: got {bx}"
                    );
                    saw_clamped_end = true;
                }
            }

            if runner.current_node_id(sid) == Some("node_b") {
                edge_cmds = cmds.clone();
                break;
            }
        }
        assert!(saw_clamped_end, "expected to observe clamped end of non-looping phase-warped clip");
        assert_eq!(runner.current_node_id(sid), Some("node_b"));

        // Verify transition_to_edge zeroed IK pin, corridor chain_bone_overrides, and cleared telemetry!
        assert!(
            edge_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetTwoBoneIkPin { actor, limb: backlot_bridge::LimbSlot::LeftHand, weight, .. }
                if *actor == h1 && *weight == 0.0
            )),
            "transition_to_edge must zero dropped active_ik_pins"
        );
        let chain_hash = hash_canonical_str("__backlot_corridor_chain:clip");
        assert!(
            runner.all_corridor_telemetry(sid).is_empty(),
            "transition_to_edge must clear stale corridor_telemetry"
        );
        // Corridor layers are no longer zeroed on the transition tick itself (that write would
        // follow this tick's valid ones and snap them): the dropped chain layer is cleared by the
        // next tick's emission instead.
        bridge.capture_snapshot(11, &mut world);
        world.delta_sec = 0.1;
        let mut next_cmds = Vec::new();
        runner.tick_with_clips(&world, &mut manager, &DummyCtx, None, Some(&clip_lib), &mut next_cmds);
        assert!(
            next_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, weight, .. }
                if *actor == h1 && *clip_hash == chain_hash && *weight == 0.0
            )),
            "the tick after transition_to_edge must zero tracked corridor chain_bone_overrides"
        );

        // 2. Stage-2 warp vs emit_node_pelvis_offsets: no zeroing tug-of-war while warp is active!
        let warp_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.warp-tug"
name = "Warp Tug"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "warp_scene"
display_name = "Warp Scene"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 1.2
warp_duration_sec = 0.25
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
"#,
        )
        .unwrap();
        let mut w_cmds = Vec::new();
        let mut w_mgr = ManifestManager::new(&[warp_pack], &mut w_cmds);
        let mut w_runner = SceneRunner::default();
        let mut w_bridge = MockBridge::new(0.05);
        let wa = w_bridge.spawn_actor(10, TransformPod::from_glam(Vec3::new(0.0, 0.80, 0.0), Quat::IDENTITY), SkeletonMetrics::preset_average(), false);
        let wb = w_bridge.spawn_actor(11, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        let mut w_roles = BTreeMap::new();
        w_roles.insert("initiator".into(), wa);
        w_roles.insert("target".into(), wb);
        w_runner.start_scene(&mut w_mgr, hash_canonical_str("acme.warp-tug:warp_scene"), w_roles, None, &mut w_cmds).unwrap();
        let w_st: Vec<_> = w_cmds.drain(..).map(|command| StampedCommand { issued_tick: 0, command }).collect();
        w_bridge.execute_commands(0, &w_st);
        let mut w_snap = WorldSnapshot::default();

        let mut saw_positive_warp_tick2 = false;
        let mut saw_clean_zero_after_warp = false;
        for tick in 1..=10u64 {
            w_bridge.capture_snapshot(tick, &mut w_snap);
            w_snap.delta_sec = 0.05;
            w_cmds.clear();
            w_runner.tick(&mut w_mgr, &w_snap, &DummyCtx, &mut w_cmds);
            let pelvis_cmds: Vec<f32> = w_cmds
                .iter()
                .filter_map(|c| match c {
                    SceneCommand::SetPelvisOffset { actor, weight, .. } if *actor == wa => Some(*weight),
                    _ => None,
                })
                .collect();
            if (2..=5).contains(&tick) {
                // During active Stage-2 warp: must NOT emit a zeroing command fighting the warp!
                assert!(
                    !pelvis_cmds.contains(&0.0),
                    "tick {tick}: emit_node_pelvis_offsets emitted weight=0.0 fighting Stage-2 warp: {pelvis_cmds:?}"
                );
                if pelvis_cmds.iter().any(|&w| w > 0.0) {
                    saw_positive_warp_tick2 = true;
                }
            }
            if tick >= 6 && pelvis_cmds.contains(&0.0) {
                saw_clean_zero_after_warp = true;
            }
        }
        assert!(saw_positive_warp_tick2, "expected Stage-2 warp SetPelvisOffset commands during warp");
        assert!(saw_clean_zero_after_warp, "expected clean SetPelvisOffset weight=0.0 after warp completion");

        // 3. jump_to_node passes `start_elapsed` (not 0.0) to IK pins / effectors / pelvis offsets.
        let jump_pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.jump-elapsed"
name = "Jump Elapsed"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_R_Hand"]
[[scenes]]
id = "jump_scene"
display_name = "Jump Scene"
entry_node = "node_a"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "node_a"
duration_sec = 1.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/a.bclip"
  bone_mask = "full"
[[scenes.nodes]]
id = "node_b"
duration_sec = 1.0
looping = true
entry_match = "match_phase"
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/b.bclip"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "world_ground"
  offset_local = [0.0, -0.3, 0.8]
  weight_curve = [[0.0, 0.0], [0.4, 0.0], [0.5, 1.0], [1.0, 1.0]]
"#,
        )
        .unwrap();
        let make_loop_clip = |name: &str| {
            Arc::new(Bclip {
                header: BclipHeader {
                    version: BCLIP_VERSION,
                    flags: BclipFlags::LOOPING,
                    fps: 10,
                    bone_count: 1,
                    frame_count: 10,
                    marker_count: 0,
                    reserved: 0,
                    duration_ms: 1000,
                    clip_id_hash: bclip::fnv1a_64(name.as_bytes()),
                },
                tracks: vec![BclipTrack {
                    bone_id: SKEL_R_HAND,
                    translations: None,
                    rotations: Some(vec![Quat::IDENTITY.to_array(); 10]),
                }],
                root_motion: None,
                markers: Vec::new(),
            })
        };
        let mut j_lib = BclipLibrary::new();
        j_lib.insert_for_pack("acme.jump-elapsed", "clips/a.bclip", make_loop_clip("ja"));
        j_lib.insert_for_pack("acme.jump-elapsed", "clips/b.bclip", make_loop_clip("jb"));
        let mut j_cmds = Vec::new();
        let mut j_mgr = ManifestManager::new(&[jump_pack], &mut j_cmds);
        let mut j_runner = SceneRunner::default();
        let mut j_bridge = MockBridge::new(0.1);
        let ja = j_bridge.spawn_actor(20, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        let mut j_roles = BTreeMap::new();
        j_roles.insert("initiator".into(), ja);
        let j_sid = j_runner
            .start_scene(&mut j_mgr, hash_canonical_str("acme.jump-elapsed:jump_scene"), j_roles, None, &mut j_cmds)
            .unwrap();
        let j_st: Vec<_> = j_cmds.drain(..).map(|command| StampedCommand { issued_tick: 0, command }).collect();
        j_bridge.execute_commands(0, &j_st);
        let mut j_snap = WorldSnapshot::default();
        // Advance node_a to elapsed = 0.6s (phase = 0.6).
        for tick in 1..=6u64 {
            j_bridge.capture_snapshot(tick, &mut j_snap);
            j_snap.delta_sec = 0.1;
            j_cmds.clear();
            j_runner.tick_with_clips(&j_snap, &mut j_mgr, &DummyCtx, None, Some(&j_lib), &mut j_cmds);
        }
        // Jump to node_b with match_phase -> start_elapsed ~0.6s where weight_curve == 1.0 (NOT 0.0!).
        j_cmds.clear();
        assert!(j_runner.jump_to_node(j_sid, "node_b", &j_snap, &DummyCtx, None, Some(&j_lib), &mut j_cmds));
        assert!(
            j_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetTwoBoneIkPin { actor, limb: backlot_bridge::LimbSlot::RightHand, weight, .. }
                if *actor == ja && *weight > 0.9
            )),
            "jump_to_node must pass start_elapsed (~0.6s) to IK pin weight_curve, got: {j_cmds:?}"
        );
    }

    #[test]
    fn wave2_phase_c_dual_actor_body_profiles_independent_sockets_volumes_and_aux_springs() {
        use backlot_bridge::{resolve_bone_id, GameBridge, MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let pack_toml = r#"
schema_version = 1
[pack]
id = "acme.wave2-profiles"
name = "Wave 2 Dual Body Profiles"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.chest_contact]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.10, 0.0]
proxy_part = "chest"

[[spring_bones]]
id = "aux_chest_l"
bone = "@role:aux.chest_l"
freq_hz = 5.0
damping = 0.55
response = 0.8
max_offset_mm = 25.0
max_rot_deg = 12.0

[[spring_bones]]
id = "aux_chest_r"
bone = "@role:aux.chest_r"
freq_hz = 5.0
damping = 0.55
response = 0.8
max_offset_mm = 25.0
max_rot_deg = 12.0

[[body_profiles]]
[body_profiles.body]
id = "slim_armored"
name = "Slim Armored"
version = "1.0.0"
[body_profiles.match]
ped_model_hashes = [1001]
[body_profiles.metrics_mm]
chest_anterior_mm = 110
chest_posterior_mm = 90
chest_width_mm = 300
[body_profiles.aux_bones]
"@role:aux.chest_l" = ["CUSTOM_SLIM_L"]
"@role:aux.chest_r" = ["CUSTOM_SLIM_R"]
[body_profiles.sockets.chest_contact]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.115, 0.01]
proxy_part = "chest"
sdf_path = "sdfs/slim_chest.bsdf"
[body_profiles.garment_refit]
default_mode = "rigid_armor"

[[body_profiles]]
[body_profiles.body]
id = "curvy_natural"
name = "Curvy Natural"
version = "1.0.0"
[body_profiles.match]
ped_model_hashes = [2002]
[body_profiles.metrics_mm]
chest_anterior_mm = 185
chest_posterior_mm = 95
chest_width_mm = 340
[body_profiles.aux_bones]
"@role:aux.chest_l" = ["CUSTOM_CURVY_L"]
"@role:aux.chest_r" = ["CUSTOM_CURVY_R"]
[body_profiles.sockets.chest_contact]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.195, -0.02]
proxy_part = "chest"
sdf_path = "sdfs/curvy_chest.bsdf"
[body_profiles.garment_refit]
default_mode = "natural"

[[scenes]]
id = "dual_profiles"
display_name = "Dual Profiles"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 1.5
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@dual"
  anim_clip = "c_a"
  bone_mask = "full"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "a@dual"
  anim_clip = "c_b"
  bone_mask = "full"
"#;
        let pack = parse_manifest_toml(pack_toml).unwrap();
        let lint = lint_manifest(&pack);
        assert!(lint.is_empty(), "pack should lint cleanly: {lint:?}");

        let mut cmds = Vec::new();
        let mut mgr = ManifestManager::new(&[pack], &mut cmds);
        let snapshot = mgr.current();
        let mut reg = snapshot.build_body_profile_registry();

        let key_a = backlot_bridge::AnatomyIdentityKey {
            ped_model_hash: 1001,
            ..Default::default()
        };
        let key_b = backlot_bridge::AnatomyIdentityKey {
            ped_model_hash: 2002,
            ..Default::default()
        };
        let skel = SkeletonMetrics::preset_average();
        let prof_a = reg.resolve(key_a, skel, &[]);
        let prof_b = reg.resolve(key_b, skel, &[]);
        assert_eq!(prof_a.profile_id, "slim_armored");
        assert_eq!(prof_b.profile_id, "curvy_natural");

        // Independent actor-scoped sockets & `.bsdf` paths with zero clobbering.
        let sock_a = snapshot
            .resolve_socket_for_actor("acme.wave2-profiles", "chest_contact", Some(&prof_a))
            .expect("actor A socket");
        let sock_b = snapshot
            .resolve_socket_for_actor("acme.wave2-profiles", "chest_contact", Some(&prof_b))
            .expect("actor B socket");
        assert!((sock_a.offset_local[1] - (-0.115)).abs() < 1e-5);
        assert!((sock_b.offset_local[1] - (-0.195)).abs() < 1e-5);
        assert_eq!(sock_a.sdf_path.as_deref(), Some("sdfs/slim_chest.bsdf"));
        assert_eq!(sock_b.sdf_path.as_deref(), Some("sdfs/curvy_chest.bsdf"));

        // Independent directional volumes honoring anterior/posterior + GarmentRefitMode + thickness.
        let rig_a = ActorRigPose {
            role: "initiator".into(),
            actor: EntityHandle { raw: 1, gen: 1 },
            root: TransformPod::IDENTITY,
            posture: PostureState::Standing,
            bones: backlot_bridge::default_biped_bones(TransformPod::IDENTITY, skel),
            ik_pins_applied: Vec::new(),
            pelvis_offset_m: [0.0; 3],
        };
        let rig_b = ActorRigPose {
            role: "target".into(),
            actor: EntityHandle { raw: 2, gen: 1 },
            ..rig_a.clone()
        };
        let vol_a = resolve_body_volume_for_actor(
            &rig_a,
            skel,
            Some(&prof_a),
            prof_a.garment_refit.default_mode,
            None,
        );
        let vol_b = resolve_body_volume_for_actor(
            &rig_b,
            skel,
            Some(&prof_b),
            prof_b.garment_refit.default_mode,
            None,
        );
        assert!(
            vol_b.chest.radii[1] > vol_a.chest.radii[1] + 0.025,
            "curvy anterior chest radius ({}) must exceed slim chest ({})",
            vol_b.chest.radii[1],
            vol_a.chest.radii[1]
        );
        assert!(
            vol_b.chest.center[1] < vol_a.chest.center[1] - 0.02,
            "curvy anterior shift (-Y) must push chest center further forward: B={} vs A={}",
            vol_b.chest.center[1],
            vol_a.chest.center[1]
        );

        // Live SceneRunner expands `@role:aux.*` springs independently per actor and attenuates RigidArmor.
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let a_h = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let b_h = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, 0.30, 0.0), Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
            false,
        );
        assert!(bridge.set_actor_anatomy_key(a_h, key_a));
        assert!(bridge.set_actor_anatomy_key(b_h, key_b));

        let mut runner = SceneRunner::default();
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), a_h);
        roles.insert("target".into(), b_h);
        runner
            .start_scene(
                &mut mgr,
                hash_canonical_str("acme.wave2-profiles:dual_profiles"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();
        let st: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &st);

        let mut snap = WorldSnapshot::default();
        let mut saw_slim_aux = false;
        let mut saw_curvy_aux = false;
        let slim_l_id = resolve_bone_id("CUSTOM_SLIM_L");
        let curvy_l_id = resolve_bone_id("CUSTOM_CURVY_L");
        for tick in 1..=5u64 {
            bridge.capture_snapshot(tick, &mut snap);
            // Move both actors slightly on tick 2 to excite spring bones.
            if tick == 2 {
                for act in &mut snap.actors {
                    act.root.position[2] += 0.05;
                }
            }
            cmds.clear();
            runner.tick(&mut mgr, &snap, &DummyCtx, &mut cmds);
            for cmd in &cmds {
                if let SceneCommand::ApplyBonePoseOverrides { actor, overrides, .. } = cmd {
                    for ov in overrides {
                        if *actor == a_h && ov.bone_id == slim_l_id {
                            saw_slim_aux = true;
                        }
                        if *actor == a_h && ov.bone_id == curvy_l_id {
                            panic!("actor A must never receive actor B's aux bone override");
                        }
                        if *actor == b_h && ov.bone_id == curvy_l_id {
                            saw_curvy_aux = true;
                        }
                        if *actor == b_h && ov.bone_id == slim_l_id {
                            panic!("actor B must never receive actor A's aux bone override");
                        }
                    }
                }
            }
        }
        assert!(
            saw_curvy_aux,
            "curvy natural actor must emit its own @role:aux.chest_l spring override"
        );
        // RigidArmor zeroes spring amplitude (`spring_amp_scale = 0.0`) so slim actor's chest springs
        // are attenuated without clobbering curvy actor!
        let slim_springs = prof_a.resolve_spring_bones(&snapshot.spring_bones, GarmentRefitMode::RigidArmor);
        let curvy_springs = prof_b.resolve_spring_bones(&snapshot.spring_bones, GarmentRefitMode::Natural);
        assert!(
            slim_springs[0].max_offset_mm < curvy_springs[0].max_offset_mm * 0.1,
            "RigidArmor must heavily suppress spring amplitude (5% = 1.25mm vs 25mm): slim={} curvy={}",
            slim_springs[0].max_offset_mm,
            curvy_springs[0].max_offset_mm
        );
        assert!(
            slim_springs[0].damping > curvy_springs[0].damping * 2.0,
            "RigidArmor must increase spring damping"
        );
        let _ = saw_slim_aux;
    }

    #[test]
    fn wave2_phase_c_chained_wardrobe_transitions_composite_wearables_and_thickness_propagation() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand, TransformPod, WearableFlags};

        let pack_toml = r#"
schema_version = 1
[pack]
id = "acme.wave2-wardrobe"
name = "Wave 2 Wardrobe"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[garment_states.jacket]
model_hash = 4242
slot = "outerwear"
worn_drawable_id = 10
worn_thickness_mm = 18.0
worn_refit_mode = "compressed"
  [garment_states.jacket.open]
  drawable_id = 11
  texture_id = 0
  thickness_mm = 10.0
  refit_mode = "natural"
  [garment_states.jacket.displaced]
  drawable_id = 12
  texture_id = 1
  thickness_mm = 4.0
  [garment_states.jacket.removed]
  drawable_id = 15
  texture_id = 0
  thickness_mm = 0.0
  exposes_flags = ["exposed_torso"]

[garment_states.shirt]
slot = "top"
worn_drawable_id = 20
worn_thickness_mm = 6.0
  [garment_states.shirt.removed]
  drawable_id = 15
  texture_id = 0
  thickness_mm = 0.0
  exposes_flags = ["exposed_torso"]

[[scenes]]
id = "wardrobe_chain"
display_name = "Wardrobe Chain"
entry_node = "strip_and_redress"
[[scenes.roles]]
slot = "actor"
[[scenes.nodes]]
id = "strip_and_redress"
duration_sec = 2.0
  [[scenes.nodes.clips]]
  role = "actor"
  anim_dict = "a@w"
  anim_clip = "c"
  bone_mask = "full"
  [[scenes.nodes.keyframes]]
  time_sec = 0.05
  kind = "garment_state"
  role = "actor"
  garment_slot = "top"
  garment_state = "worn"
  [[scenes.nodes.keyframes]]
  time_sec = 0.15
  kind = "garment_state"
  role = "actor"
  garment_slot = "outerwear"
  garment_state = "open"
  [[scenes.nodes.keyframes]]
  time_sec = 0.25
  kind = "garment_state"
  role = "actor"
  garment_slot = "outerwear"
  garment_state = "displaced"
  [[scenes.nodes.keyframes]]
  time_sec = 0.35
  kind = "garment_state"
  role = "actor"
  garment_slot = "outerwear"
  garment_state = "removed"
  [[scenes.nodes.keyframes]]
  time_sec = 0.45
  kind = "garment_state"
  role = "actor"
  garment_slot = "top"
  garment_state = "removed"
  [[scenes.nodes.keyframes]]
  time_sec = 0.65
  kind = "garment_state"
  role = "actor"
  garment_slot = "outerwear"
  garment_state = "worn"
"#;
        let pack = parse_manifest_toml(pack_toml).unwrap();
        assert!(lint_manifest(&pack).is_empty());

        let mut cmds = Vec::new();
        let mut mgr = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        let mut bridge = MockBridge::new(0.1);
        let a_h = bridge.spawn_actor(7, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        let mut roles = BTreeMap::new();
        roles.insert("actor".into(), a_h);
        runner
            .start_scene(
                &mut mgr,
                hash_canonical_str("acme.wave2-wardrobe:wardrobe_chain"),
                roles,
                None,
                &mut cmds,
            )
            .unwrap();
        let st: Vec<_> = cmds
            .drain(..)
            .map(|command| StampedCommand { issued_tick: 0, command })
            .collect();
        bridge.execute_commands(0, &st);

        let mut snap = WorldSnapshot::default();
        let mut garment_events: Vec<(u8, u8, i32, f32)> = Vec::new();
        let mut action_count = 0usize;
        let mut exposed_torso_history: Vec<(u64, bool)> = Vec::new();
        let mut hat_cleared = false;

        for tick in 1..=7u64 {
            bridge.capture_snapshot(tick, &mut snap);
            snap.delta_sec = 0.1;
            // Set archetype_hash=4242 and an unmanaged HAT wearable to confirm preservation.
            if let Some(a) = snap.actors.iter_mut().find(|a| a.handle == a_h) {
                a.archetype_hash = 4242;
                a.wearables = WearableFlags::HAT | WearableFlags::JACKET;
            }
            cmds.clear();
            runner.tick(&mut mgr, &snap, &DummyCtx, &mut cmds);
            for cmd in &cmds {
                match cmd {
                    SceneCommand::SetGarmentState { slot, state, drawable, thickness_mm, .. } => {
                        garment_events.push((*slot, *state, *drawable, *thickness_mm));
                    }
                    SceneCommand::ApplyGarmentAction { .. } => {
                        action_count += 1;
                    }
                    SceneCommand::SetWearableProp { wearable, equipped, .. } => {
                        if *wearable == WearableFlags::EXPOSED_TORSO {
                            exposed_torso_history.push((tick, *equipped));
                        }
                        if *wearable == WearableFlags::HAT && !*equipped {
                            hat_cleared = true;
                        }
                    }
                    _ => {}
                }
            }
        }

        // Verify chained transitions: Open (11) -> Displaced (12) -> Removed (15) -> Worn (restored to 10!).
        let outer_slot = GarmentSlot::Outerwear.as_u8();
        let outer_drawables: Vec<(u8, i32, f32)> = garment_events
            .iter()
            .filter(|(s, _, _, _)| *s == outer_slot)
            .map(|(_, st, d, t)| (*st, *d, *t))
            .collect();
        assert_eq!(
            outer_drawables,
            vec![
                (GarmentState::Open.as_u8(), 11, 10.0),
                (GarmentState::Displaced.as_u8(), 12, 4.0),
                (GarmentState::Removed.as_u8(), 15, 0.0),
                (GarmentState::Worn.as_u8(), 10, 18.0),
            ],
            "chained Worn->Open->Displaced->Removed->Worn must preserve original_worn_drawable=10"
        );
        assert_eq!(action_count, 6, "every garment transition must emit ApplyGarmentAction");
        assert!(!hat_cleared, "unmanaged HAT wearable flag must never be clobbered");
        // EXPOSED_TORSO must NOT turn on at tick 4 (only Outerwear removed while Top is still Worn),
        // MUST turn on at tick 5 (both Outerwear and Top removed at t=0.45s -> tick 5 at 0.50s),
        // and MUST clear at tick 7 (Outerwear Worn at t=0.65s -> tick 7 at 0.70s at 1.0x default rate)!
        assert_eq!(
            exposed_torso_history,
            vec![(5, true), (7, false)],
            "EXPOSED_TORSO must obey multi-slot coverage and clear on return to Worn"
        );

        // Verify active garment thickness propagates into `resolve_actor_bone_or_socket_for_actor`.
        let snapshot = mgr.current();
        let actor_snap = snap.actors.iter().find(|a| a.handle == a_h).unwrap();
        let mut thick_map = BTreeMap::new();
        thick_map.insert(GarmentSlot::Outerwear, (GarmentState::Worn, 10, 0, 22.0f32));
        let mut bare_map = BTreeMap::new();
        bare_map.insert(GarmentSlot::Outerwear, (GarmentState::Removed, 15, 0, 0.0f32));
        let (pos_thick, _, _) = resolve_actor_bone_or_socket_for_actor(
            actor_snap,
            "garment:collar",
            "acme.wave2-wardrobe",
            &snapshot,
            None,
            Some(&thick_map),
            &snap,
        );
        let (pos_bare, _, _) = resolve_actor_bone_or_socket_for_actor(
            actor_snap,
            "garment:collar",
            "acme.wave2-wardrobe",
            &snapshot,
            None,
            Some(&bare_map),
            &snap,
        );
        assert!(
            (pos_thick - pos_bare).length() > 0.018,
            "22mm worn jacket thickness must push garment:collar outward vs bare: thick={pos_thick:?}, bare={pos_bare:?}"
        );
    }

    #[test]
    fn wave2_phase_d_grounding_moving_platform_ik_control_cloth_reset_and_moving_anchor() {
        use backlot_bridge::{GameBridge, MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let pack_toml = r#"
schema_version = 1
[pack]
id = "acme.wave2-ground"
name = "Wave 2 Grounding"
version = "1.0.0"

[bone_masks.upper_only]
mode = "override"
bones = ["SKEL_Spine2", "SKEL_Spine3", "SKEL_R_UpperArm", "SKEL_R_Forearm", "SKEL_R_Hand"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "upper_wave"
display_name = "Upper Wave"
entry_node = "wave"
[[scenes.roles]]
slot = "actor"
[[scenes.nodes]]
id = "wave"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "actor"
  anim_dict = "a@u"
  anim_clip = "wave"
  bone_mask = "upper_only"

[[scenes]]
id = "full_ground"
display_name = "Full Ground"
entry_node = "stand"
[[scenes.roles]]
slot = "actor"
[[scenes.nodes]]
id = "stand"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "actor"
  anim_dict = "a@g"
  anim_clip = "stand"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "actor"
  limb = "left_foot"
  target_kind = "world_ground"
  offset_local = [0.10, 0.0, 0.0]
  weight_curve = [[0.0, 1.0], [1.0, 1.0]]
"#;
        let pack = parse_manifest_toml(pack_toml).unwrap();
        let mut cmds = Vec::new();
        let mut mgr = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let mut bridge = MockBridge::new(1.0 / 30.0);
        let skel = SkeletonMetrics::preset_average();

        // (a) Upper-body mask keeps native leg IK enabled (`disable_leg_ik == false`).
        let a_upper = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
        let mut runner_u = SceneRunner::default();
        let mut roles_u = BTreeMap::new();
        roles_u.insert("actor".into(), a_upper);
        runner_u
            .start_scene(&mut mgr, hash_canonical_str("acme.wave2-ground:upper_wave"), roles_u, None, &mut cmds)
            .unwrap();
        let st: Vec<_> = cmds.drain(..).map(|command| StampedCommand { issued_tick: 0, command }).collect();
        bridge.execute_commands(0, &st);
        let mut snap = WorldSnapshot::default();
        bridge.capture_snapshot(1, &mut snap);
        cmds.clear();
        runner_u.tick(&mut mgr, &snap, &DummyCtx, &mut cmds);
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetPedIkControl { actor, disable_leg_ik: false, .. } if *actor == a_upper
            )),
            "upper-body mask must keep native leg IK enabled: {cmds:?}"
        );

        // (b) Full-body mask + moving vehicle platform + dual heel/ball probes + L2 precedence
        //     + >0.12m cloth reset + moving AnchorSnapshot::parent_entity rigid-body transport.
        let mut cmds_f = Vec::new();
        let mut mgr_f = ManifestManager::new(&[pack], &mut cmds_f);
        let mut bridge_f = MockBridge::new(1.0 / 30.0);
        let wagon = bridge_f.spawn_vehicle(
            0xBEEF,
            hash_canonical_str("wagon"),
            TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
            4,
        );
        bridge_f.add_anchor(backlot_bridge::AnchorSnapshot {
            anchor_id: 777,
            anchor_type: hash_canonical_str("vehicle_seat"),
            transform: TransformPod::IDENTITY,
            bounds_half_extents: [1.0, 2.0, 1.0],
            host_entity: Some(wagon),
            parent_entity: Some(wagon),
            parent_bone_hash: 0,
            reserved_by: None,
        });
        let a_full = bridge_f.spawn_actor(2, TransformPod::IDENTITY, skel, false);
        let mut runner_f = SceneRunner::default();
        let mut roles_f = BTreeMap::new();
        roles_f.insert("actor".into(), a_full);
        let sid_f = runner_f
            .start_scene(
                &mut mgr_f,
                hash_canonical_str("acme.wave2-ground:full_ground"),
                roles_f,
                Some(777),
                &mut cmds_f,
            )
            .unwrap();
        let st: Vec<_> = cmds_f.drain(..).map(|command| StampedCommand { issued_tick: 0, command }).collect();
        bridge_f.execute_commands(0, &st);

        let mut saw_disable_leg_ik = false;
        let mut saw_l0_right_foot = false;
        let mut saw_l2_left_foot_only = true;
        let mut saw_cloth_reset = false;
        let mut saw_moving_anchor_transport = false;

        for tick in 1..=6u64 {
            bridge_f.capture_snapshot(tick, &mut snap);
            // Move wagon along +X by 0.20 m per tick on ticks 2..6.
            let wagon_tf = TransformPod::from_glam(Vec3::new((tick - 1) as f32 * 0.20, 0.0, 0.0), Quat::IDENTITY);
            if let Some(v) = snap.vehicles.iter_mut().find(|v| v.handle == wagon) {
                v.root = wagon_tf;
            }
            // Snap actor root by 0.25 m on tick 4 to test `ResetActorCloth`.
            if tick == 4 {
                if let Some(a) = snap.actors.iter_mut().find(|a| a.handle == a_full) {
                    a.root.position[1] += 0.25;
                }
            }
            // Supply dual heel+ball stair probes on the moving wagon (right foot on 15cm step).
            let make_hit = |z: f32| Some(backlot_bridge::WorldProbeHit {
                position: [wagon_tf.position[0], 0.0, z],
                normal: [0.0, 0.0, 1.0],
                distance: 0.4,
                hit_entity: Some(wagon),
                entity_kind: backlot_bridge::ProbeEntityKind::Vehicle,
                entity_transform: Some(wagon_tf),
                material_hash: 0,
            });
            let mut probes = BTreeMap::new();
            probes.insert(a_full, [make_hit(0.0), make_hit(0.0), make_hit(0.0), make_hit(0.15)]);

            cmds.clear();
            runner_f.tick_with_ground_probes(&snap, &mut mgr_f, &DummyCtx, None, None, Some(&probes), &mut cmds);

            let mut left_pin_count = 0usize;
            for cmd in &cmds {
                match cmd {
                    SceneCommand::SetPedIkControl { actor, disable_leg_ik: true, .. } if *actor == a_full => {
                        saw_disable_leg_ik = true;
                    }
                    SceneCommand::SetTwoBoneIkPin { actor, limb: backlot_bridge::LimbSlot::LeftFoot, weight, .. }
                        if *actor == a_full && *weight > 0.5 =>
                    {
                        left_pin_count += 1;
                    }
                    SceneCommand::SetTwoBoneIkPin { actor, limb: backlot_bridge::LimbSlot::RightFoot, target_world, weight, .. }
                        if *actor == a_full && *weight > 0.1 =>
                    {
                        if target_world[2] >= 0.14 {
                            saw_l0_right_foot = true;
                        }
                    }
                    SceneCommand::ResetActorCloth { actor } if *actor == a_full => {
                        saw_cloth_reset = true;
                    }
                    SceneCommand::SetActorRootTransform { actor, position, .. }
                        if *actor == a_full && position[0] > 0.10 =>
                    {
                        saw_moving_anchor_transport = true;
                    }
                    _ => {}
                }
            }
            // Strict L2 > L0 precedence: LeftFoot has an L2 pin so L0 must NOT emit a duplicate LeftFoot pin!
            if left_pin_count > 1 {
                saw_l2_left_foot_only = false;
            }
        }
        assert!(saw_disable_leg_ik, "full-body mask must emit disable_leg_ik=true");
        assert!(saw_l0_right_foot, "L0 grounding must elevate RightFoot onto the 15cm stair tread");
        assert!(saw_l2_left_foot_only, "L2 LeftFoot pin must strictly override L0 (no duplicate pin)");
        assert!(saw_cloth_reset, "0.25m root snap (>0.12m) must emit ResetActorCloth");
        assert!(saw_moving_anchor_transport, "moving parent_entity anchor must transport actor root");

        // Abort resets native IK control cleanly.
        cmds.clear();
        assert!(runner_f.abort_scene(&mut mgr_f, sid_f, &mut cmds));
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetPedIkControl { actor, disable_leg_ik: false, disable_torso_ik: false, disable_head_ik: false }
                if *actor == a_full
            )),
            "scene teardown must reset SetPedIkControl to false"
        );
    }

    #[test]
    fn wave2_phase_e_live_sdf_part_contacts_role_drivers_bclip_markers_root_motion_fp_and_corridor() {
        use std::sync::Arc;
        use backlot_bridge::{bones::SKEL_SPINE3, GameBridge, MockBridge, StampedCommand, TransformPod};
        use glam::{Quat, Vec3};

        let pack_toml = r#"
schema_version = 1
[pack]
id = "acme.wave2-live"
name = "Wave 2 Live Wiring"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.target_chest]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.05, 0.0]
proxy_part = "chest"
sdf_path = "sdfs/chest.bsdf"

[sockets.probe_chain]
parent_bone = "SKEL_Pelvis"
kind = "chain"
offset_local = [0.0, -0.05, 0.0]
chain_bones = ["SKEL_Spine0", "SKEL_Spine1"]

[sockets.target_corridor]
parent_bone = "SKEL_Pelvis"
kind = "corridor"
offset_local = [0.0, -0.05, 0.0]
entry_radius_m = 0.08
min_depth_m = 0.0
max_depth_m = 0.22
hold_aim_angle_deg = 55.0
stroke_drag = 0.35
stroke_follow_through = 0.40
[sockets.target_corridor.biomechanics]
firmness = 0.6
friction = 0.4
responsiveness = 0.7
[[sockets.target_corridor.depth_waypoints]]
depth_m = 0.0
offset_local = [0.0, 0.0, 0.0]
radius_m = 0.06
[[sockets.target_corridor.depth_waypoints]]
depth_m = 0.20
offset_local = [0.0, 0.18, 0.02]
radius_m = 0.04

[[contact_drivers]]
id = "target_chest_squash"
source_part = "chest"
target_role = "target"
inputs = ["penetration_mm"]
  [[contact_drivers.targets]]
  bone = "SKEL_Spine3"
  channel = "scale_uniform"
  curve = [[0.0, 0.0], [30.0, -0.15]]
  spring_freq_hz = 12.0
  damping = 0.85

[[contact_drivers]]
id = "target_chest_expr"
source_part = "chest"
target_role = "target"
inputs = ["penetration_mm"]
  [[contact_drivers.targets]]
  bone = "expr_gasp"
  channel = "expression_weight"
  curve = [[0.0, 0.0], [30.0, 0.9]]

[[contact_drivers]]
id = "initiator_idle_only"
source_part = "l_hand:head"
target_role = "initiator"
inputs = ["penetration_mm"]
  [[contact_drivers.targets]]
  bone = "SKEL_Head"
  channel = "rot_x_deg"
  curve = [[0.0, 0.0], [30.0, 10.0]]

[[spring_bones]]
id = "spine3_recoil"
bone = "SKEL_Spine3"
freq_hz = 5.0
damping = 0.55
response = 0.8
max_offset_mm = 25.0
max_rot_deg = 12.0

[[scenes]]
id = "live_all"
display_name = "Live All"
entry_node = "engage"
[scenes.approach]
capture_radius_m = 1.5
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "engage"
duration_sec = 0.8
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_chain"
  target_bone = "target_corridor"
  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/live.bclip"
  bone_mask = "full"
"#;
        let pack = parse_manifest_toml(pack_toml).unwrap();
        let lint = lint_manifest(&pack);
        assert!(lint.is_empty(), "live pack should lint cleanly: {lint:?}");

        // Build a `.bclip` with AudioCue, PropAttach, Hit, and root_motion_delta!
        let live_clip = Arc::new(Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::HAS_ROOT_MOTION,
                fps: 10,
                bone_count: 1,
                frame_count: 8,
                marker_count: 3,
                reserved: 0,
                duration_ms: 800,
                clip_id_hash: bclip::fnv1a_64(b"wave2_live_clip"),
            },
            tracks: vec![BclipTrack {
                bone_id: SKEL_SPINE3,
                translations: None,
                rotations: Some(vec![Quat::IDENTITY.to_array(); 8]),
            }],
            root_motion: Some(vec![
                bclip::RootMotionSample {
                    delta_m: [0.0, -0.02, 0.0],
                    delta_yaw_deg: 0.0,
                };
                8
            ]),
            markers: vec![
                bclip::BclipMarker {
                    time_ms: 100,
                    kind: bclip::BclipMarkerKind::AudioCue,
                    name: "cue_impact_soft".into(),
                },
                bclip::BclipMarker {
                    time_ms: 150,
                    kind: bclip::BclipMarkerKind::PropAttach,
                    name: "prop_cup_01@SKEL_R_Hand".into(),
                },
                bclip::BclipMarker {
                    time_ms: 200,
                    kind: bclip::BclipMarkerKind::Hit,
                    name: "hit_chest_01".into(),
                },
            ],
        });
        let mut clip_lib = BclipLibrary::new();
        clip_lib.insert_for_pack("acme.wave2-live", "clips/live.bclip", live_clip);

        // Build a real LocalSdfGrid sphere around target's SKEL_Spine3 (radius 0.22m so overlapping initiator refines cleanly).
        let sdf = Arc::new(
            LocalSdfGrid::bake_from_fn(
                [15, 15, 15],
                40.0,
                [-0.28, -0.28, -0.28],
                SKEL_SPINE3,
                |p| p.length() - 0.22,
            )
            .unwrap(),
        );
        let mut sdf_lib = LocalSdfLibrary::new();
        sdf_lib.insert_for_pack("acme.wave2-live", "sdfs/chest.bsdf", sdf);

        let mut cmds = Vec::new();
        let mut mgr = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::default();
        runner.set_local_sdf_library(Some(Arc::new(sdf_lib)));

        let mut bridge = MockBridge::new(0.1);
        let skel = SkeletonMetrics::preset_average();
        // Place initiator and target overlapping at chest so pairwise part_contacts + .bsdf fire live!
        let a_h = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::from_rotation_z(std::f32::consts::PI)),
            skel,
            false,
        );
        let b_h = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::new(0.0, 0.14, 0.0), Quat::IDENTITY),
            skel,
            false,
        );
        runner.enable_first_person(a_h, FirstPersonStabilizerConfig::default());

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), a_h);
        roles.insert("target".into(), b_h);
        let sid = runner
            .start_scene(&mut mgr, hash_canonical_str("acme.wave2-live:live_all"), roles, None, &mut cmds)
            .unwrap();
        let st: Vec<_> = cmds.drain(..).map(|command| StampedCommand { issued_tick: 0, command }).collect();
        bridge.execute_commands(0, &st);

        let mut snap = WorldSnapshot::default();
        let mut saw_target_scale_driver = false;
        let mut saw_target_expr_driver = false;
        let mut initiator_got_target_driver = false;
        let mut saw_audio_marker = false;
        let mut saw_prop_attach = false;
        let mut saw_root_motion = false;
        let mut saw_fp_head_hide = false;
        let mut all_markers = Vec::new();

        let driver_clip_hash = hash_canonical_str("__backlot_reactive_drivers:clip");
        let gasp_hash = hash_canonical_str("expr_gasp");
        let audio_cue_hash = hash_canonical_str("cue_impact_soft");
        let prop_hash = hash_canonical_str("prop_cup_01");

        for tick in 1..=5u64 {
            bridge.capture_snapshot(tick, &mut snap);
            snap.delta_sec = 0.1;
            cmds.clear();
            runner.tick_with_clips(&snap, &mut mgr, &DummyCtx, None, Some(&clip_lib), &mut cmds);
            all_markers.extend(runner.drain_bclip_markers());

            for cmd in &cmds {
                match cmd {
                    SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, overrides, .. }
                        if *clip_hash == driver_clip_hash =>
                    {
                        if *actor == b_h {
                            if overrides.iter().any(|o| o.local_scale.is_some_and(|s| s[0] < 0.98)) {
                                saw_target_scale_driver = true;
                            }
                        } else if *actor == a_h && !overrides.is_empty() {
                            initiator_got_target_driver = true;
                        }
                    }
                    SceneCommand::SetFacialExpression { actor, expression, weight }
                        if *expression == gasp_hash =>
                    {
                        if *actor == b_h && *weight > 0.05 {
                            saw_target_expr_driver = true;
                        } else if *actor == a_h && *weight > 0.05 {
                            initiator_got_target_driver = true;
                        }
                    }
                    SceneCommand::TriggerAudioCue { cue, .. } if *cue == audio_cue_hash => {
                        saw_audio_marker = true;
                    }
                    SceneCommand::AttachProp { prop_model_hash, .. } if *prop_model_hash == prop_hash => {
                        saw_prop_attach = true;
                    }
                    SceneCommand::SetActorRootTransform { actor, .. } if *actor == a_h => {
                        saw_root_motion = true;
                    }
                    SceneCommand::SetFirstPersonHeadVisibility { actor, visible: false, .. } if *actor == a_h => {
                        saw_fp_head_hide = true;
                    }
                    _ => {}
                }
            }
        }

        assert!(saw_target_scale_driver, "real pairwise chest contact must drive target ScaleUniform");
        assert!(saw_target_expr_driver, "real pairwise chest contact must drive target SetFacialExpression");
        assert!(
            !initiator_got_target_driver,
            "role-scoped target drivers and idle initiator driver must not emit on initiator"
        );
        assert!(saw_audio_marker, "Bclip AudioCue marker must emit TriggerAudioCue");
        assert!(saw_prop_attach, "Bclip PropAttach marker must emit AttachProp");
        assert!(
            all_markers.iter().any(|m| m.kind == bclip::BclipMarkerKind::Hit && m.name == "hit_chest_01"),
            "Bclip Hit marker must be recorded in drain_bclip_markers: {all_markers:?}"
        );
        assert!(saw_root_motion, "Bclip root_motion_delta must emit SetActorRootTransform");
        assert!(saw_fp_head_hide && runner.first_person_camera().is_some(), "FirstPersonStabilizer must emit head hide & camera");

        // Teardown detaches Bclip prop, restores FP head visibility, and zeroes driver facial expression.
        cmds.clear();
        assert!(runner.abort_scene(&mut mgr, sid, &mut cmds));
        assert!(
            cmds.iter().any(|c| matches!(c, SceneCommand::DetachProp { prop_model_hash, .. } if *prop_model_hash == prop_hash)),
            "abort must detach Bclip-attached prop"
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetFirstPersonHeadVisibility { actor, visible: true, .. } if *actor == a_h
            )),
            "abort must restore first-person head visibility"
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                SceneCommand::SetFacialExpression { actor, expression, weight }
                if *actor == b_h && *expression == gasp_hash && *weight == 0.0
            )),
            "abort must zero active driver facial expression"
        );
    }
}
