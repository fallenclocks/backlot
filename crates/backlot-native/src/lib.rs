//! Isolated RAGE 8/9 FFI backend (strictly bound to the host RAGE script fiber).
//! All Windows-specific hooking lives behind `#[cfg(target_os = "windows")]`.

pub mod basis;
pub mod bone_map;
pub mod cr_skeleton;
pub mod cr_skeleton_hook;
pub mod detour;
pub mod direct_fiber;
pub mod dumpers;
pub mod dx12_overlay;
pub mod facial_map;
pub mod frame_capture;
pub mod graphics_hook;
pub mod intercept;
pub mod native_invoker;
pub mod overlay_tessellator;
mod pose_capture;
pub mod ragdoll_bounds;
pub mod rdr2_natives;
mod test_actor;
mod body_slots;
use backlot_bridge::bridge::{BodyBinding, BodySlotCommand, BodySlotError, BodySlotStatus, StreamedTextureStatus};
use backlot_bridge::bridge::{BenchStageAnchor, TestActorCommand, TestActorStatus};
pub mod safety_gate;
pub mod scripthook_rdr2;
pub mod seh;
pub mod shim_host;
pub mod tier2_deform;
pub mod triple_buffer;
pub mod vulkan_overlay;
pub mod world_perception;

pub use basis::{
    backlot_heading_rad_to_rage_deg, backlot_to_rage_transform,
    canonical_bone_frame_to_engine_local_rot, canonical_prop_attach_to_engine_local,
    canonical_socket_pose_in_parent, canonical_xyz_deg_to_quat, engine_prop_attach_to_world,
    euler_xyz_deg_to_rage_yxz_deg, ground_root_to_rage_entity_coords, quat_to_canonical_xyz_deg,
    quat_to_rage_yxz_deg, rage_entity_coords_to_ground_root, rage_heading_deg_to_backlot_rad,
    rage_to_backlot_transform, rage_yxz_deg_to_euler_xyz_deg, rage_yxz_deg_to_quat,
    retarget_prop_offset_between_hand_and_socket,
};
pub use bone_map::{
    classify_aux_semantic_role, classify_facial_semantic_role, rdr2_convert_bone_name_to_id,
    BoneIdMap, CanonicalBoneId, EngineBoneId, SkeletonBoneIndex, RDR2_RAGE8_EXTENDED_PAIRS,
    RDR2_RAGE8_EXTENDED_PAIR_COUNT,
};
pub use cr_skeleton::{
    apply_live_axial_effectors, apply_live_pelvis_offset, apply_live_pelvis_offset_and_ik,
    apply_live_six_dof_effectors, apply_live_two_bone_ik_pins,
    apply_resolved_pose_layers_to_cr_frame_buffer, apply_resolved_pose_layers_to_transform_v,
    apply_resolved_pose_layers_to_transform_v_with_skip_mask, canonical_quat_to_rage_obj_delta,
    canonical_quat_to_rest_obj_delta, canonical_vec_to_rage_obj_delta,
    canonical_vec_to_rest_obj_delta, compute_live_rest_object_positions,
    compute_live_rest_object_rotations, compute_live_tpose_retarget_frames,
    default_soft_tissue_helper_bone_ids, derive_skeleton_metrics_from_cr_skeleton,
    detect_canon_to_rest_obj_rot, is_post_facial_or_helper_bone, rebuild_object_matrices,
    reconcile_root_motion_with_entity_matrix, resolve_arm_torso_self_collision,
    retarget_local_rotation, retarget_local_rotation_with_align, retarget_local_translation,
    retarget_local_translation_with_align, should_preserve_physics_bone,
    should_preserve_physics_bone_with_prefixes, world_to_entity_object, ClothColliderCapsule,
    CrActorSkeletonOverride, CrBoneMatrix3x4, CrFrameInjectionResult, CrFrameLayoutSpec,
    CrSkeletonFrame, CrSkeletonHookContract, CrSkeletonPassOrder, CrSkeletonPoseView,
    CrSkeletonSnapshotGuard, CrSkeletonWriteBatch, CrSkeletonWriteQueue, EuphoriaHandoffPayload,
    LiveAxialEffector, LiveIkPelvisSnapshot, LiveRestBone, LiveSixDofEffector, LiveTwoBoneIkPin,
    PoseLayerMode, PoseRetargetMode,
    RageMat34V, RageTransformV, ResolvedBoneWrite, ResolvedPoseLayer, ResolvedRetargetLimbTarget,
    SelfCollisionArmIndices, SkeletonLayoutSpec, SkeletonTransformFormat,
    Stage2SkeletonApplyResult,
    CR_FRAME_SENTINEL_RESERVE_BYTES, CR_FRAME_TRACK_BONE_ROTATION, CR_FRAME_TRACK_BONE_SCALE,
    CR_FRAME_TRACK_BONE_TRANSLATION, CR_FRAME_TRACK_MOVER_ROTATION,
    CR_FRAME_TRACK_MOVER_TRANSLATION, DEFAULT_CANON_TO_REST_OBJ_ROT,
    DEFAULT_PHYSICS_BONE_PREFIXES, MAX_PRE_IK_BONES, MAX_PRE_IK_SLOTS,
    MAX_SAFE_BONE_TRANSLATION_DELTA_M, SIX_DOF_DEFAULT_MAX_WRIST_DEVIATION_DEG,
    SIX_DOF_DEFAULT_MIN_ELBOW_INTERIOR_DEG, SIX_DOF_MAX_CLAVICLE_SWING_DEG,
    SIX_DOF_MAX_SPINE_SWING_DEG,
};
pub use cr_skeleton_hook::{
    cr_skeleton_hook_stats, discover_cr_frame_symbols_from_pe,
    discover_cr_skeleton_symbols_from_pe, discover_live_cr_frame_symbols,
    discover_live_cr_skeleton_symbols, read_cr_frame_census, read_live_entity_skeleton,
    sample_live_world_bones_fast, set_cr_frame_census_watch, set_cr_skeleton_has_active_overrides,
    set_cr_skeleton_hook_write_enabled, CrSkeletonHookStats, CrSkeletonUpdateDetour,
    DiscoveredCrFrameSymbols, DiscoveredCrSkeletonSymbols, LiveEntitySkeletonSnapshot,
    RawCrFrameDofCensus, RDR2_CRMT_MOTION_TREE_POSE_TASK_SIG, RDR2_CRMT_NODE_EXPRESSIONS_TASK_SIG,
    RDR2_CRMT_NODE_EXPRESSION_TASK_SIG, RDR2_CR_FRAME_FAST_POSE_SIG, RDR2_CR_SKELETON_UPDATE_SIG,
};
pub use ragdoll_bounds::{
    calibrate_skeleton_metrics_from_capsules, read_live_ragdoll_capsules, RagdollBoundsLayoutSpec,
    RagdollCapsule,
};
pub use detour::{
    analyze_x64_prologue, build_abs_jmp_detour, build_chainable_detour, disassemble_x64_slice,
    encode_abs_jmp,
    DecodedInsn, DetourError, DetourPatch, DisasmLine, X64_ABS_JMP_LEN,
};
pub use direct_fiber::{discover_live_direct_natives, DirectScriptFiberDetour};
pub use dumpers::{
    validate_rig_dump_against_biped_v1, validate_rig_dump_with_map, write_anim_dict_dump,
    write_native_table_dump, write_skeleton_rig_dump, AnimDictDumpEntry, AnimDictTableDump,
    NativeDumpEntry, NativeTableDump, SkeletonBoneDump, SkeletonRigDump,
};
pub use intercept::{
    AnimStringRegistry, EventInterceptionDecision, EventInterceptionPipeline,
    EventInterceptionRule, EventInterceptionStats, EventSource, InterceptedGameEvent,
    RuntimeSnifferLog, SniffedDatabindingEntry, SniffedEventEntry, SniffedUiAppTransition,
    DEFAULT_SNIFFER_RING_CAP,
};
pub use frame_capture::{
    encode_rgb24_png, frame_capture_status, is_frame_capture_active, start_frame_capture,
    stop_frame_capture,
};
pub use dx12_overlay::{
    global_overlay_queue, poll_xinput_gamepad_to_queue, project_world_to_screen,
    push_world_axes_3d, push_world_box_3d, push_world_line_3d, rasterize_draw_list_rgba,
    unproject_screen_to_plane_z, CameraProjection, OverlayColor, OverlayCommand, OverlayDrawList,
    OverlayFrameQueue, OverlayKeyEvent, OverlayPointerEvent, OverlayPointerKind, VK_GAMEPAD_A,
    VK_GAMEPAD_B, VK_GAMEPAD_DPAD_DOWN, VK_GAMEPAD_DPAD_LEFT, VK_GAMEPAD_DPAD_RIGHT,
    VK_GAMEPAD_DPAD_UP, VK_GAMEPAD_LEFT_SHOULDER, VK_GAMEPAD_RIGHT_SHOULDER, VK_GAMEPAD_X,
    VK_GAMEPAD_Y,
};

/// Ensure Windows Winsock (`ws2_32`) is initialized (`WSAStartup(2.2)`).
///
/// Host games (e.g. RDR2 / Social Club) can cycle `WSACleanup` during early startup; calling this
/// bumps the process-wide Winsock refcount so Studio IPC stays alive across startup.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn ensure_winsock_initialized() {
    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAStartup(w_version_requested: u16, lp_wsa_data: *mut [u8; 512]) -> i32;
    }
    let mut wsa_buf = [0u8; 512];
    // SAFETY: `wsa_buf` is 512 bytes (>= sizeof(WSADATA) = 408 on x86_64 Windows) and properly
    // aligned for byte writes; `WSAStartup(0x0202, ...)` increments Winsock's process refcount.
    unsafe {
        let _ = WSAStartup(0x0202, &mut wsa_buf);
    }
}

/// No-op on non-Windows targets.
#[cfg(not(windows))]
pub fn ensure_winsock_initialized() {}
pub use graphics_hook::{
    active_render_backend, active_render_backend_name, probe_loaded_graphics_apis,
    resolve_hook_plan, set_active_render_backend, try_install_graphics_hooks,
    uninstall_graphics_hooks, ActiveRenderBackend, Dx12HookState, GraphicsApiProbe,
    GraphicsHookPlan, GraphicsHookSummary, RenderBackendPreference,
};
pub use overlay_tessellator::{
    build_font_atlas_rgba8, glyph_bitmap_8x8, tessellate_draw_list, OverlayVertex,
    TessellatedOverlay, FONT_ATLAS_H, FONT_ATLAS_W, MAX_OVERLAY_INDICES, MAX_OVERLAY_VERTICES,
};
pub use native_invoker::{
    extract_canonical_native_handlers_from_pe, LiveNativeHandlerTable, NativeHandlerFn,
    NativeHandlerTable, NativeStringArena, SafeNativeHandler, ScrNativeCallContext, ScrVector3,
    ScriptFiberToken, DEFAULT_STRING_ARENA_CHUNK_BYTES, MAX_NATIVE_ARGS, MAX_NATIVE_RESULTS,
};
pub use rdr2_natives::joaat;
pub use scripthook_rdr2::ScriptHookRdr2Exports;
pub use seh::{is_seh_guard_active_on_current_thread, seh_probe_read_u64, try_seh, SehFault};
pub use tier2_deform::{
    apply_tier2_deform_cpu_fallback, global_custom_mesh_queue, global_deform_queue,
    should_draw_post_present_actor, validate_dxil_blob, validate_spirv_blob,
    ActorDeformDispatchItem, ActorDeformVelocityDispatchItem, CustomMeshActorDraw,
    CustomMeshFramePacket, CustomMeshQueue, DeformDispatchPlan, DxilBlobInfo,
    GBufferDeformDecision, NativeDeformDispatchParams, NativeDeformFieldPod,
    NativeDeformVelocityDispatchParams, NativeDeformVelocityPod, NativeDeformVertexPod,
    NativeGBufferDeformCache, PostPresentMeshPolicy, RageRenderPassKind, RageSkinningHookContract,
    ShaderBlobError, SkinningBufferCandidate, SpirvBlobInfo, Tier2ActorBinding,
    Tier2BudgetTelemetry, Tier2DeformQueue, Tier2DeformSnapshot, Tier2GraphicsBackend,
    TransientVbSlotState, CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE, DEFAULT_MAX_DISPLACEMENT_M,
    DEFAULT_NORMAL_EPS_M, DEFORM_THREADGROUP_SIZE, DXIL_CONTAINER_MAGIC, MAX_TIER2_ACTORS,
    MAX_TIER2_PRIMITIVES_PER_ACTOR, MAX_TIER2_TOTAL_PRIMITIVES,
    NATIVE_DEFORM_DISPATCH_PARAMS_BYTES, NATIVE_DEFORM_FIELD_POD_BYTES,
    NATIVE_DEFORM_VELOCITY_DISPATCH_PARAMS_BYTES, NATIVE_DEFORM_VELOCITY_POD_BYTES,
    NATIVE_DEFORM_VERTEX_POD_BYTES, SPIRV_MAGIC_LE, SPIRV_MAGIC_U32, TARGET_GPU_BUDGET_US,
    TIER2_DEFORM_DXIL_BYTES, TIER2_DEFORM_SPIRV_BYTES, TIER2_DEFORM_VELOCITY_DXIL_BYTES,
    TIER2_DEFORM_VELOCITY_SPIRV_BYTES,
};
pub use triple_buffer::{SpmcReadGuard, SpmcSlotLease, SpmcSnapshotRing, TripleBuffer};
pub use vulkan_overlay::{
    is_vulkan_dll_loaded_in_process, probe_vulkan_dll_availability, spirv_bytes_to_words,
    try_install_vulkan_present_hook, try_install_vulkan_present_hook_with_load,
    uninstall_vulkan_present_hook, validate_spirv_header, vulkan_overlay_stats, SpirvHeaderInfo,
    VulkanDllAvailability, VulkanHookStatus, VulkanOverlayCommandPlan, VulkanOverlayDrawPacket,
    VulkanOverlayPushConstants, VulkanOverlayStats, VulkanOverlayViewportRect,
    VulkanSwapchainCapture, MAX_CAPTURED_SWAPCHAIN_IMAGES, PUSH_FLAG_FLIP_Y,
    PUSH_FLAG_INPUT_IS_PIXELS, SPIRV_MAGIC, VULKAN_OVERLAY_PS_SPV, VULKAN_OVERLAY_VS_SPV,
};

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, RwLock},
    thread::ThreadId,
};

use backlot_bridge::pose_capture::{
    ObservedBox, ObservedPose, PoseQuery, ProbeCounters, RigBindings, RigSample,
};
use backlot_bridge::{
    bones::bone_id_to_name, default_biped_bones, ActorSnapshot, ActorStateFlags,
    AnatomyIdentityKey, AnimClipHash, AnimCommand, AnimDictHash, AnimDictStatus,
    AttachedPropSnapshot, BonePoseOverride, BridgeCapabilities, CalibratedBone,
    CalibratedDigitRest, CalibratedHandGeometry, CalibratedPropSocket, CalibratedSubSkeleton,
    CameraInputCommand, CommandDomain,
    EconomyCommand, EntityCommand, EntityHandle, EventsCommand, GameBridge, GarmentActionKind,
    InternedId, LimbSlot, LiveNativeArg, LiveNativeCallResult, LiveNativeTraceEntry,
    LiveSkeletonBoneSample, LiveSkeletonInspectResult, MenuUiCommand, NativeCommand, PedCommand,
    ProbeEntityKind, PropGeometry, ResourceStreamLedger, RetargetRigProfile, RigCalibration,
    SceneCommand, SceneInstanceId, SemanticLandmark, SkeletonMetrics, SpatialClearance,
    StampedCommand, StreamResourceKind, StreamResourceStatus, SurfaceHit, TickId, TransformPod,
    VehicleCommand, VehicleSnapshot, WearableFlags, WorldFxCommand, WorldProbeCounts, WorldProbeHit,
    WorldProbeMask, WorldProbeRequest, WorldProbeShape, WorldSnapshot, RIG_CALIBRATION_SCHEMA_VERSION,
};
use backlot_bridge::{BridgeOp, Capability, CapabilitySet, OpOutcome, OpReport};
pub use backlot_scan::{AddressLib, AddressLibHeader, NativeCrossmap, SignatureChain};
pub use backlot_bridge::{GateState, SafetyGate, SessionProbe};
pub use safety_gate::{global_safety_gate, hook_entry_guard, hooks_permitted};

/// Data-driven engine target profile separating game-specific AddressLib and NativeCrossmap
/// tables from the core engine. Defaults to GTA VI (`rage9`), with an optional RDR2 (`rage8`)
/// testbed constructor for validating hooks ahead of GTA VI PC launch.
#[derive(Debug, Clone, PartialEq)]
pub struct GameTargetProfile {
    pub game_id: String,
    pub engine_gen: String,
    pub module_name: String,
    pub address_lib: Option<AddressLib>,
    pub crossmap: Option<NativeCrossmap>,
    pub bone_map: BoneIdMap,
    pub retarget_profile: RetargetRigProfile,
    pub skeleton_layout: SkeletonLayoutSpec,
    pub cr_frame_layout: CrFrameLayoutSpec,
    pub ragdoll_bounds_layout: RagdollBoundsLayoutSpec,
    pub physics_bone_prefixes: Vec<String>,
    /// Canonical anatomical soft-tissue helper-bone IDs admitted through `physics_bone_prefixes`
    /// (`@role:aux.*` and safe vanilla `MH_*` breast/glute/belly helpers) while continuing to
    /// protect native cloth/hair/coat/weapon-prop bones (`PH_*`, `CLOTH_*`, `HAIR_*`).
    pub explicitly_driven_physics_bones: Vec<u16>,
    /// Optional verified `SET_PED_RESET_FLAG` IDs for `set_ped_ik_control` (fail-closed `None`
    /// until verified on the target binary).
    pub ped_ik_reset_flags: PedIkResetFlagConfig,
}

impl GameTargetProfile {
    pub fn unsupported() -> Self {
        Self {
            game_id: "unsupported".into(),
            engine_gen: "unknown".into(),
            module_name: String::new(),
            ..Self::gta6_default()
        }
    }

    pub fn supports_host(exe_name: &str) -> bool {
        exe_name.rsplit(['/', '\\']).next().is_some_and(|name| {
            name.eq_ignore_ascii_case("RDR2.exe")
        })
    }

    pub fn gta6_default() -> Self {
        Self {
            game_id: "gta6".into(),
            engine_gen: "rage9".into(),
            module_name: "GTA6.exe".into(),
            address_lib: None,
            crossmap: None,
            bone_map: BoneIdMap::gta5_canonical(),
            retarget_profile: RetargetRigProfile::rage9_biped_v1(),
            skeleton_layout: SkeletonLayoutSpec::gta6_rage9_unverified(),
            cr_frame_layout: CrFrameLayoutSpec::gta6_rage9_unverified(),
            ragdoll_bounds_layout: RagdollBoundsLayoutSpec::gta6_rage9_unverified(),
            physics_bone_prefixes: DEFAULT_PHYSICS_BONE_PREFIXES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            explicitly_driven_physics_bones: default_soft_tissue_helper_bone_ids(),
            ped_ik_reset_flags: PedIkResetFlagConfig::default(),
        }
    }

    /// Optional RDR2 (RAGE 8) testbed profile strictly for validating AddressLib, crossmap,
    /// VEH, and native-invoker plumbing ahead of GTA VI PC launch.
    pub fn rdr2_testbed() -> Self {
        Self {
            game_id: "rdr2_testbed".into(),
            engine_gen: "rage8".into(),
            module_name: "RDR2.exe".into(),
            address_lib: None,
            crossmap: None,
            bone_map: BoneIdMap::rdr2_rage8(),
            retarget_profile: RetargetRigProfile::rage9_biped_v1(),
            skeleton_layout: SkeletonLayoutSpec::rdr2_rage8(),
            cr_frame_layout: CrFrameLayoutSpec::rdr2_rage8(),
            ragdoll_bounds_layout: RagdollBoundsLayoutSpec::rdr2_rage8(),
            physics_bone_prefixes: DEFAULT_PHYSICS_BONE_PREFIXES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            explicitly_driven_physics_bones: default_soft_tissue_helper_bone_ids(),
            ped_ik_reset_flags: PedIkResetFlagConfig::default(),
        }
    }
}

/// Verified unique retail RDR2 AoB for encrypted `CPedPool` pointer decryption.
pub const RDR2_PED_POOL_DECRYPT_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_ped_pool",
    patterns: &["8A 05 ?? ?? ?? ?? 84 C0 0F 84 ?? ?? ?? ?? 48 8B 0D ?? ?? ?? ?? 48 8B 15 ?? ?? ?? ?? 48 C1 C1 20 48 C1 C9 02 48 33 D1 8B C1 83 E0 1F 83 C0 03 8A C8 8A 05 ?? ?? ?? ?? 48 D3 C2 48 C1 C2 20 84 C0 74 ?? 48 F7 D2 48 85 D2 74 ?? 8A 05 ?? ?? ?? ?? 84 C0 75 05"],
};

/// Verified unique retail RDR2 AoB for encrypted `CVehiclePool` pointer decryption.
pub const RDR2_VEHICLE_POOL_DECRYPT_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_vehicle_pool",
    patterns: &["8A 05 ?? ?? ?? ?? 44 8B C3 84 C0 0F 84 ?? ?? ?? ?? 48 8B 0D ?? ?? ?? ?? 48 8B 15 ?? ?? ?? ?? 48 D1 C9 48 C1 C1 20 48 33 D1 8B C1 83 E0 1F 48 C1 C2 20 83 C0 04 8A C8 8A 05 ?? ?? ?? ?? 48 D3 C2 84 C0 74 ?? 48 F7 D2 48 85 D2 74 ?? 4C 63 4A 18"],
};

/// Verified unique retail RDR2 AoB for encrypted `CObjectPool` pointer decryption.
pub const RDR2_OBJECT_POOL_DECRYPT_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_object_pool",
    patterns: &["8A 05 ?? ?? ?? ?? 84 C0 0F 84 ?? ?? ?? ?? 48 8B 0D ?? ?? ?? ?? 48 8B 15 ?? ?? ?? ?? 48 C1 C9 02 48 C1 C1 20 48 33 D1 8B C1 83 E0 1F 48 C1 C2 20 83 C0 02 8A C8 8A 05 ?? ?? ?? ?? 48 D3 C2 84 C0 74 ?? 48 F7 D2 48 85 D2 74 ?? 8A 05 ?? ?? ?? ?? 84 C0 74 3A"],
};

/// Verified unique retail RDR2 AoB for `rage::fwScriptGuid::CreateGuid(fwExtensibleBase*) -> i32`.
pub const RDR2_FW_SCRIPT_GUID_CREATE_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_fw_script_guid_create",
    patterns: &["48 89 5C 24 08 48 89 6C 24 10 48 89 74 24 18 57 48 83 EC 20 8B 15 ?? ?? ?? ?? 48 8B F1 48 83 C1 10 33 FF 32 DB"],
};

/// Decrypt retail RDR2 `CPedPool` pointer from `(is_set, key, val)` (instruction-verified from PE).
#[inline]
pub const fn decrypt_rdr2_ped_pool_ptr(is_set: u8, key: u64, val: u64) -> u64 {
    if is_set == 0 {
        return 0;
    }
    let k = key.rotate_left(32).rotate_right(2);
    let cl = ((k as u32) & 0x1F) + 3;
    !((val ^ k).rotate_left(cl).rotate_left(32))
}

/// Decrypt retail RDR2 `CVehiclePool` pointer from `(is_set, key, val)` (instruction-verified).
#[inline]
pub const fn decrypt_rdr2_vehicle_pool_ptr(is_set: u8, key: u64, val: u64) -> u64 {
    if is_set == 0 {
        return 0;
    }
    let k = key.rotate_right(1).rotate_left(32);
    let cl = ((k as u32) & 0x1F) + 4;
    !((val ^ k).rotate_left(32).rotate_left(cl))
}

/// Decrypt retail RDR2 `CObjectPool` pointer from `(is_set, key, val)` (instruction-verified).
#[inline]
pub const fn decrypt_rdr2_object_pool_ptr(is_set: u8, key: u64, val: u64) -> u64 {
    if is_set == 0 {
        return 0;
    }
    let k = key.rotate_right(2).rotate_left(32);
    let cl = ((k as u32) & 0x1F) + 2;
    !((val ^ k).rotate_left(32).rotate_left(cl))
}

/// Returns `true` when a `rage::fwBasePool::m_Flags[i]` entry represents an active allocated slot.
#[inline]
pub const fn is_rage_pool_slot_active(flag: u8) -> bool {
    (flag & 0x80) == 0
}

/// Discovered RIP-relative RVAs for RDR2 encrypted entity pools and `fwScriptGuid::CreateGuid`
/// (zero hardcoded RVAs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiscoveredRagePoolSymbols {
    pub ped_pool_flag_rva: u64,
    pub ped_pool_key_rva: u64,
    pub ped_pool_val_rva: u64,
    pub vehicle_pool_flag_rva: u64,
    pub vehicle_pool_key_rva: u64,
    pub vehicle_pool_val_rva: u64,
    pub object_pool_flag_rva: u64,
    pub object_pool_key_rva: u64,
    pub object_pool_val_rva: u64,
    pub fw_script_guid_create_rva: u64,
}

fn resolve_rip_rel_rva(slice: &[u8], insn_rva: u64, disp_off: usize, insn_end: usize) -> Option<u64> {
    let bytes: [u8; 4] = slice.get(disp_off..disp_off + 4)?.try_into().ok()?;
    let disp = i32::from_le_bytes(bytes) as i64;
    let next_rip = insn_rva.checked_add(insn_end as u64)? as i64;
    u64::try_from(next_rip.checked_add(disp)?).ok()
}

fn scan_unique_sig_rva_and_slice<'a>(
    pe: &'a backlot_scan::PeImageView<'a>,
    sig: &SignatureChain,
) -> Result<(u64, &'a [u8]), String> {
    let mut found: Option<(u64, &'a [u8])> = None;
    for sec in pe.sections.iter().filter(|s| s.is_executable()) {
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        for &pat_str in sig.patterns {
            let pat = backlot_scan::AobPattern::parse(pat_str)
                .map_err(|e| format!("invalid {} pattern: {e}", sig.symbol))?;
            if let Ok(off) = backlot_scan::scan_unique_fast(&pat, sig.symbol, slice) {
                if found.is_some() {
                    return Err(format!("ambiguous {} match across sections", sig.symbol));
                }
                found = Some((u64::from(base_rva) + off as u64, &slice[off..]));
                break;
            }
        }
    }
    found.ok_or_else(|| format!("failed to uniquely locate {} in PE", sig.symbol))
}

/// Discover RDR2 encrypted `CPedPool`, `CVehiclePool`, `CObjectPool` globals and
/// `fwScriptGuid::CreateGuid` from a parsed host PE image with zero hardcoded RVAs.
pub fn discover_rdr2_pool_symbols_from_pe(
    pe: &backlot_scan::PeImageView<'_>,
) -> Result<DiscoveredRagePoolSymbols, String> {
    let (ped_rva, ped_s) = scan_unique_sig_rva_and_slice(pe, &RDR2_PED_POOL_DECRYPT_SIG)?;
    let (veh_rva, veh_s) = scan_unique_sig_rva_and_slice(pe, &RDR2_VEHICLE_POOL_DECRYPT_SIG)?;
    let (obj_rva, obj_s) = scan_unique_sig_rva_and_slice(pe, &RDR2_OBJECT_POOL_DECRYPT_SIG)?;
    let (guid_rva, _) = scan_unique_sig_rva_and_slice(pe, &RDR2_FW_SCRIPT_GUID_CREATE_SIG)?;

    Ok(DiscoveredRagePoolSymbols {
        ped_pool_flag_rva: resolve_rip_rel_rva(ped_s, ped_rva, 2, 6)
            .ok_or("invalid ped_pool flag disp32")?,
        ped_pool_key_rva: resolve_rip_rel_rva(ped_s, ped_rva, 17, 21)
            .ok_or("invalid ped_pool key disp32")?,
        ped_pool_val_rva: resolve_rip_rel_rva(ped_s, ped_rva, 24, 28)
            .ok_or("invalid ped_pool val disp32")?,
        vehicle_pool_flag_rva: resolve_rip_rel_rva(veh_s, veh_rva, 2, 6)
            .ok_or("invalid vehicle_pool flag disp32")?,
        vehicle_pool_key_rva: resolve_rip_rel_rva(veh_s, veh_rva, 20, 24)
            .ok_or("invalid vehicle_pool key disp32")?,
        vehicle_pool_val_rva: resolve_rip_rel_rva(veh_s, veh_rva, 27, 31)
            .ok_or("invalid vehicle_pool val disp32")?,
        object_pool_flag_rva: resolve_rip_rel_rva(obj_s, obj_rva, 2, 6)
            .ok_or("invalid object_pool flag disp32")?,
        object_pool_key_rva: resolve_rip_rel_rva(obj_s, obj_rva, 17, 21)
            .ok_or("invalid object_pool key disp32")?,
        object_pool_val_rva: resolve_rip_rel_rva(obj_s, obj_rva, 24, 28)
            .ok_or("invalid object_pool val disp32")?,
        fw_script_guid_create_rva: guid_rva,
    })
}

/// Lossless RDR2 meta-ped wardrobe component snapshot including category, wearable state,
/// asset GUIDs, material palette/tints, and canonical inside-out restoration layer order.
pub use backlot_bridge::bridge::ExactComponent as Rdr2ComponentSnapshot;
use backlot_bridge::bridge::{ExactComponentKind, ExactOutfit, RenderedBodySlot, RenderedBodySlots};

// Manual fitting only. Gear, jewelry, spurs and ambiguous accessories stay on.
fn fitting_clothing(category: u32) -> bool {
    use rdr2_natives::*;
    matches!(category,
        PED_CATEGORY_SHIRTS_FULL | PED_CATEGORY_PANTS | PED_CATEGORY_SKIRTS
        | PED_CATEGORY_DRESSES | PED_CATEGORY_BOOTS | PED_CATEGORY_SPATS
        | PED_CATEGORY_CHAPS | PED_CATEGORY_SUSPENDERS | PED_CATEGORY_VESTS
        | PED_CATEGORY_APRONS | PED_CATEGORY_NECKWEAR | PED_CATEGORY_NECKTIES
        | PED_CATEGORY_COATS | PED_CATEGORY_COATS_CLOSED | PED_CATEGORY_PONCHOS
        | PED_CATEGORY_CLOAKS | PED_CATEGORY_GLOVES | PED_CATEGORY_GAUNTLETS
        | PED_CATEGORY_HATS | PED_CATEGORY_MASKS | PED_CATEGORY_MASKS_LARGE
    )
}

fn fitting_count(outfit: &ExactOutfit) -> Option<usize> {
    let items = outfit.components.get(..outfit.count)?;
    // Reject ambiguous category removal and require both retained native layers.
    let mut upper = false;
    let mut lower = false;
    let mut count = 0;
    for (index, item) in items.iter().enumerate() {
        let rank = rdr2_natives::rdr2_wardrobe_category_layer_order(item.category_hash);
        let removable = fitting_clothing(item.category_hash);
        if !item.is_captured() || rank != item.layer_order
            || (index > 0 && items[index - 1].layer_order > rank)
            || (removable && (rank == 0x7fff || item.kind == ExactComponentKind::Retained
                || items[..index].iter().any(|c| c.category_hash == item.category_hash
                    || c.component_hash == item.component_hash)))
        {
            return None;
        }
        upper |= item.category_hash == rdr2_natives::PED_CATEGORY_BODIES_UPPER;
        lower |= item.category_hash == rdr2_natives::PED_CATEGORY_BODIES_LOWER;
        count += usize::from(fitting_clothing(item.category_hash));
    }
    (upper && lower && count != 0).then_some(count)
}

fn single_coat(outfit: &ExactOutfit) -> Option<&Rdr2ComponentSnapshot> {
    let mut coats = outfit.components.get(..outfit.count)?.iter()
        .filter(|c| c.category_hash == rdr2_natives::PED_CATEGORY_COATS);
    let coat = coats.next()?;
    (coats.next().is_none() && coat.is_captured() && coat.kind != ExactComponentKind::Retained).then_some(coat)
}

fn only_coat_missing(before: &ExactOutfit, after: &ExactOutfit) -> bool {
    single_coat(before).is_some() && before.model == after.model
        && before.count == after.count + 1
        && before.components[..before.count].iter()
            .filter(|c| c.category_hash != rdr2_natives::PED_CATEGORY_COATS)
            .eq(after.components[..after.count].iter())
}

#[derive(Debug, Clone)]
struct SavedOutfit {
    actor: EntityHandle,
    owner: u64,
    model: u32,
    components: Vec<Rdr2ComponentSnapshot>,
}

/// Sort RDR2 wardrobe component snapshots strictly inside-out (base body -> underwear -> shirts
/// -> pants -> vests -> coats -> belts/holsters -> hats/accessories) so restoration never breaks
/// garment layering.
pub fn sort_rdr2_components_inside_out(components: &mut [Rdr2ComponentSnapshot]) {
    components.sort_by_key(|c| (c.layer_order, c.category_hash, c.component_hash));
}

/// Config-driven optional `SET_PED_RESET_FLAG` IDs for [`Rage9NativeOps::set_ped_ik_control`].
///
/// Defaults to `None` across all channels so unverified flag indices are never guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PedIkResetFlagConfig {
    pub disable_leg_ik_flag: Option<i32>,
    pub disable_torso_ik_flag: Option<i32>,
    pub disable_head_ik_flag: Option<i32>,
}

/// Placeholder AoB signature table for future official GTA VI PC RAGE 9 hooking.
/// Every offset must pass `SignatureChain::resolve` (unique match) before any hook activates.
pub const RAGE9_SIGNATURE_CHAINS: &[SignatureChain] = &[
    SignatureChain {
        symbol: "rage_script_fiber_tick",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_ped_pool",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_native_registration_table",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_anim_streaming_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_ik_solver_dispatch",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_camera_director",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_ped_wearables_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_wanted_bolo_tracker",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_ped_intelligence_add_event",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_shocking_events_add_event",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_databinding_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_uiapps_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_cr_skeleton_update",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_data_file_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_fi_device_mount",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_streaming_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_pool_config_table",
        patterns: &[],
    },
    SignatureChain {
        symbol: "aud_speech_play",
        patterns: &[],
    },
    SignatureChain {
        symbol: "aud_radio_set_station",
        patterns: &[],
    },
];

/// Placeholder AoB signature table for the optional RDR2 (RAGE 8) testbed profile.
/// Every offset must pass `SignatureChain::resolve` (unique match) before any hook activates.
pub const RDR2_TESTBED_SIGNATURE_CHAINS: &[SignatureChain] = &[
    SignatureChain {
        symbol: "rdr2_script_fiber_tick",
        patterns: &[],
    },
    RDR2_PED_POOL_DECRYPT_SIG,
    RDR2_VEHICLE_POOL_DECRYPT_SIG,
    SignatureChain {
        symbol: "rdr2_native_registration_table",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_data_file_mgr",
        patterns: &[],
    },
    RDR2_CR_SKELETON_UPDATE_SIG,
    SignatureChain {
        symbol: "rdr2_nm_euphoria_blend",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_char_cloth_colliders",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_ped_appearance_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_ped_intelligence_add_event",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_databinding_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_ui_prompt_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_fi_device_mount",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_streaming_mgr",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_pool_config_table",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_aud_speech_play",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_aud_radio_set_station",
        patterns: &[],
    },
];

/// Thread-safe read-only holder for the active [`backlot_vfs::VfsMountSnapshot`], consulted by
/// `fiDevice` hooks at asset load/parse time (never mutating live RAM `parManager` structs).
#[derive(Debug, Default)]
pub struct VfsDeviceInterceptor {
    snapshot: RwLock<Arc<backlot_vfs::VfsMountSnapshot>>,
}

impl VfsDeviceInterceptor {
    /// Create a new empty VFS interceptor.
    pub fn new() -> Self {
        Self::default()
    }

    /// Atomically publish a new [`backlot_vfs::VfsMountSnapshot`].
    pub fn swap_snapshot(&self, next: Arc<backlot_vfs::VfsMountSnapshot>) {
        let mut guard = match self.snapshot.write() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        *guard = next;
    }

    /// Clone a handle to the active snapshot.
    pub fn snapshot(&self) -> Arc<backlot_vfs::VfsMountSnapshot> {
        let guard = match self.snapshot.read() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        Arc::clone(&guard)
    }

    /// Resolve and read a virtual asset path if mounted in the active VFS snapshot.
    pub fn resolve_virtual_asset(
        &self,
        virtual_path: &str,
    ) -> Result<Option<Vec<u8>>, backlot_vfs::VfsError> {
        self.snapshot().read_virtual(virtual_path)
    }
}

/// Returns true only when compiled for Windows targets where RAGE hooking is supported.
pub const fn is_rage_target_supported() -> bool {
    cfg!(target_os = "windows")
}

/// Capabilities expected once the official PC RAGE 9 backend is wired.
///
/// The four flags are a design target. `live` is empty: a plan supports nothing right now,
/// so an ops implementation that does not report its own live set claims nothing.
pub const fn planned_rage9_capabilities() -> BridgeCapabilities {
    BridgeCapabilities {
        supports_additive_bone_masks: true,
        supports_two_bone_ik: true,
        supports_continuous_euphoria: true,
        supports_scaleform_hud: true,
        live: CapabilitySet::EMPTY,
    }
}

/// Opaque handle to a pooled native outfit/appearance snapshot allocated on the script fiber.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutfitPoolHandle(pub u64);

/// Parameters for `Rage9NativeOps::play_layered_clip`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayeredClipParams {
    pub actor: EntityHandle,
    pub dict: AnimDictHash,
    pub clip: AnimClipHash,
    pub bone_mask: InternedId,
    pub blend_in_sec: f32,
    pub blend_out_sec: f32,
    pub rate: f32,
    pub phase: f32,
    pub additive: bool,
    pub locomotion_exit_hint: [f32; 3],
}

/// Parameters for `Rage9NativeOps::set_cinematic_camera`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CinematicCameraParams {
    pub scene: SceneInstanceId,
    pub preset: InternedId,
    pub focus_world: [f32; 3],
    pub desired_offset: [f32; 3],
    pub fov_deg: f32,
    pub blend_sec: f32,
    pub spring_arm_collision: bool,
}

/// Parameters for `Rage9NativeOps::set_six_dof_effector`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SixDofEffectorParams {
    pub actor: EntityHandle,
    pub source_bone_id: u16,
    pub source_offset_local: [f32; 3],
    pub source_rot_local: [f32; 4],
    pub target_world: [f32; 3],
    pub target_rot: Option<[f32; 4]>,
    pub position_weight: f32,
    pub orientation_weight: f32,
    pub align_mode: u8,
}

/// Abstraction over RAGE 9 script-fiber native calls.
/// Implementations are safe to host inside `Rage9Bridge` and swap between `StubNativeOps`
/// (cross-platform headless CI) and `Win32Rage9Ops` (Windows runtime).
///
/// The skeleton pose and garment methods return an [`OpOutcome`]: what the backend did with
/// the request, so a request it cannot carry out is never mistaken for one it applied.
pub trait Rage9NativeOps: Send + std::fmt::Debug + 'static {
    /// Read-only. Unknown includes unavailable handlers and inconsistent observations.
    fn streamed_texture_status(&self, _id: u32) -> Option<StreamedTextureStatus> {
        None
    }

    fn owns_body_transaction(&self, _target: BodyBinding) -> bool { false }

    fn retire_recycled_body_slots(&mut self, _generations: &BTreeMap<u32, u32>) {}

    /// Native registration witness transaction. Never treats a package hash as proof.
    fn body_slot_transaction(&mut self, _target: BodyBinding, _command: BodySlotCommand)
        -> Result<BodySlotStatus, BodySlotError>
    {
        Err(BodySlotError::Unsupported)
    }

    fn test_actor(&mut self, _command: TestActorCommand) -> Result<TestActorStatus, &'static str> {
        Err("Unavailable")
    }

    fn reset_bench_stage(
        &mut self,
        _anchor_pos: Option<[f32; 3]>,
        _anchor_heading_deg: Option<f32>,
    ) -> Result<BenchStageAnchor, &'static str> {
        Err("Unavailable")
    }

    /// What this backend supports. `live` must be computed from the backend's real state on
    /// every call; the default claims no live capability.
    fn capabilities(&self) -> BridgeCapabilities {
        planned_rage9_capabilities()
    }

    fn is_entity_valid(&self, handle: EntityHandle) -> bool;

    /// Return and clear any failed appearance release resumed during snapshot capture.
    fn take_deferred_outfit_failure(&mut self) -> bool {
        false
    }

    /// Inspect deferred ownership without probing actors or replaying commands.
    fn has_pending_scene_releases(&self) -> bool {
        false
    }

    /// Accept a release for later only while the original actor cannot be verified.
    /// On success the backend takes ownership of any appearance snapshot.
    fn defer_scene_release(&mut self, _actor: EntityHandle, _release: SceneRelease) -> bool {
        false
    }

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot);

    fn observe_capture_pose(&self, _query: &PoseQuery) -> Option<ObservedPose> {
        None
    }

    fn observe_capture_rig(&self, _query: &PoseQuery, _bindings: &mut RigBindings) -> Option<RigSample> {
        None
    }

    fn capture_fault_counters(&self) -> Option<ProbeCounters> {
        None
    }

    fn observe_fixed_box(&self, _raw: u32) -> Option<ObservedBox> {
        None
    }

    fn request_anim_dict(&mut self, dict: AnimDictHash);
    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus;
    fn release_anim_dict(&mut self, dict: AnimDictHash);

    fn rendered_body_slots(&self, _actor: EntityHandle) -> Result<RenderedBodySlots, &'static str> {
        Err("unsupported")
    }

    fn capture_exact_outfit(&self, _actor: EntityHandle) -> Option<(u64, ExactOutfit)> {
        None
    }

    fn fitting_clothing_count(&self, _actor: EntityHandle, _owner: u64) -> Option<usize> {
        None
    }

    fn remove_fitting_clothing(&mut self, _actor: EntityHandle, _owner: u64, _original: &ExactOutfit) -> bool {
        false
    }

    fn exact_coat_ready(&self, _actor: EntityHandle, _owner: u64) -> bool {
        false
    }

    fn remove_exact_coat(&mut self, _actor: EntityHandle, _owner: u64) -> bool {
        false
    }

    fn restore_exact_outfit(&mut self, _actor: EntityHandle, _owner: u64, _outfit: &ExactOutfit) -> bool {
        false
    }

    /// Read-only, never reserves an outfit or grants a scene permission to undress.
    fn probe_outfit_capture(&self, _actor: EntityHandle, _safe: bool) -> Result<usize, &'static str> {
        Err("unavailable")
    }

    fn alloc_outfit_snapshot(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
    ) -> Option<OutfitPoolHandle>;
    fn restore_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool;
    fn free_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool;

    fn set_pairwise_no_collision(&mut self, a: EntityHandle, b: EntityHandle, suppress: bool);
    fn set_ambient_ai_lock(&mut self, actor: EntityHandle, locked: bool);
    fn set_kinematic_scene_shell(
        &mut self,
        _actor: EntityHandle,
        _enabled: bool,
        _disable_native_ik: bool,
    ) {
    }
    /// `actor` no longer exists in the game: drop every per-actor scene record the backend
    /// keeps for it (holds, kinematic shell, skeleton layers, IK pins, effectors) without
    /// issuing a native call.
    fn forget_vanished_actor(&mut self, _actor: EntityHandle) {}
    fn extract_from_scenario(
        &mut self,
        _actor: EntityHandle,
        _step_out_pos: Option<[f32; 3]>,
        _heading_rad: f32,
    ) {
    }

    fn reserve_anchor(&mut self, anchor_id: u64, scene: Option<SceneInstanceId>) -> bool;
    fn navigate_to_anchor(
        &mut self,
        actor: EntityHandle,
        target_world: [f32; 3],
        heading_rad: f32,
        stop_radius_m: f32,
        speed_mps: f32,
    );
    fn cancel_navigation(&mut self, actor: EntityHandle);

    fn play_layered_clip(&mut self, params: LayeredClipParams);
    fn stop_layered_clip(&mut self, actor: EntityHandle, bone_mask: InternedId, blend_out_sec: f32);

    fn set_two_bone_ik_pin(
        &mut self,
        actor: EntityHandle,
        limb: LimbSlot,
        target_world: [f32; 3],
        pole_world: [f32; 3],
        weight: f32,
    ) -> OpOutcome;
    fn set_six_dof_effector(&mut self, params: SixDofEffectorParams) -> OpOutcome;
    fn set_pelvis_offset(
        &mut self,
        actor: EntityHandle,
        delta_world: [f32; 3],
        weight: f32,
    ) -> OpOutcome;
    fn set_euphoria_stiffness(
        &mut self,
        actor: EntityHandle,
        body_part_mask: u32,
        stiffness: f32,
        damping: f32,
    );
    fn set_gaze_target(&mut self, actor: EntityHandle, target_world: [f32; 3], weight: f32);
    fn set_facial_expression(
        &mut self,
        actor: EntityHandle,
        expression: InternedId,
        weight: f32,
    );
    fn set_playback_rate(&mut self, actor: EntityHandle, bone_mask: InternedId, rate: f32);
    fn apply_bone_pose_overrides(
        &mut self,
        actor: EntityHandle,
        clip_hash: AnimClipHash,
        bone_mask: InternedId,
        additive: bool,
        weight: f32,
        overrides: &[BonePoseOverride],
    ) -> OpOutcome;

    fn attach_prop(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
        bone_id: u16,
        offset_local: [f32; 3],
        rotation_local_euler_deg: [f32; 3],
    );
    fn detach_prop(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
    );
    fn trigger_witness_alert(
        &mut self,
        witness: EntityHandle,
        subject: EntityHandle,
        tag: InternedId,
    );
    fn trigger_audio_cue(&mut self, actor: EntityHandle, cue: InternedId, volume: f32);
    fn swap_variation(&mut self, actor: EntityHandle, slot: u16, drawable: i32, texture: i32);
    fn set_garment_state(
        &mut self,
        actor: EntityHandle,
        slot: u8,
        state: u8,
        drawable: i32,
        texture: i32,
        thickness_mm: f32,
    ) -> OpOutcome;
    fn apply_garment_action(
        &mut self,
        _actor: EntityHandle,
        _slot_id: u8,
        _state_id: u8,
        _action: GarmentActionKind,
        _thickness_mm: f32,
    ) -> OpOutcome {
        OpOutcome::Unsupported
    }
    fn reset_actor_cloth(&mut self, _actor: EntityHandle) {}
    fn set_ped_ik_control(
        &mut self,
        _actor: EntityHandle,
        _disable_leg_ik: bool,
        _disable_torso_ik: bool,
        _disable_head_ik: bool,
    ) {
    }
    fn inject_cloth_colliders(
        &mut self,
        target_actor: EntityHandle,
        source_actor: EntityHandle,
        capsules: &[ClothColliderCapsule],
    );
    fn set_euphoria_velocity_handoff(
        &mut self,
        actor: EntityHandle,
        stiffness: f32,
        bone_velocities: &[(u16, [f32; 3], [f32; 3])],
    );
    fn adjust_world_reputation(&mut self, _delta: i32) -> i32 {
        0
    }
    fn set_wearable_prop(
        &mut self,
        actor: EntityHandle,
        wearable: WearableFlags,
        equipped: bool,
        prop_hash: InternedId,
    );
    fn set_lethal_interception(
        &mut self,
        actor: EntityHandle,
        enabled: bool,
        floor_health_norm: f32,
    );
    fn set_bidirectional_pacify(
        &mut self,
        a: EntityHandle,
        b: EntityHandle,
        pacified: bool,
        clear_combat: bool,
    );

    fn set_cinematic_camera(&mut self, params: CinematicCameraParams);
    fn clear_cinematic_camera(&mut self, scene: SceneInstanceId, blend_out_sec: f32);
    fn set_first_person_head_visibility(
        &mut self,
        actor: EntityHandle,
        visible: bool,
        near_clip_m: f32,
    );
    fn inject_game_event(
        &mut self,
        event_hash: u32,
        source_actor: Option<EntityHandle>,
        target_actor: Option<EntityHandle>,
        world_pos: [f32; 3],
        radius_m: f32,
    );
    fn set_actor_root_transform(
        &mut self,
        actor: EntityHandle,
        position: [f32; 3],
        rotation: [f32; 4],
        no_offset: bool,
    );
    fn suppress_game_controls(&mut self, all: bool, action_hashes: &[u32]);
    #[allow(clippy::too_many_arguments)]
    fn sync_native_prompt(
        &mut self,
        prompt_id: u64,
        control_action_hash: u32,
        label: &str,
        mode: u8,
        hold_ms: u32,
        target_entity: Option<EntityHandle>,
        group_id: u64,
        tab_index: u8,
        visible: bool,
        enabled: bool,
    );
    fn remove_native_prompt(&mut self, prompt_id: u64);

    fn raycast_surface(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        ignore: &[EntityHandle],
    ) -> Option<SurfaceHit>;

    /// Batched spatial query supporting rays, swept spheres, layer masks, entity classification,
    /// and hit-entity transform capture (defaults to delegating each request to `raycast_surface`).
    fn probe_world_batch(&self, requests: &[WorldProbeRequest]) -> Vec<Option<WorldProbeHit>> {
        let mut out = Vec::with_capacity(requests.len());
        for req in requests {
            if !req.start.iter().all(|v| v.is_finite()) || !req.end.iter().all(|v| v.is_finite()) {
                out.push(None);
                continue;
            }
            let dx = req.end[0] - req.start[0];
            let dy = req.end[1] - req.start[1];
            let dz = req.end[2] - req.start[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if !dist.is_finite() || dist <= 1e-6 {
                out.push(None);
                continue;
            }
            let dir = [dx / dist, dy / dist, dz / dist];
            let hit = self
                .raycast_surface(req.start, dir, dist, &req.ignore)
                .map(|s| WorldProbeHit {
                    position: s.position,
                    normal: s.normal,
                    distance: s.distance,
                    hit_entity: s.hit_entity,
                    entity_kind: if s.hit_entity.is_some() {
                        ProbeEntityKind::Unknown
                    } else {
                        ProbeEntityKind::StaticWorld
                    },
                    entity_transform: None,
                    material_hash: 0,
                });
            out.push(hit);
        }
        out
    }

    /// Legacy implementations can still supply geometry, but cannot attest
    /// to completion of any particular probe.
    fn probe_world_batch_into(
        &self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
        counts: &mut WorldProbeCounts,
    ) {
        let hits = self.probe_world_batch(requests);
        for (i, slot) in results.iter_mut().enumerate() {
            *slot = hits.get(i).copied().flatten();
        }
        counts.unknown += requests.len();
    }

    fn is_online_session_active(&mut self) -> bool {
        false
    }

    /// Three-valued session probe for the fail-closed safety gate. The default never claims
    /// single-player; a backend has to prove it.
    fn probe_session(&mut self) -> SessionProbe {
        if self.is_online_session_active() {
            SessionProbe::Online
        } else {
            SessionProbe::Unknown
        }
    }

    fn backend_mode_label(&self) -> &'static str {
        "stub"
    }

    fn invoke_live_native(
        &mut self,
        name_or_hash: &str,
        _args: &[LiveNativeArg],
    ) -> LiveNativeCallResult {
        LiveNativeCallResult {
            ok: false,
            native_name: name_or_hash.to_string(),
            error: Some("live native invocation unsupported on stub backend".into()),
            ..LiveNativeCallResult::default()
        }
    }

    fn recent_native_traces(&self, _limit: usize) -> Vec<LiveNativeTraceEntry> {
        Vec::new()
    }

    fn inspect_live_skeleton(
        &mut self,
        _actor_raw: u32,
        _set_write_enabled: Option<bool>,
    ) -> LiveSkeletonInspectResult {
        LiveSkeletonInspectResult {
            ok: false,
            error: Some("live skeleton inspection unsupported on stub backend".into()),
            ..LiveSkeletonInspectResult::default()
        }
    }

    fn export_rig_calibration(
        &mut self,
        _actor_raw: u32,
        _prop_models: &[String],
    ) -> Result<RigCalibration, String> {
        Err("rig calibration export unsupported on this native ops backend".into())
    }

    fn configure_runtime_tables(
        &mut self,
        _address_lib: Option<AddressLib>,
        _crossmap: Option<NativeCrossmap>,
        _module_base: u64,
    ) {
    }

    fn stream_resource_status(
        &self,
        kind: StreamResourceKind,
        hash: u64,
    ) -> StreamResourceStatus {
        match kind {
            StreamResourceKind::AnimDict => self.anim_dict_status(hash),
            StreamResourceKind::Model | StreamResourceKind::PtfxAsset => AnimDictStatus::Unloaded,
        }
    }

    fn resolve_actor_native_binding(&self, _actor: EntityHandle) -> Option<(u64, u64)> {
        None
    }

    /// Test an earlier CPed binding independently of drawable readiness and snapshot
    /// visibility. False proves disappearance or reuse. None defers all cleanup.
    fn actor_owner_matches(&self, actor: EntityHandle, owner: u64) -> Option<bool> {
        self.resolve_actor_native_binding(actor)
            .and_then(|(now, _)| (now != 0).then_some(now == owner))
    }

    fn register_anim_names(
        &mut self,
        _dict_names: &[(AnimDictHash, String)],
        _clip_names: &[(AnimClipHash, String)],
    ) {
    }

    fn register_prop_names(&mut self, _prop_names: &[(InternedId, String)]) {}

    fn request_stream_asset(&mut self, kind: StreamResourceKind, hash: u64, _name: Option<&str>) {
        if kind == StreamResourceKind::AnimDict {
            self.request_anim_dict(hash);
        }
    }

    fn release_stream_asset(&mut self, kind: StreamResourceKind, hash: u64) {
        if kind == StreamResourceKind::AnimDict {
            self.release_anim_dict(hash);
        }
    }

    fn drain_completed_prompts(&mut self) -> Vec<u64> {
        Vec::new()
    }

    fn invoke_raw_native(&mut self, _hash: u64, _args: &[u64]) {}

    fn set_entity_health(&mut self, _entity: EntityHandle, _health: f32) {}
    fn set_entity_invincible(&mut self, _entity: EntityHandle, _invincible: bool) {}
    fn set_entity_frozen(&mut self, _entity: EntityHandle, _frozen: bool) {}
    fn set_entity_visible(&mut self, _entity: EntityHandle, _visible: bool, _network_flag: bool) {}
    fn delete_entity(&mut self, _entity: EntityHandle) {}

    fn give_weapon(
        &mut self,
        _ped: EntityHandle,
        _weapon_hash: u32,
        _ammo: i32,
        _equip_now: bool,
    ) -> bool {
        false
    }
    fn remove_all_weapons(&mut self, _ped: EntityHandle) {}
    fn set_wanted_level(&mut self, _level: u8) {}
    fn clear_ped_tasks_ex(&mut self, _ped: EntityHandle, _immediately: bool) {}
    fn set_ped_ragdoll(&mut self, _ped: EntityHandle, _duration_ms: i32, _ragdoll_type: i32) {}
    fn set_core_meter(&mut self, _ped: EntityHandle, _core_index: u8, _value: f32) {}
    fn follow_entity(
        &mut self,
        _ped: EntityHandle,
        _target: EntityHandle,
        _min_dist_m: f32,
        _max_dist_m: f32,
    ) {
    }
    fn guard_position(
        &mut self,
        _ped: EntityHandle,
        _anchor_pos: [f32; 3],
        _radius_m: f32,
        _engage_hostiles: bool,
    ) {
    }
    fn sandbox_scenario(
        &mut self,
        _ped: EntityHandle,
        _anchor_pos: [f32; 3],
        _radius_m: f32,
        _scenario_hash: u64,
    ) {
    }
    fn exit_vehicle(&mut self, _ped: EntityHandle, _vehicle: EntityHandle, _immediate: bool) {}
    fn set_blip(
        &mut self,
        _blip_id: InternedId,
        _position: [f32; 3],
        _target_entity: Option<EntityHandle>,
        _sprite: u32,
        _color: u32,
        _label: &str,
    ) {
    }
    fn remove_blip(&mut self, _blip_id: InternedId) {}
    fn set_door_locked(&mut self, _door_hash: u64, _locked: bool) {}

    fn spawn_vehicle_at(
        &mut self,
        _model_hash: u32,
        _model_name: Option<&str>,
        _pos: [f32; 3],
        _heading_deg: f32,
    ) -> Option<EntityHandle> {
        None
    }
    fn repair_vehicle(&mut self, _vehicle: EntityHandle) {}
    fn set_vehicle_engine_on(&mut self, _vehicle: EntityHandle, _on: bool, _instant: bool) {}
    fn warp_ped_into_vehicle(
        &mut self,
        _ped: EntityHandle,
        _vehicle: EntityHandle,
        _seat_index: i32,
    ) {
    }

    fn adjust_cash_cents(&mut self, _delta_cents: i32) -> i32 {
        0
    }

    fn set_freecam(
        &mut self,
        _enabled: bool,
        _position: [f32; 3],
        _rotation_deg: [f32; 3],
        _fov_deg: f32,
    ) {
    }
    fn set_time_scale(&mut self, _scale: f32) {}

    fn set_weather(&mut self, _weather_hash: u32) {}
    fn set_clock_time(&mut self, _hour: u8, _minute: u8, _second: u8) {}
    fn trigger_screen_effect(&mut self, _name: &str, _duration_ms: i32, _looped: bool) {}
    fn stop_screen_effect(&mut self, _name: &str) {}

    #[allow(clippy::too_many_arguments)]
    fn play_direct_clip(
        &mut self,
        _actor: EntityHandle,
        _dict: AnimDictHash,
        _clip: AnimClipHash,
        _blend_in_sec: f32,
        _blend_out_sec: f32,
        _rate: f32,
        _bone_mask: InternedId,
        _looping: bool,
    ) {
    }
    fn stop_direct_clip(&mut self, _actor: EntityHandle, _blend_out_sec: f32) {}

    fn apply_databinding_op(
        &mut self,
        _op: &str,
        _path: &str,
        _value_str: &str,
        _value_bool: bool,
        _value_i32: i32,
    ) {
    }

    /// Begin a tick's `execute_commands` batch so skeleton overrides accumulate cleanly before
    /// publishing a single tear-free snapshot at [`Self::end_command_batch`].
    fn begin_command_batch(&mut self, _tick: TickId) {}

    /// Flush accumulated per-tick skeleton pose layers once at the end of `execute_commands`.
    fn end_command_batch(&mut self, _tick: TickId) {}
}

/// Recorded native invocation captured by `StubNativeOps` for deterministic assertions.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordedNativeCall {
    RequestAnimDict(AnimDictHash),
    ReleaseAnimDict(AnimDictHash),
    AllocOutfitSnapshot {
        actor: EntityHandle,
        scene: SceneInstanceId,
        handle: OutfitPoolHandle,
    },
    RestoreOutfitSnapshot(OutfitPoolHandle),
    FreeOutfitSnapshot(OutfitPoolHandle),
    SetPairwiseNoCollision {
        a: EntityHandle,
        b: EntityHandle,
        suppress: bool,
    },
    SetAmbientAiLock {
        actor: EntityHandle,
        locked: bool,
    },
    SetKinematicSceneShell {
        actor: EntityHandle,
        enabled: bool,
        disable_native_ik: bool,
    },
    ExtractFromScenario {
        actor: EntityHandle,
        step_out_pos: Option<[f32; 3]>,
        heading_rad: f32,
    },
    ReserveAnchor {
        anchor_id: u64,
        scene: Option<SceneInstanceId>,
    },
    NavigateToAnchor {
        actor: EntityHandle,
        target_world: [f32; 3],
        heading_rad: f32,
        stop_radius_m: f32,
        speed_mps: f32,
    },
    CancelNavigation(EntityHandle),
    PlayLayeredClip(LayeredClipParams),
    StopLayeredClip {
        actor: EntityHandle,
        bone_mask: InternedId,
        blend_out_sec: f32,
    },
    SetTwoBoneIkPin {
        actor: EntityHandle,
        limb: LimbSlot,
        target_world: [f32; 3],
        pole_world: [f32; 3],
        weight: f32,
    },
    SetSixDofEffector(SixDofEffectorParams),
    SetPelvisOffset {
        actor: EntityHandle,
        delta_world: [f32; 3],
        weight: f32,
    },
    SetEuphoriaStiffness {
        actor: EntityHandle,
        body_part_mask: u32,
        stiffness: f32,
        damping: f32,
    },
    SetGazeTarget {
        actor: EntityHandle,
        target_world: [f32; 3],
        weight: f32,
    },
    SetFacialExpression {
        actor: EntityHandle,
        expression: InternedId,
        weight: f32,
    },
    SetPlaybackRate {
        actor: EntityHandle,
        bone_mask: InternedId,
        rate: f32,
    },
    ApplyBonePoseOverrides {
        actor: EntityHandle,
        clip_hash: AnimClipHash,
        bone_mask: InternedId,
        additive: bool,
        weight: f32,
        overrides: Vec<BonePoseOverride>,
    },
    AttachProp {
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
        bone_id: u16,
        offset_local: [f32; 3],
        rotation_local_euler_deg: [f32; 3],
    },
    DetachProp {
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
    },
    TriggerWitnessAlert {
        witness: EntityHandle,
        subject: EntityHandle,
        tag: InternedId,
    },
    TriggerAudioCue {
        actor: EntityHandle,
        cue: InternedId,
        volume: f32,
    },
    SwapVariation {
        actor: EntityHandle,
        slot: u16,
        drawable: i32,
        texture: i32,
    },
    SetGarmentState {
        actor: EntityHandle,
        slot: u8,
        state: u8,
        drawable: i32,
        texture: i32,
        thickness_mm: f32,
    },
    ApplyGarmentAction {
        actor: EntityHandle,
        slot_id: u8,
        state_id: u8,
        action: GarmentActionKind,
        thickness_mm: f32,
    },
    ResetActorCloth {
        actor: EntityHandle,
    },
    SetPedIkControl {
        actor: EntityHandle,
        disable_leg_ik: bool,
        disable_torso_ik: bool,
        disable_head_ik: bool,
    },
    InjectClothColliders {
        target_actor: EntityHandle,
        source_actor: EntityHandle,
        capsules: Vec<ClothColliderCapsule>,
    },
    SetEuphoriaVelocityHandoff {
        actor: EntityHandle,
        stiffness: f32,
        bone_velocities: Vec<(u16, [f32; 3], [f32; 3])>,
    },
    SetWearableProp {
        actor: EntityHandle,
        wearable: WearableFlags,
        equipped: bool,
        prop_hash: InternedId,
    },
    SetLethalInterception {
        actor: EntityHandle,
        enabled: bool,
        floor_health_norm: f32,
    },
    SetBidirectionalPacify {
        a: EntityHandle,
        b: EntityHandle,
        pacified: bool,
        clear_combat: bool,
    },
    SetCinematicCamera(CinematicCameraParams),
    ClearCinematicCamera {
        scene: SceneInstanceId,
        blend_out_sec: f32,
    },
    SetFirstPersonHeadVisibility {
        actor: EntityHandle,
        visible: bool,
        near_clip_m: f32,
    },
    InjectGameEvent {
        event_hash: u32,
        source_actor: Option<EntityHandle>,
        target_actor: Option<EntityHandle>,
        world_pos: [f32; 3],
        radius_m: f32,
    },
    SetActorRootTransform {
        actor: EntityHandle,
        position: [f32; 3],
        rotation: [f32; 4],
        no_offset: bool,
    },
    SuppressGameControls {
        all: bool,
        action_hashes: Vec<u32>,
    },
    SyncNativePrompt {
        prompt_id: u64,
        control_action_hash: u32,
        label: String,
        mode: u8,
        hold_ms: u32,
        target_entity: Option<EntityHandle>,
        group_id: u64,
        tab_index: u8,
        visible: bool,
        enabled: bool,
    },
    RemoveNativePrompt {
        prompt_id: u64,
    },
    RequestStreamAsset {
        kind: StreamResourceKind,
        hash: u64,
        name: Option<String>,
    },
    ReleaseStreamAsset {
        kind: StreamResourceKind,
        hash: u64,
    },
    InvokeRawNative {
        hash: u64,
        args: Vec<u64>,
    },
    SetEntityHealth {
        entity: EntityHandle,
        health: f32,
    },
    SetEntityInvincible {
        entity: EntityHandle,
        invincible: bool,
    },
    SetEntityFrozen {
        entity: EntityHandle,
        frozen: bool,
    },
    SetEntityVisible {
        entity: EntityHandle,
        visible: bool,
        network_flag: bool,
    },
    DeleteEntity {
        entity: EntityHandle,
    },
    GiveWeapon {
        ped: EntityHandle,
        weapon_hash: u32,
        ammo: i32,
        equip_now: bool,
    },
    RemoveAllWeapons {
        ped: EntityHandle,
    },
    SetWantedLevel {
        level: u8,
    },
    ClearPedTasksEx {
        ped: EntityHandle,
        immediately: bool,
    },
    SetPedRagdoll {
        ped: EntityHandle,
        duration_ms: i32,
        ragdoll_type: i32,
    },
    SetCoreMeter {
        ped: EntityHandle,
        core_index: u8,
        value: f32,
    },
    SpawnVehicle {
        model_hash: u32,
        position: [f32; 3],
        heading_deg: f32,
    },
    RepairVehicle {
        vehicle: EntityHandle,
    },
    SetVehicleEngineOn {
        vehicle: EntityHandle,
        on: bool,
        instant: bool,
    },
    WarpPedIntoVehicle {
        ped: EntityHandle,
        vehicle: EntityHandle,
        seat_index: i32,
    },
    AdjustCashCents(i32),
    SetFreeCam {
        enabled: bool,
        position: [f32; 3],
        rotation_deg: [f32; 3],
        fov_deg: f32,
    },
    SetTimeScale(f32),
    SetWeather(u32),
    SetClockTime(u8, u8, u8),
    TriggerScreenEffect {
        name: String,
        duration_ms: i32,
        looped: bool,
    },
    StopScreenEffect {
        name: String,
    },
    PlayDirectClip {
        actor: EntityHandle,
        dict: AnimDictHash,
        clip: AnimClipHash,
    },
    StopDirectClip {
        actor: EntityHandle,
    },
    ApplyDatabindingOp {
        op: String,
        path: String,
        value_str: String,
        value_bool: bool,
        value_i32: i32,
    },
}

/// Deterministic AABB obstruction volume used by `StubNativeOps` for raycast clearance tests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StubObstructionBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub entity: Option<EntityHandle>,
}

#[derive(Debug, Clone, Copy)]
struct StubAttachedProp {
    prop_hash: InternedId,
    bone_id: u16,
    bounds_half_extents: Option<[f32; 3]>,
    bounds_min_max: Option<([f32; 3], [f32; 3])>,
    attached_seq: u64,
}

/// 100% safe, cross-platform stub implementation of `Rage9NativeOps` for deterministic CI
/// on macOS and Windows.
#[derive(Debug, Default)]
pub struct StubNativeOps {
    next_raw_id: u32,
    next_outfit_id: u64,
    actors: BTreeMap<u32, ActorSnapshot>,
    player_handle: EntityHandle,
    active_outfits: BTreeMap<u64, (EntityHandle, SceneInstanceId)>,
    reserved_anchors: BTreeMap<u64, SceneInstanceId>,
    active_cameras: BTreeMap<SceneInstanceId, CinematicCameraParams>,
    recorded_calls: Vec<RecordedNativeCall>,
    ground_z: f32,
    ground_normal_override: Option<[f32; 3]>,
    ground_missing: bool,
    obstructions: Vec<StubObstructionBox>,
    online_session_active: bool,
    stream_ledger: ResourceStreamLedger,
    completed_prompts: Vec<u64>,
    player_cash_cents: i32,
    vehicles: BTreeMap<u32, VehicleSnapshot>,
    prop_model_bounds: BTreeMap<InternedId, [f32; 3]>,
    prop_model_min_max: BTreeMap<InternedId, ([f32; 3], [f32; 3])>,
    attached_props: BTreeMap<(EntityHandle, SceneInstanceId, InternedId), StubAttachedProp>,
    attached_prop_seq: u64,
    /// Live capability set chosen by a test; `None` reports [`Self::RECORDED_CAPABILITIES`].
    live_caps: Option<CapabilitySet>,
}

impl StubNativeOps {
    /// What this recording double reports as live by default: every op it records. It has no
    /// renderer, so it never draws a custom body.
    pub const RECORDED_CAPABILITIES: CapabilitySet =
        CapabilitySet::ALL.without(Capability::CustomBodyDraw);

    /// Test hook: switches one live capability off or on. A skeleton pose or garment op whose
    /// capability is off is not recorded and returns [`OpOutcome::Unsupported`].
    pub fn set_capability(&mut self, cap: Capability, on: bool) {
        let current = self.live_caps.unwrap_or(Self::RECORDED_CAPABILITIES);
        self.live_caps = Some(current.with_if(cap, on));
    }

    /// The live capability set this double reports. Without
    /// [`Capability::GameCommands`] nothing is supported.
    pub fn live_capabilities(&self) -> CapabilitySet {
        let caps = self.live_caps.unwrap_or(Self::RECORDED_CAPABILITIES);
        if caps.contains(Capability::GameCommands) {
            caps
        } else {
            CapabilitySet::EMPTY
        }
    }

    fn records(&self, cap: Capability) -> bool {
        self.live_capabilities().contains(cap)
    }

    /// Register synthetic prop bounding-box half-extents (in meters) for deterministic offline tests.
    pub fn set_prop_model_half_extents(
        &mut self,
        prop_model_hash: InternedId,
        half_extents: [f32; 3],
    ) {
        self.prop_model_bounds.insert(prop_model_hash, half_extents);
        self.prop_model_min_max.insert(
            prop_model_hash,
            (
                [-half_extents[0].abs(), -half_extents[1].abs(), -half_extents[2].abs()],
                [half_extents[0].abs(), half_extents[1].abs(), half_extents[2].abs()],
            ),
        );
    }

    /// Register synthetic asymmetric prop `(min, max)` local bounds (in meters) for offline
    /// pivot-compensation and `export_rig_calibration` tests.
    pub fn set_prop_model_min_max(
        &mut self,
        prop_model_hash: InternedId,
        min_local: [f32; 3],
        max_local: [f32; 3],
    ) {
        let he = [
            0.5 * (max_local[0] - min_local[0]).abs(),
            0.5 * (max_local[1] - min_local[1]).abs(),
            0.5 * (max_local[2] - min_local[2]).abs(),
        ];
        self.prop_model_bounds.insert(prop_model_hash, he);
        self.prop_model_min_max
            .insert(prop_model_hash, (min_local, max_local));
    }

    pub fn set_online_session_active(&mut self, active: bool) {
        self.online_session_active = active;
    }

    pub fn trigger_prompt_completed(&mut self, prompt_id: u64) {
        self.completed_prompts.push(prompt_id);
    }

    pub fn player_cash_cents(&self) -> i32 {
        self.player_cash_cents
    }
    pub fn spawn_actor(
        &mut self,
        actor_seed: u64,
        root: TransformPod,
        skeleton: SkeletonMetrics,
        is_player: bool,
    ) -> EntityHandle {
        self.next_raw_id += 1;
        let handle = EntityHandle::new(self.next_raw_id, 1);
        let flags = if is_player {
            self.player_handle = handle;
            ActorStateFlags::IS_PLAYER
        } else {
            ActorStateFlags::empty()
        };
        let ground_normal = self.effective_ground_normal();
        self.actors.insert(
            handle.raw,
            ActorSnapshot {
                handle,
                actor_seed,
                archetype_hash: 0x1000,
                root,
                velocity: [0.0, 0.0, 0.0],
                ground_normal,
                skeleton,
                bone_slice: (0, 0),
                pre_ik_bone_slice: (0, 0),
                calibrated_hands: [None, None],
                flags,
                wearables: WearableFlags::empty(),
                outfit_hash: 0,
                health_norm: 1.0,
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
                interior_id: 0,
                active_weapon_hash: 0,
                anatomy_key: AnatomyIdentityKey::default(),
            },
        );
        handle
    }

    pub fn despawn_actor(&mut self, handle: EntityHandle) -> bool {
        if let Some(existing) = self.actors.get(&handle.raw) {
            if existing.handle.gen == handle.gen {
                self.actors.remove(&handle.raw);
                self.attached_props
                    .retain(|&(actor, _, _), _| actor != handle);
                return true;
            }
        }
        false
    }

    /// Re-allocate an existing raw slot with an incremented generation to simulate pool recycling.
    pub fn recycle_actor_slot(
        &mut self,
        raw: u32,
        actor_seed: u64,
        root: TransformPod,
        skeleton: SkeletonMetrics,
    ) -> EntityHandle {
        let next_gen = self
            .actors
            .get(&raw)
            .map(|a| a.handle.gen.saturating_add(1))
            .unwrap_or(2);
        let handle = EntityHandle::new(raw, next_gen);
        self.actors.insert(
            raw,
            ActorSnapshot {
                handle,
                actor_seed,
                archetype_hash: 0x1000,
                root,
                velocity: [0.0, 0.0, 0.0],
                ground_normal: self.effective_ground_normal(),
                skeleton,
                bone_slice: (0, 0),
                pre_ik_bone_slice: (0, 0),
                calibrated_hands: [None, None],
                flags: ActorStateFlags::empty(),
                wearables: WearableFlags::empty(),
                outfit_hash: 0,
                health_norm: 1.0,
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
                interior_id: 0,
                active_weapon_hash: 0,
                anatomy_key: AnatomyIdentityKey::default(),
            },
        );
        handle
    }

    pub fn set_ground_normal(&mut self, normal: [f32; 3]) {
        let len = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if len > 1e-5 {
            let unit = [normal[0] / len, normal[1] / len, normal[2] / len];
            self.ground_normal_override = Some(unit);
            for actor in self.actors.values_mut() {
                actor.ground_normal = unit;
            }
        }
    }

    pub fn set_ground_z(&mut self, z: f32) {
        self.ground_z = z;
    }

    pub fn set_ground_missing(&mut self, missing: bool) {
        self.ground_missing = missing;
    }

    pub fn add_obstruction(&mut self, min: [f32; 3], max: [f32; 3], entity: Option<EntityHandle>) {
        self.obstructions.push(StubObstructionBox { min, max, entity });
    }

    pub fn clear_obstructions(&mut self) {
        self.obstructions.clear();
    }

    pub fn recorded_calls(&self) -> &[RecordedNativeCall] {
        &self.recorded_calls
    }

    pub fn active_outfits(&self) -> &BTreeMap<u64, (EntityHandle, SceneInstanceId)> {
        &self.active_outfits
    }

    pub fn active_cameras(&self) -> &BTreeMap<SceneInstanceId, CinematicCameraParams> {
        &self.active_cameras
    }

    fn effective_ground_normal(&self) -> [f32; 3] {
        self.ground_normal_override.unwrap_or([0.0, 0.0, 1.0])
    }

    fn ray_aabb_hit(
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        box_: &StubObstructionBox,
    ) -> Option<SurfaceHit> {
        let mut t_min = 0.0f32;
        let mut t_max = max_dist;
        let mut hit_normal = [0.0f32; 3];

        for axis in 0..3 {
            let o = origin[axis];
            let d = dir[axis];
            let b_min = box_.min[axis];
            let b_max = box_.max[axis];

            if d.abs() < 1e-6 {
                if o < b_min || o > b_max {
                    return None;
                }
            } else {
                let inv_d = 1.0 / d;
                let mut t1 = (b_min - o) * inv_d;
                let mut t2 = (b_max - o) * inv_d;
                let mut n_sign = -1.0f32;
                if t1 > t2 {
                    core::mem::swap(&mut t1, &mut t2);
                    n_sign = 1.0;
                }
                if t1 > t_min {
                    t_min = t1;
                    hit_normal = [0.0; 3];
                    hit_normal[axis] = n_sign;
                }
                if t2 < t_max {
                    t_max = t2;
                }
                if t_min > t_max {
                    return None;
                }
            }
        }

        if t_min < 0.0 || t_min > max_dist {
            return None;
        }
        Some(SurfaceHit {
            position: [
                origin[0] + dir[0] * t_min,
                origin[1] + dir[1] * t_min,
                origin[2] + dir[2] * t_min,
            ],
            normal: hit_normal,
            distance: t_min,
            hit_entity: box_.entity,
        })
    }
}

impl Rage9NativeOps for StubNativeOps {
    fn capabilities(&self) -> BridgeCapabilities {
        BridgeCapabilities {
            live: self.live_capabilities(),
            ..planned_rage9_capabilities()
        }
    }

    fn is_entity_valid(&self, handle: EntityHandle) -> bool {
        handle.is_valid()
            && (self
                .actors
                .get(&handle.raw)
                .is_some_and(|a| a.handle.gen == handle.gen)
                || self
                    .vehicles
                    .get(&handle.raw)
                    .is_some_and(|v| v.handle.gen == handle.gen))
    }

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
        out.clear_in_place();
        out.tick = tick;
        out.delta_sec = 1.0 / 60.0;
        out.sim_time_sec = (tick as f64) * (out.delta_sec as f64);
        out.player_handle = self.player_handle;
        for actor in self.actors.values_mut() {
            let bones = default_biped_bones(actor.root, actor.skeleton);
            let start = out.bones.len() as u32;
            let len = bones.len() as u16;
            out.bones.extend(bones);
            actor.bone_slice = (start, len);
            out.actors.push(actor.clone());
        }
        for v in self.vehicles.values() {
            out.vehicles.push(v.clone());
        }
        out.loaded_anim_dicts
            .extend(self.stream_ledger.iter_loaded_of_kind(StreamResourceKind::AnimDict));
        let mut last_prop_seq = 0u64;
        for _ in 0..self.attached_props.len() {
            let Some((&(actor, _, _), prop)) = self
                .attached_props
                .iter()
                .filter(|(_, p)| p.attached_seq > last_prop_seq)
                .min_by_key(|(_, p)| p.attached_seq)
            else {
                break;
            };
            last_prop_seq = prop.attached_seq;
            if let Some((min, max)) = prop.bounds_min_max {
                out.attached_props
                    .push(AttachedPropSnapshot::from_min_max(
                        actor,
                        prop.prop_hash,
                        prop.bone_id,
                        min,
                        max,
                    ));
            } else if let Some(half_extents) = prop.bounds_half_extents {
                out.attached_props
                    .push(AttachedPropSnapshot::from_half_extents(
                        actor,
                        prop.prop_hash,
                        prop.bone_id,
                        half_extents,
                    ));
            }
        }
    }

    fn request_anim_dict(&mut self, dict: AnimDictHash) {
        let kind = StreamResourceKind::AnimDict;
        if !self.stream_ledger.request(kind, dict, None, 0) {
            return;
        }
        self.stream_ledger.set_status(kind, dict, AnimDictStatus::Loaded);
        self.recorded_calls
            .push(RecordedNativeCall::RequestAnimDict(dict));
    }

    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
        self.stream_ledger.status(StreamResourceKind::AnimDict, dict)
    }

    fn release_anim_dict(&mut self, dict: AnimDictHash) {
        if !self.stream_ledger.release(StreamResourceKind::AnimDict, dict) {
            return;
        }
        self.recorded_calls
            .push(RecordedNativeCall::ReleaseAnimDict(dict));
    }

    fn alloc_outfit_snapshot(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
    ) -> Option<OutfitPoolHandle> {
        self.next_outfit_id = self.next_outfit_id.saturating_add(1);
        let handle = OutfitPoolHandle(self.next_outfit_id);
        self.active_outfits.insert(handle.0, (actor, scene));
        self.recorded_calls
            .push(RecordedNativeCall::AllocOutfitSnapshot {
                actor,
                scene,
                handle,
            });
        Some(handle)
    }

    fn restore_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool {
        let removed = self.active_outfits.remove(&handle.0).is_some();
        self.recorded_calls
            .push(RecordedNativeCall::RestoreOutfitSnapshot(handle));
        removed
    }

    fn free_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool {
        let removed = self.active_outfits.remove(&handle.0).is_some();
        self.recorded_calls
            .push(RecordedNativeCall::FreeOutfitSnapshot(handle));
        removed
    }

    fn set_pairwise_no_collision(&mut self, a: EntityHandle, b: EntityHandle, suppress: bool) {
        self.recorded_calls
            .push(RecordedNativeCall::SetPairwiseNoCollision { a, b, suppress });
    }

    fn set_ambient_ai_lock(&mut self, actor: EntityHandle, locked: bool) {
        self.recorded_calls
            .push(RecordedNativeCall::SetAmbientAiLock { actor, locked });
    }

    fn set_kinematic_scene_shell(
        &mut self,
        actor: EntityHandle,
        enabled: bool,
        disable_native_ik: bool,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetKinematicSceneShell {
                actor,
                enabled,
                disable_native_ik,
            });
    }

    fn extract_from_scenario(
        &mut self,
        actor: EntityHandle,
        step_out_pos: Option<[f32; 3]>,
        heading_rad: f32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::ExtractFromScenario {
                actor,
                step_out_pos,
                heading_rad,
            });
    }

    fn reserve_anchor(&mut self, anchor_id: u64, scene: Option<SceneInstanceId>) -> bool {
        match scene {
            Some(sid) => {
                self.reserved_anchors.insert(anchor_id, sid);
            }
            None => {
                self.reserved_anchors.remove(&anchor_id);
            }
        }
        self.recorded_calls
            .push(RecordedNativeCall::ReserveAnchor { anchor_id, scene });
        true
    }

    fn navigate_to_anchor(
        &mut self,
        actor: EntityHandle,
        target_world: [f32; 3],
        heading_rad: f32,
        stop_radius_m: f32,
        speed_mps: f32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::NavigateToAnchor {
                actor,
                target_world,
                heading_rad,
                stop_radius_m,
                speed_mps,
            });
    }

    fn cancel_navigation(&mut self, actor: EntityHandle) {
        self.recorded_calls
            .push(RecordedNativeCall::CancelNavigation(actor));
    }

    fn play_layered_clip(&mut self, params: LayeredClipParams) {
        self.recorded_calls
            .push(RecordedNativeCall::PlayLayeredClip(params));
    }

    fn stop_layered_clip(&mut self, actor: EntityHandle, bone_mask: InternedId, blend_out_sec: f32) {
        self.recorded_calls
            .push(RecordedNativeCall::StopLayeredClip {
                actor,
                bone_mask,
                blend_out_sec,
            });
    }

    fn set_two_bone_ik_pin(
        &mut self,
        actor: EntityHandle,
        limb: LimbSlot,
        target_world: [f32; 3],
        pole_world: [f32; 3],
        weight: f32,
    ) -> OpOutcome {
        if !self.records(Capability::SkeletonPose) {
            return OpOutcome::Unsupported;
        }
        self.recorded_calls
            .push(RecordedNativeCall::SetTwoBoneIkPin {
                actor,
                limb,
                target_world,
                pole_world,
                weight,
            });
        OpOutcome::Applied
    }

    fn set_six_dof_effector(&mut self, params: SixDofEffectorParams) -> OpOutcome {
        if !self.records(Capability::SkeletonPose) {
            return OpOutcome::Unsupported;
        }
        self.recorded_calls
            .push(RecordedNativeCall::SetSixDofEffector(params));
        OpOutcome::Applied
    }

    fn set_pelvis_offset(
        &mut self,
        actor: EntityHandle,
        delta_world: [f32; 3],
        weight: f32,
    ) -> OpOutcome {
        if !self.records(Capability::SkeletonPose) {
            return OpOutcome::Unsupported;
        }
        self.recorded_calls
            .push(RecordedNativeCall::SetPelvisOffset {
                actor,
                delta_world,
                weight,
            });
        OpOutcome::Applied
    }

    fn set_euphoria_stiffness(
        &mut self,
        actor: EntityHandle,
        body_part_mask: u32,
        stiffness: f32,
        damping: f32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetEuphoriaStiffness {
                actor,
                body_part_mask,
                stiffness,
                damping,
            });
    }

    fn set_gaze_target(&mut self, actor: EntityHandle, target_world: [f32; 3], weight: f32) {
        self.recorded_calls.push(RecordedNativeCall::SetGazeTarget {
            actor,
            target_world,
            weight,
        });
    }

    fn set_facial_expression(
        &mut self,
        actor: EntityHandle,
        expression: InternedId,
        weight: f32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetFacialExpression {
                actor,
                expression,
                weight,
            });
    }

    fn set_playback_rate(&mut self, actor: EntityHandle, bone_mask: InternedId, rate: f32) {
        self.recorded_calls
            .push(RecordedNativeCall::SetPlaybackRate {
                actor,
                bone_mask,
                rate,
            });
    }

    fn apply_bone_pose_overrides(
        &mut self,
        actor: EntityHandle,
        clip_hash: AnimClipHash,
        bone_mask: InternedId,
        additive: bool,
        weight: f32,
        overrides: &[BonePoseOverride],
    ) -> OpOutcome {
        if !self.records(Capability::SkeletonPose) {
            return OpOutcome::Unsupported;
        }
        self.recorded_calls
            .push(RecordedNativeCall::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight,
                overrides: overrides.to_vec(),
            });
        OpOutcome::Applied
    }

    fn attach_prop(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
        bone_id: u16,
        offset_local: [f32; 3],
        rotation_local_euler_deg: [f32; 3],
    ) {
        let bounds_min_max = self
            .prop_model_min_max
            .get(&prop_model_hash)
            .copied()
            .filter(|(min, max)| {
                min.iter().all(|v| v.is_finite())
                    && max.iter().all(|v| v.is_finite())
                    && max[0] >= min[0]
                    && max[1] >= min[1]
                    && max[2] >= min[2]
                    && {
                        let sum = (max[0] - min[0]) + (max[1] - min[1]) + (max[2] - min[2]);
                        sum.is_finite() && sum > 1e-4 && sum < 50.0
                    }
            });
        let bounds_half_extents = bounds_min_max
            .map(|(min, max)| {
                [
                    0.5 * (max[0] - min[0]),
                    0.5 * (max[1] - min[1]),
                    0.5 * (max[2] - min[2]),
                ]
            })
            .or_else(|| {
                self.prop_model_bounds
                    .get(&prop_model_hash)
                    .copied()
                    .filter(|he| {
                        he.iter().all(|v| v.is_finite() && *v >= 0.0) && {
                            let extent_sum = 2.0 * (he[0] + he[1] + he[2]);
                            extent_sum.is_finite() && extent_sum > 1e-4 && extent_sum < 50.0
                        }
                    })
            });
        self.attached_prop_seq = self.attached_prop_seq.saturating_add(1);
        self.attached_props.insert(
            (actor, scene, prop_model_hash),
            StubAttachedProp {
                prop_hash: prop_model_hash,
                bone_id,
                bounds_half_extents,
                bounds_min_max,
                attached_seq: self.attached_prop_seq,
            },
        );
        self.recorded_calls.push(RecordedNativeCall::AttachProp {
            actor,
            scene,
            prop_model_hash,
            bone_id,
            offset_local,
            rotation_local_euler_deg,
        });
    }

    fn detach_prop(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
    ) {
        self.attached_props
            .remove(&(actor, scene, prop_model_hash));
        self.recorded_calls.push(RecordedNativeCall::DetachProp {
            actor,
            scene,
            prop_model_hash,
        });
    }

    fn trigger_witness_alert(
        &mut self,
        witness: EntityHandle,
        subject: EntityHandle,
        tag: InternedId,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::TriggerWitnessAlert {
                witness,
                subject,
                tag,
            });
    }

    fn trigger_audio_cue(&mut self, actor: EntityHandle, cue: InternedId, volume: f32) {
        self.recorded_calls
            .push(RecordedNativeCall::TriggerAudioCue { actor, cue, volume });
    }

    fn swap_variation(&mut self, actor: EntityHandle, slot: u16, drawable: i32, texture: i32) {
        self.recorded_calls
            .push(RecordedNativeCall::SwapVariation {
                actor,
                slot,
                drawable,
                texture,
            });
    }

    fn set_garment_state(
        &mut self,
        actor: EntityHandle,
        slot: u8,
        state: u8,
        drawable: i32,
        texture: i32,
        thickness_mm: f32,
    ) -> OpOutcome {
        if !self.records(Capability::GarmentState) {
            return OpOutcome::Unsupported;
        }
        self.recorded_calls
            .push(RecordedNativeCall::SetGarmentState {
                actor,
                slot,
                state,
                drawable,
                texture,
                thickness_mm,
            });
        OpOutcome::Applied
    }

    fn apply_garment_action(
        &mut self,
        actor: EntityHandle,
        slot_id: u8,
        state_id: u8,
        action: GarmentActionKind,
        thickness_mm: f32,
    ) -> OpOutcome {
        if !self.records(Capability::GarmentCategory) {
            return OpOutcome::Unsupported;
        }
        self.recorded_calls
            .push(RecordedNativeCall::ApplyGarmentAction {
                actor,
                slot_id,
                state_id,
                action,
                thickness_mm,
            });
        OpOutcome::Applied
    }

    fn reset_actor_cloth(&mut self, actor: EntityHandle) {
        self.recorded_calls
            .push(RecordedNativeCall::ResetActorCloth { actor });
    }

    fn set_ped_ik_control(
        &mut self,
        actor: EntityHandle,
        disable_leg_ik: bool,
        disable_torso_ik: bool,
        disable_head_ik: bool,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetPedIkControl {
                actor,
                disable_leg_ik,
                disable_torso_ik,
                disable_head_ik,
            });
    }

    fn inject_cloth_colliders(
        &mut self,
        target_actor: EntityHandle,
        source_actor: EntityHandle,
        capsules: &[ClothColliderCapsule],
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::InjectClothColliders {
                target_actor,
                source_actor,
                capsules: capsules.to_vec(),
            });
    }

    fn set_euphoria_velocity_handoff(
        &mut self,
        actor: EntityHandle,
        stiffness: f32,
        bone_velocities: &[(u16, [f32; 3], [f32; 3])],
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetEuphoriaVelocityHandoff {
                actor,
                stiffness,
                bone_velocities: bone_velocities.to_vec(),
            });
    }

    fn set_wearable_prop(
        &mut self,
        actor: EntityHandle,
        wearable: WearableFlags,
        equipped: bool,
        prop_hash: InternedId,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetWearableProp {
                actor,
                wearable,
                equipped,
                prop_hash,
            });
    }

    fn set_lethal_interception(
        &mut self,
        actor: EntityHandle,
        enabled: bool,
        floor_health_norm: f32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetLethalInterception {
                actor,
                enabled,
                floor_health_norm,
            });
    }

    fn set_bidirectional_pacify(
        &mut self,
        a: EntityHandle,
        b: EntityHandle,
        pacified: bool,
        clear_combat: bool,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetBidirectionalPacify {
                a,
                b,
                pacified,
                clear_combat,
            });
    }

    fn set_cinematic_camera(&mut self, params: CinematicCameraParams) {
        self.active_cameras.insert(params.scene, params);
        self.recorded_calls
            .push(RecordedNativeCall::SetCinematicCamera(params));
    }

    fn clear_cinematic_camera(&mut self, scene: SceneInstanceId, blend_out_sec: f32) {
        self.active_cameras.remove(&scene);
        self.recorded_calls
            .push(RecordedNativeCall::ClearCinematicCamera {
                scene,
                blend_out_sec,
            });
    }

    fn set_first_person_head_visibility(
        &mut self,
        actor: EntityHandle,
        visible: bool,
        near_clip_m: f32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetFirstPersonHeadVisibility {
                actor,
                visible,
                near_clip_m,
            });
    }

    fn inject_game_event(
        &mut self,
        event_hash: u32,
        source_actor: Option<EntityHandle>,
        target_actor: Option<EntityHandle>,
        world_pos: [f32; 3],
        radius_m: f32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::InjectGameEvent {
                event_hash,
                source_actor,
                target_actor,
                world_pos,
                radius_m,
            });
    }

    fn set_actor_root_transform(
        &mut self,
        actor: EntityHandle,
        position: [f32; 3],
        rotation: [f32; 4],
        no_offset: bool,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetActorRootTransform {
                actor,
                position,
                rotation,
                no_offset,
            });
    }

    fn suppress_game_controls(&mut self, all: bool, action_hashes: &[u32]) {
        self.recorded_calls
            .push(RecordedNativeCall::SuppressGameControls {
                all,
                action_hashes: action_hashes.to_vec(),
            });
    }

    fn sync_native_prompt(
        &mut self,
        prompt_id: u64,
        control_action_hash: u32,
        label: &str,
        mode: u8,
        hold_ms: u32,
        target_entity: Option<EntityHandle>,
        group_id: u64,
        tab_index: u8,
        visible: bool,
        enabled: bool,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SyncNativePrompt {
                prompt_id,
                control_action_hash,
                label: label.to_string(),
                mode,
                hold_ms,
                target_entity,
                group_id,
                tab_index,
                visible,
                enabled,
            });
    }

    fn remove_native_prompt(&mut self, prompt_id: u64) {
        self.recorded_calls
            .push(RecordedNativeCall::RemoveNativePrompt { prompt_id });
    }

    fn raycast_surface(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        ignore: &[EntityHandle],
    ) -> Option<SurfaceHit> {
        let mut best: Option<SurfaceHit> = None;

        for obs in &self.obstructions {
            if let Some(ent) = obs.entity {
                if ignore.contains(&ent) {
                    continue;
                }
            }
            if let Some(hit) = Self::ray_aabb_hit(origin, dir, max_dist, obs) {
                if best.is_none_or(|b| hit.distance < b.distance) {
                    best = Some(hit);
                }
            }
        }

        if !self.ground_missing && dir[2] < -1e-5 {
            let t = (self.ground_z - origin[2]) / dir[2];
            if t >= 0.0 && t <= max_dist && best.is_none_or(|b| t < b.distance) {
                best = Some(SurfaceHit {
                    position: [origin[0] + dir[0] * t, origin[1] + dir[1] * t, self.ground_z],
                    normal: self.effective_ground_normal(),
                    distance: t,
                    hit_entity: None,
                });
            }
        }

        best
    }

    fn probe_world_batch(&self, requests: &[WorldProbeRequest]) -> Vec<Option<WorldProbeHit>> {
        let mut out = Vec::with_capacity(requests.len());
        for req in requests {
            if !req.start.iter().all(|v| v.is_finite()) || !req.end.iter().all(|v| v.is_finite()) {
                out.push(None);
                continue;
            }
            let radius = match req.shape {
                WorldProbeShape::Ray => 0.0,
                WorldProbeShape::SweptSphere { radius_m }
                    if radius_m.is_finite() && radius_m >= 0.0 =>
                {
                    radius_m
                }
                WorldProbeShape::SweptSphere { .. } => {
                    out.push(None);
                    continue;
                }
            };
            let dx = req.end[0] - req.start[0];
            let dy = req.end[1] - req.start[1];
            let dz = req.end[2] - req.start[2];
            let max_dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if !max_dist.is_finite() || max_dist <= 1e-6 {
                out.push(None);
                continue;
            }
            let dir = [dx / max_dist, dy / max_dist, dz / max_dist];
            let mut best: Option<WorldProbeHit> = None;

            for obs in &self.obstructions {
                if let Some(ent) = obs.entity {
                    if req.ignore.contains(&ent) {
                        continue;
                    }
                }
                let kind = match obs.entity {
                    Some(h) if self.actors.contains_key(&h.raw) => ProbeEntityKind::Ped,
                    Some(h) if self.vehicles.contains_key(&h.raw) => ProbeEntityKind::Vehicle,
                    Some(_) => ProbeEntityKind::Object,
                    None => ProbeEntityKind::StaticWorld,
                };
                let mask_ok = match kind {
                    ProbeEntityKind::StaticWorld => req.mask.intersects(WorldProbeMask::WORLD),
                    ProbeEntityKind::Vehicle => req.mask.intersects(WorldProbeMask::VEHICLES),
                    ProbeEntityKind::Ped => req.mask.intersects(WorldProbeMask::PEDS),
                    ProbeEntityKind::Object => req.mask.intersects(WorldProbeMask::OBJECTS),
                    ProbeEntityKind::Unknown => true,
                };
                if !mask_ok {
                    continue;
                }
                let mut inflated = *obs;
                if radius > 0.0 {
                    for k in 0..3 {
                        inflated.min[k] -= radius;
                        inflated.max[k] += radius;
                    }
                }
                if let Some(hit) = Self::ray_aabb_hit(req.start, dir, max_dist, &inflated) {
                    if best.is_none_or(|b| hit.distance < b.distance) {
                        let entity_transform = hit.hit_entity.and_then(|h| {
                            self.actors
                                .get(&h.raw)
                                .map(|a| a.root)
                                .or_else(|| self.vehicles.get(&h.raw).map(|v| v.root))
                        });
                        best = Some(WorldProbeHit {
                            position: hit.position,
                            normal: hit.normal,
                            distance: hit.distance,
                            hit_entity: hit.hit_entity,
                            entity_kind: kind,
                            entity_transform,
                            material_hash: 0,
                        });
                    }
                }
            }

            if req.mask.intersects(WorldProbeMask::WORLD)
                && !self.ground_missing
                && dir[2] < -1e-5
            {
                let target_z = self.ground_z + radius;
                let t = (target_z - req.start[2]) / dir[2];
                if t >= 0.0 && t <= max_dist && best.is_none_or(|b| t < b.distance) {
                    best = Some(WorldProbeHit {
                        position: [
                            req.start[0] + dir[0] * t,
                            req.start[1] + dir[1] * t,
                            self.ground_z,
                        ],
                        normal: self.effective_ground_normal(),
                        distance: t,
                        hit_entity: None,
                        entity_kind: ProbeEntityKind::StaticWorld,
                        entity_transform: None,
                        material_hash: 0,
                    });
                }
            }

            out.push(best);
        }
        out
    }

    fn is_online_session_active(&mut self) -> bool {
        self.online_session_active
    }

    fn probe_session(&mut self) -> SessionProbe {
        // The headless stub is its own world: its answer is definitive.
        if self.online_session_active {
            SessionProbe::Online
        } else {
            SessionProbe::SinglePlayer
        }
    }

    fn export_rig_calibration(
        &mut self,
        actor_raw: u32,
        prop_models: &[String],
    ) -> Result<RigCalibration, String> {
        let actor_opt = if actor_raw != 0 {
            self.actors.get(&actor_raw)
        } else {
            self.actors
                .get(&self.player_handle.raw)
                .or_else(|| self.actors.values().next())
        };
        let resolved_actor_raw = actor_opt
            .map(|a| a.handle.raw)
            .unwrap_or(if actor_raw != 0 { actor_raw } else { self.player_handle.raw });
        let ped_model_hash = actor_opt.map_or(0, |a| a.archetype_hash);
        let skel = actor_opt.map_or_else(SkeletonMetrics::preset_average, |a| a.skeleton);
        let snap = build_synthetic_biped_skeleton_snapshot(resolved_actor_raw as i32, skel);
        let mut prop_geometries = Vec::new();
        for model_name in prop_models {
            let trimmed = model_name.trim();
            if trimmed.is_empty() {
                continue;
            }
            let canon_hash = backlot_bridge::hash_canonical_str(trimmed);
            let model_joaat = crate::rdr2_natives::joaat(trimmed);
            let dims = self
                .prop_model_min_max
                .get(&canon_hash)
                .or_else(|| self.prop_model_min_max.get(&u64::from(model_joaat)))
                .copied()
                .or_else(|| {
                    self.prop_model_bounds
                        .get(&canon_hash)
                        .or_else(|| self.prop_model_bounds.get(&u64::from(model_joaat)))
                        .map(|he| {
                            (
                                [-he[0].abs(), -he[1].abs(), -he[2].abs()],
                                [he[0].abs(), he[1].abs(), he[2].abs()],
                            )
                        })
                });
            if let Some((min, max)) = dims {
                prop_geometries.push(PropGeometry::from_min_max(trimmed, model_joaat, min, max));
            }
        }
        Ok(build_rig_calibration_from_snapshot(
            &snap,
            &BoneIdMap::gta5_canonical(),
            &RetargetRigProfile::rage9_biped_v1(),
            "stub_canonical",
            "stub",
            resolved_actor_raw,
            ped_model_hash,
            &[],
            prop_geometries,
        ))
    }

    fn stream_resource_status(
        &self,
        kind: StreamResourceKind,
        hash: u64,
    ) -> StreamResourceStatus {
        match kind {
            StreamResourceKind::AnimDict => self.anim_dict_status(hash),
            StreamResourceKind::Model | StreamResourceKind::PtfxAsset => {
                self.stream_ledger.status(kind, hash)
            }
        }
    }

    fn register_anim_names(
        &mut self,
        dict_names: &[(AnimDictHash, String)],
        _clip_names: &[(AnimClipHash, String)],
    ) {
        for (h, name) in dict_names {
            self.stream_ledger
                .register_name(StreamResourceKind::AnimDict, *h, name.clone());
        }
    }

    fn register_prop_names(&mut self, prop_names: &[(InternedId, String)]) {
        for (h, name) in prop_names {
            self.stream_ledger
                .register_name(StreamResourceKind::Model, *h, name.clone());
        }
    }

    fn request_stream_asset(&mut self, kind: StreamResourceKind, hash: u64, name: Option<&str>) {
        if kind == StreamResourceKind::AnimDict {
            self.request_anim_dict(hash);
            return;
        }
        if !self.stream_ledger.request(kind, hash, name, 0) {
            return;
        }
        self.stream_ledger
            .set_status(kind, hash, StreamResourceStatus::Loaded);
        self.recorded_calls.push(RecordedNativeCall::RequestStreamAsset {
            kind,
            hash,
            name: name.map(str::to_string),
        });
    }

    fn release_stream_asset(&mut self, kind: StreamResourceKind, hash: u64) {
        if kind == StreamResourceKind::AnimDict {
            self.release_anim_dict(hash);
            return;
        }
        if !self.stream_ledger.release(kind, hash) {
            return;
        }
        self.recorded_calls
            .push(RecordedNativeCall::ReleaseStreamAsset { kind, hash });
    }

    fn drain_completed_prompts(&mut self) -> Vec<u64> {
        core::mem::take(&mut self.completed_prompts)
    }

    fn invoke_raw_native(&mut self, hash: u64, args: &[u64]) {
        self.recorded_calls.push(RecordedNativeCall::InvokeRawNative {
            hash,
            args: args.to_vec(),
        });
    }

    fn set_entity_health(&mut self, entity: EntityHandle, health: f32) {
        if let Some(a) = self.actors.get_mut(&entity.raw) {
            a.health_norm = (health / 100.0).clamp(0.0, 1.0);
        } else if let Some(v) = self.vehicles.get_mut(&entity.raw) {
            v.health_norm = (health / 100.0).clamp(0.0, 1.0);
        }
        self.recorded_calls
            .push(RecordedNativeCall::SetEntityHealth { entity, health });
    }

    fn set_entity_invincible(&mut self, entity: EntityHandle, invincible: bool) {
        self.recorded_calls
            .push(RecordedNativeCall::SetEntityInvincible { entity, invincible });
    }

    fn set_entity_frozen(&mut self, entity: EntityHandle, frozen: bool) {
        self.recorded_calls
            .push(RecordedNativeCall::SetEntityFrozen { entity, frozen });
    }

    fn set_entity_visible(&mut self, entity: EntityHandle, visible: bool, network_flag: bool) {
        self.recorded_calls
            .push(RecordedNativeCall::SetEntityVisible {
                entity,
                visible,
                network_flag,
            });
    }

    fn delete_entity(&mut self, entity: EntityHandle) {
        self.despawn_actor(entity);
        self.vehicles.remove(&entity.raw);
        self.recorded_calls
            .push(RecordedNativeCall::DeleteEntity { entity });
    }

    fn give_weapon(
        &mut self,
        ped: EntityHandle,
        weapon_hash: u32,
        ammo: i32,
        equip_now: bool,
    ) -> bool {
        self.recorded_calls.push(RecordedNativeCall::GiveWeapon {
            ped,
            weapon_hash,
            ammo,
            equip_now,
        });
        true
    }

    fn remove_all_weapons(&mut self, ped: EntityHandle) {
        self.recorded_calls
            .push(RecordedNativeCall::RemoveAllWeapons { ped });
    }

    fn set_wanted_level(&mut self, level: u8) {
        self.recorded_calls
            .push(RecordedNativeCall::SetWantedLevel { level });
    }

    fn clear_ped_tasks_ex(&mut self, ped: EntityHandle, immediately: bool) {
        self.recorded_calls
            .push(RecordedNativeCall::ClearPedTasksEx { ped, immediately });
    }

    fn set_ped_ragdoll(&mut self, ped: EntityHandle, duration_ms: i32, ragdoll_type: i32) {
        self.recorded_calls.push(RecordedNativeCall::SetPedRagdoll {
            ped,
            duration_ms,
            ragdoll_type,
        });
    }

    fn set_core_meter(&mut self, ped: EntityHandle, core_index: u8, value: f32) {
        self.recorded_calls.push(RecordedNativeCall::SetCoreMeter {
            ped,
            core_index,
            value,
        });
    }

    fn spawn_vehicle_at(
        &mut self,
        model_hash: u32,
        _model_name: Option<&str>,
        pos: [f32; 3],
        heading_deg: f32,
    ) -> Option<EntityHandle> {
        self.next_raw_id = self.next_raw_id.saturating_add(1);
        let handle = EntityHandle::new(self.next_raw_id, 1);
        let half_yaw = heading_deg.to_radians() * 0.5;
        self.vehicles.insert(
            handle.raw,
            VehicleSnapshot {
                handle,
                model_hash: u64::from(model_hash),
                class_hash: 0,
                root: TransformPod {
                    position: pos,
                    rotation: [0.0, 0.0, half_yaw.sin(), half_yaw.cos()],
                },
                velocity: [0.0, 0.0, 0.0],
                bounds_half_extents: [1.0, 2.2, 0.9],
                seat_count: 4,
                occupants: Vec::new(),
                engine_running: true,
                locked: false,
                health_norm: 1.0,
                plate_hash: 0,
            },
        );
        self.recorded_calls.push(RecordedNativeCall::SpawnVehicle {
            model_hash,
            position: pos,
            heading_deg,
        });
        Some(handle)
    }

    fn repair_vehicle(&mut self, vehicle: EntityHandle) {
        if let Some(v) = self.vehicles.get_mut(&vehicle.raw) {
            v.health_norm = 1.0;
        }
        self.recorded_calls
            .push(RecordedNativeCall::RepairVehicle { vehicle });
    }

    fn set_vehicle_engine_on(&mut self, vehicle: EntityHandle, on: bool, instant: bool) {
        if let Some(v) = self.vehicles.get_mut(&vehicle.raw) {
            v.engine_running = on;
        }
        self.recorded_calls
            .push(RecordedNativeCall::SetVehicleEngineOn {
                vehicle,
                on,
                instant,
            });
    }

    fn warp_ped_into_vehicle(
        &mut self,
        ped: EntityHandle,
        vehicle: EntityHandle,
        seat_index: i32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::WarpPedIntoVehicle {
                ped,
                vehicle,
                seat_index,
            });
    }

    fn adjust_cash_cents(&mut self, delta_cents: i32) -> i32 {
        self.player_cash_cents = self.player_cash_cents.saturating_add(delta_cents);
        self.recorded_calls
            .push(RecordedNativeCall::AdjustCashCents(delta_cents));
        self.player_cash_cents
    }

    fn set_freecam(
        &mut self,
        enabled: bool,
        position: [f32; 3],
        rotation_deg: [f32; 3],
        fov_deg: f32,
    ) {
        self.recorded_calls.push(RecordedNativeCall::SetFreeCam {
            enabled,
            position,
            rotation_deg,
            fov_deg,
        });
    }

    fn set_time_scale(&mut self, scale: f32) {
        self.recorded_calls
            .push(RecordedNativeCall::SetTimeScale(scale));
    }

    fn set_weather(&mut self, weather_hash: u32) {
        self.recorded_calls
            .push(RecordedNativeCall::SetWeather(weather_hash));
    }

    fn set_clock_time(&mut self, hour: u8, minute: u8, second: u8) {
        self.recorded_calls
            .push(RecordedNativeCall::SetClockTime(hour, minute, second));
    }

    fn trigger_screen_effect(&mut self, name: &str, duration_ms: i32, looped: bool) {
        self.recorded_calls
            .push(RecordedNativeCall::TriggerScreenEffect {
                name: name.to_string(),
                duration_ms,
                looped,
            });
    }

    fn stop_screen_effect(&mut self, name: &str) {
        self.recorded_calls
            .push(RecordedNativeCall::StopScreenEffect {
                name: name.to_string(),
            });
    }

    fn play_direct_clip(
        &mut self,
        actor: EntityHandle,
        dict: AnimDictHash,
        clip: AnimClipHash,
        _blend_in_sec: f32,
        _blend_out_sec: f32,
        _rate: f32,
        _bone_mask: InternedId,
        _looping: bool,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::PlayDirectClip { actor, dict, clip });
    }

    fn stop_direct_clip(&mut self, actor: EntityHandle, _blend_out_sec: f32) {
        self.recorded_calls
            .push(RecordedNativeCall::StopDirectClip { actor });
    }

    fn apply_databinding_op(
        &mut self,
        op: &str,
        path: &str,
        value_str: &str,
        value_bool: bool,
        value_i32: i32,
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::ApplyDatabindingOp {
                op: op.to_string(),
                path: path.to_string(),
                value_str: value_str.to_string(),
                value_bool,
                value_i32,
            });
    }
}

/// The real state [`compute_live_capabilities`] decides from, read by
/// [`Win32Rage9Ops::live_capability_inputs`]. Every field is an observation, never a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveCapabilityInputs {
    /// The backend the ops are attached through.
    pub mode: LiveBackendMode,
    /// The backend has something to call: ScriptHook exports are connected, or the direct
    /// native table holds at least one handler.
    pub backend_attached: bool,
    /// State of the bound safety gate. `None` means no gate is bound, which only happens in
    /// unit tests and offline tools: the live entry point binds the process gate before the
    /// ops are used.
    pub gate: Option<GateState>,
    /// The `crSkeleton` entity-lookup symbol is configured (non-zero address).
    pub skeleton_symbols_configured: bool,
    /// The `crSkeleton` struct layout in use is a verified one.
    pub skeleton_layout_verified: bool,
    /// The `crSkeleton::Update` detour is installed.
    pub skeleton_hook_installed: bool,
    /// The installed detour is allowed to write bones.
    pub skeleton_hook_write_enabled: bool,
    /// The clothing natives a garment category action issues can be called.
    pub garment_natives_resolved: bool,
    /// The shape-test natives a world probe issues can be called.
    pub probe_natives_resolved: bool,
    /// The prompt registration natives can be called.
    pub prompt_natives_resolved: bool,
    /// A present hook that draws custom-body meshes is installed (DX12 only today).
    pub custom_mesh_renderer_ready: bool,
}

impl LiveCapabilityInputs {
    /// A backend with nothing behind it: stub mode, nothing configured, nothing installed.
    pub const DETACHED: Self = Self {
        mode: LiveBackendMode::StubFallback,
        backend_attached: false,
        gate: None,
        skeleton_symbols_configured: false,
        skeleton_layout_verified: false,
        skeleton_hook_installed: false,
        skeleton_hook_write_enabled: false,
        garment_natives_resolved: false,
        probe_natives_resolved: false,
        prompt_natives_resolved: false,
        custom_mesh_renderer_ready: false,
    };
}

/// The live capability set of the Windows backend for a given state.
///
/// Nothing is supported unless natives can reach the game: the backend is attached (not
/// [`LiveBackendMode::StubFallback`]) and the safety gate, when bound, is
/// [`GateState::Confirmed`]. While the gate is `Unknown` or `Tripped` the set is empty.
/// Each further capability then needs its own piece of real state.
/// [`Capability::GarmentState`] is never in the set: this backend has no native that takes a
/// Backlot garment state, so the op only reaches the recording stub.
pub const fn compute_live_capabilities(inputs: LiveCapabilityInputs) -> CapabilitySet {
    let natives_reach_game = !matches!(inputs.mode, LiveBackendMode::StubFallback)
        && inputs.backend_attached
        && matches!(inputs.gate, None | Some(GateState::Confirmed));
    if !natives_reach_game {
        return CapabilitySet::EMPTY;
    }
    let skeleton_pose = inputs.skeleton_symbols_configured
        && inputs.skeleton_layout_verified
        && inputs.skeleton_hook_installed
        && inputs.skeleton_hook_write_enabled;
    CapabilitySet::EMPTY
        .with(Capability::GameCommands)
        .with_if(Capability::SkeletonPose, skeleton_pose)
        .with_if(Capability::GarmentCategory, inputs.garment_natives_resolved)
        .with_if(Capability::CustomBodyDraw, inputs.custom_mesh_renderer_ready)
        .with_if(Capability::WorldProbe, inputs.probe_natives_resolved)
        .with_if(Capability::NativePrompt, inputs.prompt_natives_resolved)
}

/// Execution backend selected for [`Win32Rage9Ops`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveBackendMode {
    /// Offline / pre-attach deterministic stub mode (`StubNativeOps`).
    StubFallback,
    /// Cooperative RAGE script fiber backed by dynamic `ScriptHookRDR2.dll` PE exports.
    ScriptHookRdr2,
    /// Direct RAGE native handler table mode (`LiveNativeHandlerTable` + `NativeCrossmap`).
    DirectRage,
}

/// Script ticks a held actor must go without the scene moving it before its position is taken
/// as the place to hold. Covers the Stage-2 alignment blend, which moves the actor every tick.
const SCENE_HOLD_SETTLE_TICKS: u16 = 12;
/// Horizontal distance from the held position at which a held actor is put back.
const SCENE_HOLD_MAX_DRIFT_M: f32 = 0.06;
/// Heading change from the held heading at which a held actor is put back.
const SCENE_HOLD_MAX_TURN_DEG: f32 = 12.0;
/// Looser distance for an actor playing a native animation task, whose own root motion may
/// legitimately carry it a little. Heading is not checked for these.
const SCENE_HOLD_MAX_DRIFT_NATIVE_ANIM_M: f32 = 0.75;

/// Native teardown that must survive temporary model loss. Resolved pose writes
/// are revoked directly during rig validation and never need replay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SceneRelease {
    Shell,
    AmbientAi,
    Appearance(OutfitPoolHandle),
    StopClip(InternedId, f32),
    Detach(SceneInstanceId, InternedId),
    CancelNavigation,
    EnableIk,
}

/// A failed model probe must suspend writes without erasing the comparison baseline.
#[derive(Debug, Clone, Copy)]
struct PedModel {
    ped: i32,
    known: u32,
    current: u32,
}

/// A non-player scene actor that must stay where the scene put it until the scene releases it.
///
/// The ambient AI lock is applied once, and the game's own scripts (camp companions, scenario
/// points) task a ped again whenever they please. This remembers where the scene left the actor
/// so [`Win32Rage9Ops::enforce_scene_holds`] can put it back.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SceneHold {
    ped: i32,
    /// A Backlot approach walk is in flight; the actor is meant to move.
    navigating: bool,
    /// Ticks since the scene last moved the actor (navigation end, root transform).
    quiet_ticks: u16,
    /// Engine entity coordinates and heading in degrees to hold, once settled.
    anchor: Option<([f32; 3], f32)>,
    /// A native animation task is playing on the actor.
    native_anim_task: bool,
    /// The stand-still task this hold issued is believed to still be on the actor.
    standing: bool,
    /// Times the actor has been put back.
    repins: u32,
}

/// Smallest signed difference between two headings in degrees, in `-180..=180`.
fn heading_delta_deg(a: f32, b: f32) -> f32 {
    (a - b + 180.0).rem_euclid(360.0) - 180.0
}

/// Pending `TASK_PLAY_ANIM` queued while its RDR2 archive dictionary finishes streaming.
#[derive(Debug, Clone)]
struct PendingAnimPlay {
    ped: i32,
    dict: String,
    clip: String,
    blend_in_speed: f32,
    blend_out_speed: f32,
    flags: i32,
    phase: f32,
    retries: u8,
}

/// Pending `CREATE_OBJECT` + `ATTACH_ENTITY_TO_ENTITY` queued while a prop model streams in.
#[derive(Debug, Clone)]
struct PendingPropAttach {
    actor: EntityHandle,
    scene: SceneInstanceId,
    prop_model_hash: InternedId,
    model_joaat: u32,
    bone_id: u16,
    offset_local: [f32; 3],
    rotation_local_euler_deg: [f32; 3],
    retries: u8,
}

/// Live spawned RAGE object currently attached to an actor bone for clean teardown on detach,
/// plus one-shot `MISC::GET_MODEL_DIMENSIONS` `(min, max)` & derived half-extents cached at
/// spawn/attach time.
#[derive(Debug, Clone, Copy)]
struct AttachedLiveProp {
    object_handle: i32,
    model_joaat: u32,
    prop_hash: InternedId,
    /// Canonical bone requested by the scene/caller (e.g. `SKEL_R_HAND` or `PH_R_HAND`).
    bone_id: u16,
    /// Physical canonical socket bone actually attached to in RAGE (e.g. `PH_R_HAND` when
    /// routed from `SKEL_R_HAND`, or `SKEL_R_HAND` when `PH_*` is absent).
    attached_socket_bone_id: u16,
    bounds_half_extents: Option<[f32; 3]>,
    bounds_min_max: Option<([f32; 3], [f32; 3])>,
    attached_seq: u64,
    /// Canonical offset and rotation the prop is currently attached with, as the caller gave them.
    offset_local: [f32; 3],
    rotation_local_euler_deg: [f32; 3],
}

/// What [`Win32Rage9Ops::apply_live_prop_attachment`] resolved and sent to the game.
struct LivePropAttachment {
    attached_socket_bone_id: u16,
    bone_index: i32,
    engine_offset: [f32; 3],
    engine_rot_deg: [f32; 3],
}

/// Default fraction of an out-of-comfort-reach 6-DoF arm deficit shared upstream through the
/// clavicle and `SKEL_Spine3` (see [`LiveSixDofEffector::spine_reach_share`]).
const LIVE_SIX_DOF_ARM_REACH_SHARE: f32 = 0.35;

/// Key `@role:face.*` landmarks sampled per tick into `CachedLiveSkeleton::canonical_bone_indices`
/// (keyed by `backlot_bridge::resolve_bone_id(role)`) for landmark-anchored corridors.
const LIVE_FACIAL_LANDMARK_ROLES: &[&str] = &[
    "@role:face.lip_upper",
    "@role:face.lip_lower",
    "@role:face.jaw",
    "@role:face.lip_corner_l",
    "@role:face.lip_corner_r",
    "@role:face.nose_tip",
];

/// Pre-align a bone's bijective virtual T-pose rest frame (`retarget_obj_rot`) from
/// `crSkeletonData` rest object space into live RAGE entity object space (`+Y` forward):
/// `Q_live_retarget_obj = normalize(rest_root_to_live_root * Q_virt_obj)` (`w >= 0`).
fn live_retarget_obj_rot(rest_root_to_live_root: glam::Quat, b: &LiveRestBone) -> [f32; 4] {
    let q = glam::Quat::from_array(b.retarget_obj_rot);
    if q.is_finite() && q.length_squared() > 1e-8 {
        let mut out = (rest_root_to_live_root * q.normalize()).normalize();
        if out.w < 0.0 {
            out = -out;
        }
        out.to_array()
    } else {
        rest_root_to_live_root.normalize().to_array()
    }
}

#[derive(Debug, Clone)]
struct CachedLiveSkeleton {
    entity_ptr: u64,
    cr_skeleton_ptr: usize,
    transforms_ptr: usize,
    total_bones: u32,
    skel_scale: f32,
    bones_by_engine_id: BTreeMap<u16, LiveRestBone>,
    /// Unified bone table indexed by:
    /// 1. `backlot_bridge::resolve_bone_id(&bone.name)` (all 300+ live `crBoneData::m_Name` bones),
    /// 2. canonical `BoneIdMap` IDs,
    /// 3. raw `engine_bone_id`, and
    /// 4. auto-classified `@role:aux.*` semantic role tokens.
    bones_by_resolved_id: BTreeMap<u16, LiveRestBone>,
    /// Root bone (`SKEL_ROOT`, idx 0) used for translation-only whole-body sway so holsters,
    /// gunbelts, coats, and composite sub-skeletons never detach or float.
    root_bone: Option<LiveRestBone>,
    /// Sibling `SKEL_Spine_Root` bone (RAGE 8 splits `Pelvis` and `Spine_Root` under `SKEL_ROOT`).
    spine_root_bone: Option<LiveRestBone>,
    /// Pre-resolved bone indices for real-time arm-vs-torso/coat/gunbelt self-collision pushout.
    self_collision: SelfCollisionArmIndices,
    /// Pre-resolved `(canonical_bone_id, live_bone_index, live_rest_obj_rot)` tuples for fast per-tick `WorldSnapshot`.
    canonical_bone_indices: Vec<(u16, u16, [f32; 4])>,
    /// Pre-resolved composite parent index for each bone (`0..rest_bones.len()`), accounting for
    /// multi-sub-skeleton attachments so live IK/pelvis offsets conjugate by the exact composite parent.
    composite_parents: Vec<i16>,
    /// Pose-invariant `SkeletonMetrics` derived from rest-pose `crSkeletonData` and optionally
    /// refined via CPU `phBoundComposite` ragdoll capsules.
    rest_metrics: SkeletonMetrics,
    /// One-shot grounded idle boot/ankle heel offset (5 mm quantized) measured directly from
    /// live standing `SKEL_L_Foot`/`SKEL_R_Foot` elevation above RAGE `GET_ENTITY_HEIGHT_ABOVE_GROUND`,
    /// preserved across periodic skeleton cache refreshes so grounding matches exact footwear height.
    calibrated_heel_mm: Option<u16>,
    /// Auto-detected cardinal Z-yaw alignment quaternion (`[x, y, z, w]`) mapping Backlot
    /// canonical `z_up_rh` (`+X = Left`, `-Y = Forward`, `+Z = Up`) into this skeleton's
    /// `crSkeletonData` rest object space.
    canon_to_rest_obj_rot: [f32; 4],
    /// Pre-aligned live entity-space (`+Y` forward) rest local rotation for `SKEL_ROOT`
    /// (`rest_root_to_live_root * root_bone.default_rot`). On retail RDR2 (`default_rot = R_z(π)`,
    /// `canon_to_rest_obj_rot = I`) and on `+Y`-forward rigs (`default_rot = I`,
    /// `canon_to_rest_obj_rot = R_z(π)`), this resolves to `[0, 0, 0, 1]` so full-body clips
    /// containing a `SKEL_ROOT` track always align the ped's visual front with `SET_ENTITY_HEADING`.
    live_root_rest_rot: [f32; 4],
    /// Auto-detected cardinal yaw angle in degrees (`0.0`, `90.0`, `180.0`, `-90.0`) for telemetry.
    canon_to_rest_yaw_deg: f32,
    /// Deterministic 64-bit signature of the live skeleton bone hierarchy & names.
    skeleton_sig_hash: u64,
    /// Equipped upper base-body component hash (for `AnatomyIdentityKey`).
    base_body_upper_hash: u64,
    /// Equipped lower base-body component hash (for `AnatomyIdentityKey`).
    base_body_lower_hash: u64,
    /// Live calibrated hand geometry (`[Left, Right]`) extracted from rest finger + `PH_*` bones.
    calibrated_hands: [Option<CalibratedHandGeometry>; 2],
    cached_at_tick: TickId,
}

impl CachedLiveSkeleton {
    fn identity(&self) -> cr_skeleton_hook::SkeletonIdentity {
        cr_skeleton_hook::SkeletonIdentity {
            entity: self.entity_ptr,
            skeleton: self.cr_skeleton_ptr,
            transforms: self.transforms_ptr,
            count: self.total_bones,
            signature: self.skeleton_sig_hash,
        }
    }

    #[inline]
    fn composite_parent_index(&self, bone: &LiveRestBone) -> i16 {
        self.composite_parents
            .get(bone.bone_index as usize)
            .copied()
            .unwrap_or(bone.parent_index)
    }

    #[inline]
    fn resolve_bone(&self, canon_id: u16, bone_map: &BoneIdMap) -> Option<&LiveRestBone> {
        let eng_id = bone_map.to_engine(CanonicalBoneId(canon_id)).0;
        self.bones_by_resolved_id
            .get(&canon_id)
            .or_else(|| self.bones_by_engine_id.get(&eng_id))
            .or_else(|| self.bones_by_engine_id.get(&canon_id))
    }

    #[inline]
    fn live_retarget_obj_rot_for(&self, bone: &LiveRestBone) -> [f32; 4] {
        let canon_to_rest_q = {
            let q = glam::Quat::from_array(self.canon_to_rest_obj_rot);
            if q.is_finite() && q.length_squared() > 1e-8 {
                q.normalize()
            } else {
                glam::Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT)
            }
        };
        let rest_root_to_live_root = (glam::Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT)
            * canon_to_rest_q.conjugate())
        .normalize();
        live_retarget_obj_rot(rest_root_to_live_root, bone)
    }

    fn resolve_limb_chain(
        &self,
        limb: LimbSlot,
        bone_map: &BoneIdMap,
    ) -> Option<(i16, u16, u16, u16)> {
        let (upper_id, mid_id, end_id) = backlot_bridge::limb_chain_bone_ids(limb);
        let upper = self.resolve_bone(upper_id, bone_map)?;
        let mid = self.resolve_bone(mid_id, bone_map)?;
        let end = self.resolve_bone(end_id, bone_map)?;
        let upper_parent_idx = self.composite_parent_index(upper);
        Some((
            upper_parent_idx,
            upper.bone_index,
            mid.bone_index,
            end.bone_index,
        ))
    }

    fn resolve_pelvis_offset_target(&self, bone_map: &BoneIdMap) -> Option<(u16, i16)> {
        // Route whole-body pelvis offset onto `SKEL_ROOT` when present so RAGE 8 split-pelvis
        // rigs (`SKEL_Spine_Root` sibling of `SKEL_Pelvis`) and composite sub-skeletons
        // (holsters/coats/gunbelts) shift cleanly together, falling back to `SKEL_Pelvis`.
        if let Some(ref rb) = self.root_bone {
            return Some((rb.bone_index, self.composite_parent_index(rb)));
        }
        let pelvis = self.resolve_bone(backlot_bridge::bones::SKEL_PELVIS, bone_map)?;
        Some((pelvis.bone_index, self.composite_parent_index(pelvis)))
    }
}

#[derive(Debug, Clone)]
struct ActiveSkeletonLayerEntry {
    fit: Option<Arc<cr_skeleton::FitReceipt>>,
    bone_mask: InternedId,
    weight: f32,
    owns_full_body_root: bool,
    resolved_layers: Vec<ResolvedPoseLayer>,
    batch: CrSkeletonWriteBatch,
}

#[derive(Debug, Clone)]
struct ActiveActorSkeletonState {
    actor: EntityHandle,
    cr_skeleton_ptr: usize,
    expected_bone_count: u16,
    skel_scale: f32,
    self_collision: SelfCollisionArmIndices,
    canonical_sample_bones: Vec<(u16, u16, [f32; 4])>,
    layers: BTreeMap<(AnimClipHash, InternedId), ActiveSkeletonLayerEntry>,
    live_ik_pins: [Option<LiveTwoBoneIkPin>; 4],
    live_six_dof_effectors: [Option<LiveSixDofEffector>; 4],
    live_axial_effectors: [Option<LiveAxialEffector>; 3],
    live_pelvis_offset_world: Option<([f32; 3], f32)>,
    pelvis_bone_idx: u16,
    pelvis_parent_idx: i16,
}

fn extract_calibrated_hand_geometry(
    is_right: bool,
    lookup_canon: &dyn Fn(u16) -> Option<LiveRestBone>,
    rest_obj_positions: &[[f32; 3]],
    composite_parents: &[i16],
    rest_root_to_live_root: glam::Quat,
) -> Option<CalibratedHandGeometry> {
    let (hand_id, ph_id) = if is_right {
        (
            backlot_bridge::bones::SKEL_R_HAND,
            backlot_bridge::bones::PH_R_HAND,
        )
    } else {
        (
            backlot_bridge::bones::SKEL_L_HAND,
            backlot_bridge::bones::PH_L_HAND,
        )
    };
    let hand_bone = lookup_canon(hand_id)?;
    let hand_idx = hand_bone.bone_index as usize;
    let hand_obj_pos = glam::Vec3::from_array(*rest_obj_positions.get(hand_idx)?);
    if !hand_obj_pos.is_finite() {
        return None;
    }
    let hand_rest_obj_rot = {
        let q = glam::Quat::from_array(hand_bone.rest_obj_rot);
        if q.is_finite() && q.length_squared() > 1e-8 {
            q.normalize()
        } else {
            glam::Quat::IDENTITY
        }
    };
    let hand_live_ret = live_retarget_obj_rot(rest_root_to_live_root, &hand_bone);
    let q_eng_to_canon = canonical_bone_frame_to_engine_local_rot(hand_live_ret).conjugate();
    let mirror_x = if is_right { -1.0_f32 } else { 1.0_f32 };

    let to_canon_l_hand = |canon_id: u16| -> Option<glam::Vec3> {
        let b = lookup_canon(canon_id)?;
        let pos = glam::Vec3::from_array(*rest_obj_positions.get(b.bone_index as usize)?);
        if !pos.is_finite() {
            return None;
        }
        let local_in_hand = hand_rest_obj_rot.conjugate().mul_vec3(pos - hand_obj_pos);
        let in_hand_canon = q_eng_to_canon.mul_vec3(local_in_hand);
        let in_l = glam::Vec3::new(in_hand_canon.x * mirror_x, in_hand_canon.y, in_hand_canon.z);
        in_l.is_finite().then_some(in_l)
    };

    use backlot_bridge::bones::*;
    let digit_bones_l: [[u16; 4]; 5] = [
        [SKEL_L_FINGER00, SKEL_L_FINGER01, SKEL_L_FINGER02, 0],
        [SKEL_L_FINGER10, SKEL_L_FINGER11, SKEL_L_FINGER12, SKEL_L_FINGER13],
        [SKEL_L_FINGER20, SKEL_L_FINGER21, SKEL_L_FINGER22, SKEL_L_FINGER23],
        [SKEL_L_FINGER30, SKEL_L_FINGER31, SKEL_L_FINGER32, SKEL_L_FINGER33],
        [SKEL_L_FINGER40, SKEL_L_FINGER41, SKEL_L_FINGER42, SKEL_L_FINGER43],
    ];
    let digit_bones_r: [[u16; 4]; 5] = [
        [SKEL_R_FINGER00, SKEL_R_FINGER01, SKEL_R_FINGER02, 0],
        [SKEL_R_FINGER10, SKEL_R_FINGER11, SKEL_R_FINGER12, SKEL_R_FINGER13],
        [SKEL_R_FINGER20, SKEL_R_FINGER21, SKEL_R_FINGER22, SKEL_R_FINGER23],
        [SKEL_R_FINGER30, SKEL_R_FINGER31, SKEL_R_FINGER32, SKEL_R_FINGER33],
        [SKEL_R_FINGER40, SKEL_R_FINGER41, SKEL_R_FINGER42, SKEL_R_FINGER43],
    ];
    let digit_ids = if is_right { &digit_bones_r } else { &digit_bones_l };

    let thumb_opt = (|| {
        let p0 = to_canon_l_hand(digit_ids[0][0])?;
        let p1 = to_canon_l_hand(digit_ids[0][1])?;
        let s0 = p1 - p0;
        let s1 = to_canon_l_hand(digit_ids[0][2]).map_or_else(
            || s0.normalize_or(glam::Vec3::X) * (0.85 * s0.length()),
            |p2| p2 - p1,
        );
        let s2 = s1.normalize_or(glam::Vec3::X) * (0.80 * s1.length());
        Some(CalibratedDigitRest {
            base_pos_l: p0.to_array(),
            seg_vecs_l: [s0.to_array(), s1.to_array(), s2.to_array(), [0.0; 3]],
            rest_splay_deg: 0.0,
        })
    })();

    let extract_finger = |ids: [u16; 4]| -> Option<CalibratedDigitRest> {
        let p_mcp = to_canon_l_hand(ids[1]).or_else(|| to_canon_l_hand(ids[0]))?;
        let p_pip = to_canon_l_hand(ids[2])?;
        let s0 = p_pip - p_mcp;
        let s1 = to_canon_l_hand(ids[3]).map_or_else(
            || s0.normalize_or(glam::Vec3::X) * (0.68 * s0.length()),
            |p_dip| p_dip - p_pip,
        );
        let s2 = s1.normalize_or(glam::Vec3::X) * (0.75 * s1.length());
        let rest_splay_deg = if s0.length_squared() > 1e-8 {
            s0.y.atan2(s0.x).to_degrees().clamp(-35.0, 35.0)
        } else {
            0.0
        };
        Some(CalibratedDigitRest {
            base_pos_l: p_mcp.to_array(),
            seg_vecs_l: [s0.to_array(), s1.to_array(), s2.to_array(), [0.0; 3]],
            rest_splay_deg,
        })
    };

    let thumb = thumb_opt?;
    let index = extract_finger(digit_ids[1])?;
    let middle = extract_finger(digit_ids[2])?;
    let ring = extract_finger(digit_ids[3]).unwrap_or_else(|| CalibratedDigitRest {
        base_pos_l: [
            middle.base_pos_l[0] - 0.004,
            middle.base_pos_l[1] + 0.020,
            middle.base_pos_l[2] - 0.002,
        ],
        seg_vecs_l: middle.seg_vecs_l,
        rest_splay_deg: 4.0,
    });
    let pinky = extract_finger(digit_ids[4]).unwrap_or_else(|| CalibratedDigitRest {
        base_pos_l: [
            ring.base_pos_l[0] - 0.007,
            ring.base_pos_l[1] + 0.020,
            ring.base_pos_l[2] - 0.002,
        ],
        seg_vecs_l: ring.seg_vecs_l,
        rest_splay_deg: 8.0,
    });

    let (ph_socket_local_m, ph_socket_rot_in_hand) =
        if let Some(ph_bone) = lookup_canon(ph_id) {
            let ph_live_ret = live_retarget_obj_rot(rest_root_to_live_root, &ph_bone);
            if composite_parents
                .get(ph_bone.bone_index as usize)
                .copied()
                == Some(hand_bone.bone_index as i16)
            {
                let (sock_pos, sock_rot) = canonical_socket_pose_in_parent(
                    hand_live_ret,
                    ph_live_ret,
                    ph_bone.default_pos,
                    ph_bone.default_rot,
                );
                (Some(sock_pos.to_array()), Some(sock_rot.to_array()))
            } else if let Some(ph_pos_raw) = rest_obj_positions.get(ph_bone.bone_index as usize) {
                let ph_pos = glam::Vec3::from_array(*ph_pos_raw);
                if ph_pos.is_finite() {
                    let local_in_hand =
                        hand_rest_obj_rot.conjugate().mul_vec3(ph_pos - hand_obj_pos);
                    let in_hand_canon = q_eng_to_canon.mul_vec3(local_in_hand);
                    (
                        in_hand_canon.is_finite().then_some(in_hand_canon.to_array()),
                        None,
                    )
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

    Some(CalibratedHandGeometry {
        digits: [thumb, index, middle, ring, pinky],
        ph_socket_local_m,
        ph_socket_rot_in_hand,
    })
}

const BODY_LAYER: (AnimClipHash, InternedId) = (
    backlot_bridge::BODY_PROPORTION_CLIP_HASH,
    backlot_bridge::BODY_PROPORTION_MASK,
);

fn valid_body_fit(overrides: &[BonePoseOverride]) -> bool {
    use backlot_bridge::bones::*;
    let required = [
        SKEL_SPINE3,
        SKEL_L_UPPER_ARM,
        SKEL_R_UPPER_ARM,
        SKEL_L_THIGH,
        SKEL_R_THIGH,
    ];
    overrides.len() == required.len()
        && required.iter().all(|id| {
            overrides.iter().any(|o| {
                o.bone_id == *id
                    && o.weight == 1.0
                    && o.local_rotation.is_none()
                    && o.local_translation.is_none()
                    && o.local_scale
                        .is_some_and(|[x, y, z]| (0.94..=1.06).contains(&x) && x == y && x == z)
            })
        })
}

impl ActiveActorSkeletonState {
    fn update_collision_weight(&mut self) {
        self.self_collision.blend_weight = self
            .layers
            .iter()
            .filter(|(key, _)| **key != BODY_LAYER)
            .map(|(_, layer)| layer.weight)
            .fold(0.0f32, f32::max)
            .clamp(0.0, 1.0);
    }

    fn has_scene_work(&self) -> bool {
        self.layers.keys().any(|key| *key != BODY_LAYER) || self.has_ik_work()
    }

    #[inline]
    fn has_any_active_work(&self) -> bool {
        !self.layers.is_empty() || self.has_ik_work()
    }

    fn has_ik_work(&self) -> bool {
        self.live_ik_pins
            .iter()
            .any(|p| p.is_some_and(|pin| pin.weight.is_finite() && pin.weight > 1e-4))
            || self.live_six_dof_effectors.iter().any(|e| {
                e.is_some_and(|eff| {
                    (eff.position_weight.is_finite() && eff.position_weight > 1e-4)
                        || (eff.orientation_weight.is_finite() && eff.orientation_weight > 1e-4)
                })
            })
            || self.live_axial_effectors.iter().any(|e| {
                e.is_some_and(|eff| {
                    (eff.position_weight.is_finite() && eff.position_weight > 1e-4)
                        || (eff.orientation_weight.is_finite() && eff.orientation_weight > 1e-4)
                })
            })
            || self
                .live_pelvis_offset_world
                .is_some_and(|(_, w)| w.is_finite() && w > 1e-4)
    }
}

/// Build a [`CachedLiveSkeleton`] purely from a [`LiveEntitySkeletonSnapshot`], data-driven
/// [`RetargetRigProfile`], and optional CPU ragdoll capsules (shared between live Win32 runtime
/// and deterministic unit tests).
fn build_cached_live_skeleton_from_snapshot(
    snap: &LiveEntitySkeletonSnapshot,
    bone_map: &BoneIdMap,
    retarget_profile: &RetargetRigProfile,
    tick: TickId,
    ragdoll_capsules: &[RagdollCapsule],
    base_body_upper_hash: u64,
    base_body_lower_hash: u64,
) -> CachedLiveSkeleton {
    let mut rest_bones = snap.rest_bones.clone();
    let mut idx_by_engine_id = BTreeMap::new();
    let mut idx_by_resolved_id = BTreeMap::new();

    // Pass 1: exact `crBoneData::m_Name` -> `backlot_bridge::resolve_bone_id(&bone.name)`.
    for (i, bone) in rest_bones.iter().enumerate() {
        idx_by_engine_id.entry(bone.engine_bone_id).or_insert(i);
        if !bone.name.is_empty() {
            let resolved_id = backlot_bridge::resolve_bone_id(&bone.name);
            idx_by_resolved_id.entry(resolved_id).or_insert(i);
        }
    }

    // Pass 2: all 62 extended canonical IDs (22 core + `PH_{L,R}_Hand` + 38 finger phalanges) via
    // `bone_map` (handles snapshots where `m_Name` is empty) so `.bclip` / procedural finger
    // tracks and prop sockets resolve cleanly inside `crSkeleton::Update`.
    for &(_, canon_id) in backlot_bridge::RAGE9_BIPED_V1_EXTENDED_BONES {
        let eng_id = bone_map.to_engine(CanonicalBoneId(canon_id)).0;
        if let Some(&i) = idx_by_engine_id.get(&eng_id) {
            idx_by_resolved_id.entry(canon_id).or_insert(i);
        }
    }

    let composite_parents: Vec<i16> = (0..rest_bones.len())
        .map(|i| snap.composite_parent_index(i as u16))
        .collect();
    let head_idx = idx_by_resolved_id
        .get(&backlot_bridge::bones::SKEL_HEAD)
        .copied()
        .or_else(|| {
            let eng = bone_map
                .to_engine(CanonicalBoneId(backlot_bridge::bones::SKEL_HEAD))
                .0;
            idx_by_engine_id.get(&eng).copied()
        });

    // Pass 3: raw `engine_bone_id` fallback & auto-classified `@role:aux.*` / `@role:face.*`
    // semantic role tokens (strictly gated to head-attached facial sub-skeleton with priority).
    let mut facial_role_best_prio: BTreeMap<u16, u8> = BTreeMap::new();
    for (i, bone) in rest_bones.iter().enumerate() {
        idx_by_resolved_id.entry(bone.engine_bone_id).or_insert(i);
        if !bone.name.is_empty() {
            if let Some(role_token) = classify_aux_semantic_role(&bone.name) {
                let role_id = backlot_bridge::resolve_bone_id(role_token);
                idx_by_resolved_id.entry(role_id).or_insert(i);
            }
            let in_facial_subskel = crate::facial_map::is_bone_in_facial_subskel(
                i,
                &snap.sub_skeleton_attachments,
                &composite_parents,
                head_idx,
            );
            for (face_role, prio) in crate::facial_map::classify_facial_semantic_roles_strict(
                &bone.name,
                in_facial_subskel,
            ) {
                let role_id = backlot_bridge::resolve_bone_id(face_role);
                let prev_prio = facial_role_best_prio.get(&role_id).copied().unwrap_or(0);
                if prio > prev_prio {
                    facial_role_best_prio.insert(role_id, prio);
                    idx_by_resolved_id.insert(role_id, i);
                }
            }
        }
    }

    // Reconstruct composite sub-skeleton spans for pose-invariant rest-pose FK positions.
    let mut sub_spans: Vec<(usize, usize, Option<u16>)> =
        Vec::with_capacity(snap.sub_skeleton_attachments.len().max(1));
    if snap.sub_skeleton_attachments.is_empty() {
        sub_spans.push((0, rest_bones.len(), None));
    } else {
        let mut base = 0usize;
        for &(sub_i, sub_count, attach_bone) in &snap.sub_skeleton_attachments {
            let count = sub_count as usize;
            sub_spans.push((base, count, (sub_i > 0).then_some(attach_bone)));
            base += count;
        }
    }
    let rest_obj_positions = compute_live_rest_object_positions(&rest_bones, &sub_spans);

    // Helper resolving canonical bone ID -> index into `rest_bones`.
    let lookup_canon_idx = |canon_id: u16| -> Option<usize> {
        idx_by_resolved_id.get(&canon_id).copied().or_else(|| {
            let eng = bone_map.to_engine(CanonicalBoneId(canon_id)).0;
            idx_by_engine_id.get(&eng).copied()
        })
    };

    // Derive pose-invariant `SkeletonMetrics` (refined by live ragdoll capsules when available)
    // BEFORE T-pose retargeting and self-collision setup so both consume real measured scale.
    let mut canon_rest_positions = Vec::with_capacity(backlot_bridge::RAGE9_BIPED_V1_BONES.len());
    for &(_, canon_id) in backlot_bridge::RAGE9_BIPED_V1_BONES {
        if let Some(idx) = lookup_canon_idx(canon_id) {
            if let Some(&pos) = rest_obj_positions.get(rest_bones[idx].bone_index as usize) {
                canon_rest_positions.push((canon_id, pos));
            }
        }
    }
    let mut rest_metrics =
        SkeletonMetrics::from_rest_pose_positions(&canon_rest_positions, snap.skel_scale);
    if !ragdoll_capsules.is_empty() {
        rest_metrics = calibrate_skeleton_metrics_from_capsules(rest_metrics, ragdoll_capsules);
    }

    // Auto-detect the exact cardinal Z-yaw alignment mapping Backlot canonical `z_up_rh`
    // (`+X = Left`, `-Y = Forward`, `+Z = Up`) into this skeleton's `crSkeletonData` rest object
    // space from rest-pose shoulders (`SKEL_L_UpperArm`, `SKEL_R_UpperArm`), falling back to hips
    // (`SKEL_L_Thigh`, `SKEL_R_Thigh`) if arms are absent on a custom rig.
    let lookup_rest_pos = |canon_id: u16| -> Option<glam::Vec3> {
        let idx = lookup_canon_idx(canon_id)?;
        let pos = rest_obj_positions.get(idx)?;
        let v = glam::Vec3::from_array(*pos);
        v.is_finite().then_some(v)
    };
    let align_pair = match (
        lookup_rest_pos(backlot_bridge::bones::SKEL_L_UPPER_ARM),
        lookup_rest_pos(backlot_bridge::bones::SKEL_R_UPPER_ARM),
    ) {
        (Some(l), Some(r)) if {
            let d = l - r;
            d.x * d.x + d.y * d.y >= 0.05 * 0.05
        } =>
        {
            Some((l, r))
        }
        _ => match (
            lookup_rest_pos(backlot_bridge::bones::SKEL_L_THIGH),
            lookup_rest_pos(backlot_bridge::bones::SKEL_R_THIGH),
        ) {
            (Some(l), Some(r)) => Some((l, r)),
            _ => None,
        },
    };
    let canon_to_rest_q = match align_pair {
        Some((l_pos, r_pos)) => detect_canon_to_rest_obj_rot(l_pos, r_pos),
        None => glam::Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT),
    };
    let canon_to_rest_obj_rot = canon_to_rest_q.to_array();
    let canon_to_rest_yaw_deg = {
        let left_axis = canon_to_rest_q.mul_vec3(glam::Vec3::X);
        let y = if left_axis.y.abs() < 1e-6 {
            0.0
        } else {
            left_axis.y
        };
        y.atan2(left_axis.x).to_degrees()
    };

    // Resolve data-driven limb alignment targets from `retarget_profile.limbs` using a
    // skeleton-height-proportional minimum bone length guard (`0.02 * pelvis_height_m`).
    let pelvis_height_m = f32::from(rest_metrics.pelvis_height_mm) / 1000.0;
    let min_bone_len_m = (0.02 * pelvis_height_m).max(1e-3);
    let mut limb_child_targets = Vec::with_capacity(retarget_profile.limbs.len());
    for limb in &retarget_profile.limbs {
        if let (Some(p_idx), Some(c_idx)) = (
            lookup_canon_idx(limb.bone_id),
            lookup_canon_idx(limb.child_bone_id),
        ) {
            if composite_parents.get(c_idx).copied() == Some(p_idx as i16) {
                let child_pos = glam::Vec3::from_array(rest_bones[c_idx].default_pos);
                if child_pos.is_finite() && child_pos.length() > min_bone_len_m {
                    limb_child_targets.push(ResolvedRetargetLimbTarget {
                        bone_index: rest_bones[p_idx].bone_index,
                        child_index: rest_bones[c_idx].bone_index,
                        canonical_dir: limb.canonical_dir,
                        child_is_world_level: limb.child_is_world_level,
                    });
                }
            }
        }
    }
    compute_live_tpose_retarget_frames(
        &mut rest_bones,
        &sub_spans,
        canon_to_rest_q,
        &limb_child_targets,
        min_bone_len_m,
    );

    // Materialize lookup tables AFTER T-pose retargeting so every cached `LiveRestBone` carries
    // its computed `retarget_rest_local_rot` and `retarget_parent_rest_obj_rot`.
    let bones_by_engine_id: BTreeMap<u16, LiveRestBone> = idx_by_engine_id
        .into_iter()
        .map(|(k, i)| (k, rest_bones[i].clone()))
        .collect();
    let bones_by_resolved_id: BTreeMap<u16, LiveRestBone> = idx_by_resolved_id
        .into_iter()
        .map(|(k, i)| (k, rest_bones[i].clone()))
        .collect();

    let lookup_canon = |canon_id: u16| -> Option<LiveRestBone> {
        bones_by_resolved_id
            .get(&canon_id)
            .cloned()
            .or_else(|| {
                let eng = bone_map.to_engine(CanonicalBoneId(canon_id)).0;
                bones_by_engine_id.get(&eng).cloned()
            })
    };

    // Deterministic 64-bit FNV-1a skeleton signature hash from total_bones + bone IDs + bone names.
    let mut sig: u64 = 0xcbf2_9ce4_8422_2325;
    for b in snap.total_bones.to_le_bytes() {
        sig ^= u64::from(b);
        sig = sig.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for bone in &rest_bones {
        for b in bone.engine_bone_id.to_le_bytes() {
            sig ^= u64::from(b);
            sig = sig.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for &b in bone.name.as_bytes() {
            sig ^= u64::from(b);
            sig = sig.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    // Dynamically discover sibling `SKEL_Spine_Root` whenever `SKEL_Spine0`'s composite parent is
    // distinct from `SKEL_Pelvis`.
    let spine_root_bone = match (
        lookup_canon(backlot_bridge::bones::SKEL_PELVIS),
        lookup_canon(backlot_bridge::bones::SKEL_SPINE0),
    ) {
        (Some(pel), Some(sp0)) => {
            let sp0_parent = snap.composite_parent_index(sp0.bone_index);
            if sp0_parent >= 0
                && sp0_parent as u16 != pel.bone_index
                && (sp0_parent as usize) < rest_bones.len()
            {
                Some(rest_bones[sp0_parent as usize].clone())
            } else {
                None
            }
        }
        _ => None,
    };

    let root_bone = rest_bones.first().cloned();

    // Pre-resolve physics-calibrated anisotropic elliptical arm-vs-torso self-collision spec
    // directly from `rest_metrics` (pose-invariant + ragdoll-capsule-calibrated).
    let self_collision = match (
        lookup_canon(backlot_bridge::bones::SKEL_PELVIS),
        lookup_canon(backlot_bridge::bones::SKEL_SPINE2),
        lookup_canon(backlot_bridge::bones::SKEL_L_UPPER_ARM),
        lookup_canon(backlot_bridge::bones::SKEL_L_FOREARM),
        lookup_canon(backlot_bridge::bones::SKEL_L_HAND),
        lookup_canon(backlot_bridge::bones::SKEL_R_UPPER_ARM),
        lookup_canon(backlot_bridge::bones::SKEL_R_FOREARM),
        lookup_canon(backlot_bridge::bones::SKEL_R_HAND),
    ) {
        (Some(pel), Some(ch), Some(lu), Some(lf), Some(lh), Some(ru), Some(rf), Some(rh)) => {
            SelfCollisionArmIndices::from_skeleton_metrics(
                root_bone.as_ref().map_or(0, |b| b.bone_index),
                pel.bone_index,
                ch.bone_index,
                snap.composite_parent_index(lu.bone_index),
                lu.bone_index,
                lf.bone_index,
                lh.bone_index,
                snap.composite_parent_index(ru.bone_index),
                ru.bone_index,
                rf.bone_index,
                rh.bone_index,
                &rest_metrics,
            )
        }
        _ => SelfCollisionArmIndices::default(),
    };

    // Align `crSkeletonData` rest object orientations into live RAGE entity object space
    // (`+Y` forward) once per skeleton cache build so per-tick bone sampling and `SKEL_ROOT`
    // override writes use one uniform formula across RDR2 (`default_rot = R_z(π)`), `+Y`-forward
    // rigs (`default_rot = I`), and `±90°` custom rigs with zero special cases.
    let rest_root_to_live_root = (glam::Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT)
        * canon_to_rest_q.conjugate())
    .normalize();
    let live_root_rest_rot = root_bone
        .as_ref()
        .map(|rb| {
            let def_q = glam::Quat::from_xyzw(
                rb.default_rot[0],
                rb.default_rot[1],
                rb.default_rot[2],
                rb.default_rot[3],
            );
            if def_q.is_finite() && def_q.length_squared() > 1e-8 {
                let mut q = (rest_root_to_live_root * def_q.normalize()).normalize();
                if q.w < 0.0 {
                    q = -q;
                }
                q.to_array()
            } else {
                [0.0, 0.0, 0.0, 1.0]
            }
        })
        .unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let mut canonical_bone_indices = Vec::with_capacity(
        backlot_bridge::RAGE9_BIPED_V1_EXTENDED_BONES.len() + LIVE_FACIAL_LANDMARK_ROLES.len(),
    );
    // Bijective read/6-DoF frame: pre-align the virtual T-pose `retarget_obj_rot` (NOT the raw
    // A-pose `rest_obj_rot`) into live entity space so `sample_live_world_bones_fast` and
    // `apply_live_six_dof_effectors` invert `crSkeleton::Update` writes exactly (ADR 2.2).
    let mut push_canonical = |canon_id: u16, b: &LiveRestBone| {
        if canonical_bone_indices
            .iter()
            .any(|&(cid, _, _)| cid == canon_id)
        {
            return;
        }
        canonical_bone_indices.push((
            canon_id,
            b.bone_index,
            live_retarget_obj_rot(rest_root_to_live_root, b),
        ));
    };
    for &(_, canon_id) in backlot_bridge::RAGE9_BIPED_V1_EXTENDED_BONES {
        if let Some(b) = lookup_canon(canon_id) {
            push_canonical(canon_id, &b);
        }
    }
    for &role in LIVE_FACIAL_LANDMARK_ROLES {
        let role_id = backlot_bridge::resolve_bone_id(role);
        if let Some(b) = bones_by_resolved_id.get(&role_id) {
            push_canonical(role_id, b);
        }
    }

    let calibrated_hands = [
        extract_calibrated_hand_geometry(
            false,
            &lookup_canon,
            &rest_obj_positions,
            &composite_parents,
            rest_root_to_live_root,
        ),
        extract_calibrated_hand_geometry(
            true,
            &lookup_canon,
            &rest_obj_positions,
            &composite_parents,
            rest_root_to_live_root,
        ),
    ];

    CachedLiveSkeleton {
        entity_ptr: snap.entity_ptr as u64,
        cr_skeleton_ptr: snap.cr_skeleton_ptr,
        transforms_ptr: snap.transforms_ptr,
        total_bones: snap.total_bones,
        skel_scale: snap.skel_scale,
        bones_by_engine_id,
        bones_by_resolved_id,
        root_bone,
        spine_root_bone,
        self_collision,
        canonical_bone_indices,
        composite_parents,
        rest_metrics,
        calibrated_heel_mm: None,
        canon_to_rest_obj_rot,
        live_root_rest_rot,
        canon_to_rest_yaw_deg,
        skeleton_sig_hash: sig,
        base_body_upper_hash,
        base_body_lower_hash,
        calibrated_hands,
        cached_at_tick: tick,
    }
}

/// Build a synthetic 62-bone (`sub0`) + head-attached facial (`sub1`) [`LiveEntitySkeletonSnapshot`]
/// from canonical [`SkeletonMetrics`] for deterministic headless/stub calibration export & tests.
pub fn build_synthetic_biped_skeleton_snapshot(
    entity_id: i32,
    skel: SkeletonMetrics,
) -> LiveEntitySkeletonSnapshot {
    let scale = (f32::from(skel.shoulder_height_mm) / 1450.0).clamp(0.5, 2.0);
    let mut rest_bones: Vec<LiveRestBone> = Vec::with_capacity(72);
    let mut idx_by_canon: BTreeMap<u16, u16> = BTreeMap::new();

    // 1) Core 22 canonical biped bones from `default_biped_local_bones`.
    let core_locals = backlot_bridge::default_biped_local_bones(skel);
    for (bone_id, tf) in core_locals {
        let name = bone_id_to_name(bone_id).unwrap_or("SKEL_Unknown").to_string();
        let parent_idx = backlot_bridge::bone_parent_id(bone_id)
            .and_then(|pid| idx_by_canon.get(&pid).copied())
            .map_or(-1i16, |i| i as i16);
        let idx = rest_bones.len() as u16;
        idx_by_canon.insert(bone_id, idx);
        rest_bones.push(LiveRestBone {
            bone_index: idx,
            engine_bone_id: bone_id,
            parent_index: parent_idx,
            name,
            default_rot: tf.rotation,
            default_pos: tf.position,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: tf.rotation,
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        });
    }

    // 2) `PH_L_Hand` and `PH_R_Hand` palm prop sockets attached to `SKEL_{L,R}_Hand`.
    for &(name, bone_id, hand_id, off) in &[
        (
            "PH_L_Hand",
            backlot_bridge::bones::PH_L_HAND,
            backlot_bridge::bones::SKEL_L_HAND,
            [0.065 * scale, -0.015 * scale, -0.012 * scale],
        ),
        (
            "PH_R_Hand",
            backlot_bridge::bones::PH_R_HAND,
            backlot_bridge::bones::SKEL_R_HAND,
            [-0.065 * scale, -0.015 * scale, -0.012 * scale],
        ),
    ] {
        let parent_idx = idx_by_canon.get(&hand_id).copied().map_or(-1, |i| i as i16);
        let idx = rest_bones.len() as u16;
        idx_by_canon.insert(bone_id, idx);
        rest_bones.push(LiveRestBone {
            bone_index: idx,
            engine_bone_id: bone_id,
            parent_index: parent_idx,
            name: name.to_string(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: off,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        });
    }

    // 3) All 38 canonical finger phalanges (`SKEL_{L,R}_Finger00..43`).
    for &(name, bone_id) in backlot_bridge::RAGE9_BIPED_V1_FINGER_BONES {
        let is_left = name.contains("_L_");
        let side = if is_left { 1.0f32 } else { -1.0f32 };
        let parent_id = backlot_bridge::extended_bone_parent_id(bone_id)
            .unwrap_or(if is_left {
                backlot_bridge::bones::SKEL_L_HAND
            } else {
                backlot_bridge::bones::SKEL_R_HAND
            });
        let parent_idx = idx_by_canon.get(&parent_id).copied().map_or(-1, |i| i as i16);
        let is_base = name.ends_with('0');
        let digit = name
            .as_bytes()
            .get(name.len().saturating_sub(2))
            .map_or(1u8, |&b| b.saturating_sub(b'0'));
        let pos = if is_base {
            let y_spread = (2.0 - f32::from(digit)) * 0.018 * scale;
            let x_reach = if digit == 0 { 0.035 } else { 0.078 } * scale;
            [side * x_reach, y_spread, -0.005 * scale]
        } else {
            [side * 0.028 * scale, 0.0, 0.0]
        };
        let idx = rest_bones.len() as u16;
        idx_by_canon.insert(bone_id, idx);
        rest_bones.push(LiveRestBone {
            bone_index: idx,
            engine_bone_id: bone_id,
            parent_index: parent_idx,
            name: name.to_string(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: pos,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        });
    }

    let sub0_count = rest_bones.len() as u16;
    let head_idx = idx_by_canon
        .get(&backlot_bridge::bones::SKEL_HEAD)
        .copied()
        .unwrap_or(0);

    // 4) Head-attached facial sub-skeleton (`sub1`) with canonical anatomical landmarks.
    let facial_specs: &[(&str, i16, [f32; 3])] = &[
        ("FACIAL_facialRoot", -1, [0.0, 0.0, 0.0]),
        ("FACIAL_C_Jaw", 0, [0.0, -0.032 * scale, -0.042 * scale]),
        ("FACIAL_C_UpperLip", 0, [0.0, -0.095 * scale, -0.018 * scale]),
        ("FACIAL_C_LowerLip", 1, [0.0, -0.062 * scale, 0.008 * scale]),
        ("FACIAL_L_LipCorner", 0, [0.028 * scale, -0.088 * scale, -0.026 * scale]),
        ("FACIAL_R_LipCorner", 0, [-0.028 * scale, -0.088 * scale, -0.026 * scale]),
        ("FACIAL_C_NoseTip", 0, [0.0, -0.112 * scale, 0.010 * scale]),
        ("FACIAL_L_CheekLower", 0, [0.052 * scale, -0.065 * scale, -0.028 * scale]),
        ("FACIAL_R_CheekLower", 0, [-0.052 * scale, -0.065 * scale, -0.028 * scale]),
        ("FACIAL_C_Tongue", 1, [0.0, -0.045 * scale, 0.010 * scale]),
    ];
    for &(fname, local_parent, pos) in facial_specs {
        let idx = rest_bones.len() as u16;
        let eng_id = backlot_bridge::resolve_bone_id(fname);
        rest_bones.push(LiveRestBone {
            bone_index: idx,
            engine_bone_id: eng_id,
            parent_index: local_parent,
            name: fname.to_string(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: pos,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        });
    }
    let sub1_count = (rest_bones.len() as u16).saturating_sub(sub0_count);
    let sub_spans = [
        (0usize, sub0_count as usize, None),
        (sub0_count as usize, sub1_count as usize, Some(head_idx)),
    ];
    compute_live_rest_object_rotations(&mut rest_bones, &sub_spans);
    let obj_positions = compute_live_rest_object_positions(&rest_bones, &sub_spans);
    let local_rotations = rest_bones.iter().map(|b| b.default_rot).collect();
    let local_positions = rest_bones.iter().map(|b| b.default_pos).collect();
    let total_bones = rest_bones.len() as u32;

    LiveEntitySkeletonSnapshot {
        entity_id,
        entity_ptr: 0,
        cr_skeleton_ptr: 0,
        transforms_ptr: 0,
        parent_matrix_ptr: 0,
        num_sub_skeletons: 2,
        total_bones,
        skel_scale: scale,
        parent_matrix: Some(RageMat34V::IDENTITY),
        sub_skeleton_attachments: vec![(0, sub0_count, 0), (1, sub1_count, head_idx)],
        rest_bones,
        local_rotations,
        local_positions,
        object_positions: obj_positions,
    }
}

/// Build a full versioned [`RigCalibration`] payload from a [`LiveEntitySkeletonSnapshot`]
/// (`sub0` + `sub1` + ...), computing `rest_obj_pos`, `rest_obj_rot`, `retarget_rest_local_rot`,
/// `retarget_obj_rot`, `PH_*` prop sockets, canonical facial & pelvic landmarks
/// (`face.mouth_center`, `face.nose_tip`, `face.jaw_hinge`, `pelvis.corridor_entry`), and
/// attaching measured [`PropGeometry`] entries.
#[allow(clippy::too_many_arguments)]
pub fn build_rig_calibration_from_snapshot(
    snap: &LiveEntitySkeletonSnapshot,
    bone_map: &BoneIdMap,
    retarget_profile: &RetargetRigProfile,
    engine_profile: &str,
    game_build: &str,
    actor_handle: u32,
    ped_model_hash: u64,
    ragdoll_capsules: &[RagdollCapsule],
    prop_geometries: Vec<PropGeometry>,
) -> RigCalibration {
    let mut rest_bones = snap.rest_bones.clone();
    let n = rest_bones.len();

    let mut sub_spans: Vec<(usize, usize, Option<u16>)> =
        Vec::with_capacity(snap.sub_skeleton_attachments.len().max(1));
    if snap.sub_skeleton_attachments.is_empty() {
        sub_spans.push((0, n, None));
    } else {
        let mut base = 0usize;
        for &(sub_i, sub_count, attach_bone) in &snap.sub_skeleton_attachments {
            let count = (sub_count as usize).min(n.saturating_sub(base));
            sub_spans.push((base, count, (sub_i > 0).then_some(attach_bone)));
            base += count;
        }
    }

    compute_live_rest_object_rotations(&mut rest_bones, &sub_spans);
    let rest_obj_positions = compute_live_rest_object_positions(&rest_bones, &sub_spans);
    let composite_parents: Vec<i16> = (0..n)
        .map(|i| snap.composite_parent_index(i as u16))
        .collect();

    // Map bone indices by engine ID, resolved name ID, and all 62 extended canonical IDs.
    let mut idx_by_engine_id = BTreeMap::new();
    let mut idx_by_canon_id = BTreeMap::new();
    for (i, bone) in rest_bones.iter().enumerate() {
        idx_by_engine_id.entry(bone.engine_bone_id).or_insert(i);
        if !bone.name.is_empty() {
            if let Some(cid) = backlot_bridge::bone_name_to_id(&bone.name) {
                idx_by_canon_id.entry(cid).or_insert(i);
            }
        }
    }
    for &(_, canon_id) in backlot_bridge::RAGE9_BIPED_V1_EXTENDED_BONES {
        let eng_id = bone_map.to_engine(CanonicalBoneId(canon_id)).0;
        if let Some(&i) = idx_by_engine_id.get(&eng_id) {
            idx_by_canon_id.entry(canon_id).or_insert(i);
        }
    }
    if !rest_bones.is_empty() && rest_bones[0].engine_bone_id == 0 {
        idx_by_canon_id
            .entry(backlot_bridge::bones::SKEL_ROOT)
            .or_insert(0);
    }

    // Derive pose-invariant `SkeletonMetrics` (optionally refined by ragdoll capsules).
    let mut canon_rest_positions = Vec::with_capacity(backlot_bridge::RAGE9_BIPED_V1_BONES.len());
    for &(_, canon_id) in backlot_bridge::RAGE9_BIPED_V1_BONES {
        if let Some(&idx) = idx_by_canon_id.get(&canon_id) {
            if let Some(&pos) = rest_obj_positions.get(idx) {
                canon_rest_positions.push((canon_id, pos));
            }
        }
    }
    let mut rest_metrics =
        SkeletonMetrics::from_rest_pose_positions(&canon_rest_positions, snap.skel_scale);
    if !ragdoll_capsules.is_empty() {
        rest_metrics = calibrate_skeleton_metrics_from_capsules(rest_metrics, ragdoll_capsules);
    }

    // Detect canonical-to-rest cardinal Z-yaw alignment from shoulders (fallback thighs).
    let lookup_rest_pos = |canon_id: u16| -> Option<glam::Vec3> {
        let &idx = idx_by_canon_id.get(&canon_id)?;
        let pos = rest_obj_positions.get(idx)?;
        let v = glam::Vec3::from_array(*pos);
        v.is_finite().then_some(v)
    };
    let align_pair = match (
        lookup_rest_pos(backlot_bridge::bones::SKEL_L_UPPER_ARM),
        lookup_rest_pos(backlot_bridge::bones::SKEL_R_UPPER_ARM),
    ) {
        (Some(l), Some(r)) if {
            let d = l - r;
            d.x * d.x + d.y * d.y >= 0.05 * 0.05
        } =>
        {
            Some((l, r))
        }
        _ => match (
            lookup_rest_pos(backlot_bridge::bones::SKEL_L_THIGH),
            lookup_rest_pos(backlot_bridge::bones::SKEL_R_THIGH),
        ) {
            (Some(l), Some(r)) => Some((l, r)),
            _ => None,
        },
    };
    let canon_to_rest_q = match align_pair {
        Some((l_pos, r_pos)) => detect_canon_to_rest_obj_rot(l_pos, r_pos),
        None => glam::Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT),
    };

    // Compute virtual T-pose retargeting frames (`retarget_rest_local_rot`, `retarget_obj_rot`).
    let pelvis_height_m = f32::from(rest_metrics.pelvis_height_mm) / 1000.0;
    let min_bone_len_m = (0.02 * pelvis_height_m).max(1e-3);
    let mut limb_child_targets = Vec::with_capacity(retarget_profile.limbs.len());
    for limb in &retarget_profile.limbs {
        if let (Some(&p_idx), Some(&c_idx)) = (
            idx_by_canon_id.get(&limb.bone_id),
            idx_by_canon_id.get(&limb.child_bone_id),
        ) {
            if composite_parents.get(c_idx).copied() == Some(p_idx as i16) {
                let child_pos = glam::Vec3::from_array(rest_bones[c_idx].default_pos);
                if child_pos.is_finite() && child_pos.length() > min_bone_len_m {
                    limb_child_targets.push(ResolvedRetargetLimbTarget {
                        bone_index: rest_bones[p_idx].bone_index,
                        child_index: rest_bones[c_idx].bone_index,
                        canonical_dir: limb.canonical_dir,
                        child_is_world_level: limb.child_is_world_level,
                    });
                }
            }
        }
    }
    compute_live_tpose_retarget_frames(
        &mut rest_bones,
        &sub_spans,
        canon_to_rest_q,
        &limb_child_targets,
        min_bone_len_m,
    );

    // Identify sub-skeletons and head-attached facial sub-skeleton gate.
    let head_idx = idx_by_canon_id.get(&backlot_bridge::bones::SKEL_HEAD).copied();
    let is_descendant_of = |mut idx: usize, ancestor: usize| -> bool {
        let mut steps = 0usize;
        while steps < n {
            if idx == ancestor {
                return true;
            }
            let p = composite_parents.get(idx).copied().unwrap_or(-1);
            if p < 0 || (p as usize) >= n || (p as usize) == idx {
                return false;
            }
            idx = p as usize;
            steps += 1;
        }
        false
    };

    let mut sub_skeletons: Vec<CalibratedSubSkeleton> = Vec::new();
    let mut bone_sub_index = vec![0u32; n];
    let mut bone_in_facial_sub = vec![false; n];
    if snap.sub_skeleton_attachments.is_empty() {
        sub_skeletons.push(CalibratedSubSkeleton {
            sub_index: 0,
            bone_offset: 0,
            bone_count: n as u16,
            attach_bone_index: 0,
            is_facial: false,
        });
    } else {
        let mut base = 0usize;
        for &(sub_i, sub_count, attach_bone) in &snap.sub_skeleton_attachments {
            let count = (sub_count as usize).min(n.saturating_sub(base));
            let has_facial_names = rest_bones[base..base + count].iter().any(|b| {
                let u = b.name.to_ascii_uppercase();
                u.starts_with("FB_") || u.starts_with("FACIAL_") || u.starts_with("FACE_")
            });
            let attached_to_head = sub_i > 0
                && head_idx.is_some_and(|h| {
                    attach_bone as usize == h || is_descendant_of(attach_bone as usize, h)
                });
            let is_facial = sub_i > 0 && (attached_to_head || has_facial_names);
            for i in base..base + count {
                bone_sub_index[i] = sub_i;
                bone_in_facial_sub[i] = is_facial;
            }
            sub_skeletons.push(CalibratedSubSkeleton {
                sub_index: sub_i,
                bone_offset: base as u16,
                bone_count: count as u16,
                attach_bone_index: attach_bone,
                is_facial,
            });
            base += count;
        }
    }
    let has_facial_subskel = sub_skeletons.iter().any(|s| s.is_facial);

    // Build reverse canonical map per bone index & select best facial role per semantic role.
    let mut canon_by_bone_idx = vec![None; n];
    for (&cid, &idx) in &idx_by_canon_id {
        if idx < n {
            canon_by_bone_idx[idx] = Some(cid);
        }
    }
    let mut best_face_role: BTreeMap<&'static str, (u8, usize)> = BTreeMap::new();
    let mut bones = Vec::with_capacity(n);
    for i in 0..n {
        let b = &rest_bones[i];
        let allow_facial = if has_facial_subskel {
            bone_in_facial_sub[i]
        } else {
            head_idx.is_none_or(|h| is_descendant_of(i, h))
        };
        let semantic_role = if let Some((role, prio)) =
            crate::facial_map::classify_facial_semantic_role_strict(&b.name, allow_facial)
        {
            let prev = best_face_role.get(role).map_or(0, |&(p, _)| p);
            if prio > prev {
                best_face_role.insert(role, (prio, i));
            }
            Some(role.to_string())
        } else {
            classify_aux_semantic_role(&b.name).map(str::to_string)
        };
        bones.push(CalibratedBone {
            index: b.bone_index,
            parent_index: b.parent_index,
            composite_parent_index: composite_parents[i],
            sub_skeleton: bone_sub_index[i],
            name: b.name.clone(),
            engine_bone_id: b.engine_bone_id,
            canonical_bone_id: canon_by_bone_idx[i],
            semantic_role,
            default_pos: b.default_pos,
            default_rot: b.default_rot,
            rest_obj_pos: rest_obj_positions.get(i).copied().unwrap_or([0.0; 3]),
            rest_obj_rot: b.rest_obj_rot,
            retarget_rest_local_rot: b.retarget_rest_local_rot,
            retarget_obj_rot: b.retarget_obj_rot,
        });
    }

    // Extract calibrated `PH_*` prop sockets (`PH_R_Hand`, `PH_L_Hand`, plus any extra `PH_*`).
    let mut prop_sockets: Vec<CalibratedPropSocket> = Vec::new();
    let mut seen_socket_idx: BTreeSet<u16> = BTreeSet::new();
    let mut push_socket = |socket_name: String, idx: usize, default_bone_name: &str, default_parent_name: &str| {
        let b = &rest_bones[idx];
        if !seen_socket_idx.insert(b.bone_index) {
            return;
        }
        let parent_i = composite_parents[idx];
        let sock_pos = rest_obj_positions.get(idx).copied().unwrap_or([0.0; 3]);
        let (parent_bone_name, offset_from_parent_m) = if parent_i >= 0 && (parent_i as usize) < n {
            let pi = parent_i as usize;
            let p_pos = rest_obj_positions.get(pi).copied().unwrap_or([0.0; 3]);
            let pname = if rest_bones[pi].name.is_empty() {
                default_parent_name.to_string()
            } else {
                rest_bones[pi].name.clone()
            };
            (
                pname,
                [
                    sock_pos[0] - p_pos[0],
                    sock_pos[1] - p_pos[1],
                    sock_pos[2] - p_pos[2],
                ],
            )
        } else {
            (default_parent_name.to_string(), b.default_pos)
        };
        let bone_name = if b.name.is_empty() {
            default_bone_name.to_string()
        } else {
            b.name.clone()
        };
        prop_sockets.push(CalibratedPropSocket {
            name: socket_name,
            bone_name,
            bone_index: b.bone_index,
            parent_bone_name,
            offset_from_parent_m,
            rest_obj_rot: b.rest_obj_rot,
            retarget_obj_rot: b.retarget_obj_rot,
        });
    };
    if let Some(&idx) = idx_by_canon_id.get(&backlot_bridge::bones::PH_R_HAND) {
        push_socket("hand.prop_socket_r".into(), idx, "PH_R_Hand", "SKEL_R_Hand");
    }
    if let Some(&idx) = idx_by_canon_id.get(&backlot_bridge::bones::PH_L_HAND) {
        push_socket("hand.prop_socket_l".into(), idx, "PH_L_Hand", "SKEL_L_Hand");
    }
    for (i, b) in rest_bones.iter().enumerate() {
        if b.name.to_ascii_uppercase().starts_with("PH_") {
            push_socket(b.name.clone(), i, &b.name, "SKEL_ROOT");
        }
    }

    // Extract engine-agnostic anatomical landmarks in canonical anchor-local coordinates
    // (`+X` left, `-Y` forward, `+Z` up): `face.mouth_center`, `face.nose_tip`, `face.jaw_hinge`,
    // `pelvis.corridor_entry`.
    let q_rest_to_canon = canon_to_rest_q.conjugate();
    let canon_rel = |anchor_idx: usize, target_idx: usize| -> glam::Vec3 {
        let a = glam::Vec3::from_array(rest_obj_positions.get(anchor_idx).copied().unwrap_or([0.0; 3]));
        let t = glam::Vec3::from_array(rest_obj_positions.get(target_idx).copied().unwrap_or([0.0; 3]));
        let d = q_rest_to_canon.mul_vec3(t - a);
        if d.is_finite() { d } else { glam::Vec3::ZERO }
    };
    let skel_scale = if snap.skel_scale.is_finite() && snap.skel_scale > 0.1 {
        snap.skel_scale
    } else {
        1.0
    };
    let mut landmarks = Vec::with_capacity(4);

    // 1. `face.mouth_center`
    let lip_upper_idx = best_face_role.get("@role:face.lip_upper").map(|&(_, i)| i);
    let lip_lower_idx = best_face_role.get("@role:face.lip_lower").map(|&(_, i)| i);
    let corner_l_idx = best_face_role.get("@role:face.lip_corner_l").map(|&(_, i)| i);
    let corner_r_idx = best_face_role.get("@role:face.lip_corner_r").map(|&(_, i)| i);
    let nose_idx = best_face_role.get("@role:face.nose_tip").map(|&(_, i)| i);
    let jaw_idx = best_face_role.get("@role:face.jaw").map(|&(_, i)| i);

    let (mouth_local, mouth_outward, mouth_inward, mouth_sources) = if let Some(h_idx) = head_idx {
        let mut sources = Vec::new();
        let p_up = lip_upper_idx.map(|i| {
            sources.push(rest_bones[i].name.clone());
            canon_rel(h_idx, i)
        });
        let p_lo = lip_lower_idx.map(|i| {
            sources.push(rest_bones[i].name.clone());
            canon_rel(h_idx, i)
        });
        let mouth_pos = match (p_up, p_lo) {
            (Some(u), Some(l)) => 0.5 * (u + l),
            (Some(u), None) => u,
            (None, Some(l)) => l,
            (None, None) => glam::Vec3::new(0.0, -0.095 * skel_scale, -0.025 * skel_scale),
        };
        let lat_right = match (corner_l_idx, corner_r_idx) {
            (Some(cl), Some(cr)) => {
                sources.push(rest_bones[cl].name.clone());
                sources.push(rest_bones[cr].name.clone());
                let v = canon_rel(h_idx, cr) - canon_rel(h_idx, cl);
                if v.length_squared() > 1e-6 {
                    v.normalize()
                } else {
                    glam::Vec3::NEG_X
                }
            }
            _ => glam::Vec3::NEG_X,
        };
        let up_lip = match (p_up, p_lo) {
            (Some(u), Some(l)) if (u - l).length_squared() > 1e-6 => (u - l).normalize(),
            _ => glam::Vec3::Z,
        };
        // Right-handed: `(+Z) x (-X) = -Y` (canonical forward = outward from mouth).
        let mut outward = up_lip.cross(lat_right);
        if !outward.is_finite() || outward.length_squared() <= 1e-6 {
            outward = glam::Vec3::NEG_Y;
        } else {
            outward = outward.normalize();
            if outward.y > 0.0 {
                outward = -outward;
            }
        }
        // Orthogonalize inward axis (`-outward`) cleanly away from `face.nose_tip` if present.
        let mut inward = -outward;
        if let Some(ni) = nose_idx {
            sources.push(rest_bones[ni].name.clone());
            let nose_rel = canon_rel(h_idx, ni) - mouth_pos;
            if nose_rel.is_finite() && nose_rel.length_squared() > 1e-6 {
                let nose_dir = nose_rel.normalize();
                if inward.dot(nose_dir) > 0.25 {
                    let proj = inward - nose_dir * (inward.dot(nose_dir) - 0.25);
                    if proj.is_finite() && proj.length_squared() > 1e-6 {
                        inward = proj.normalize();
                        outward = -inward;
                    }
                }
            }
        }
        if sources.is_empty() {
            sources.push("SKEL_Head".to_string());
        }
        (mouth_pos.to_array(), outward.to_array(), inward.to_array(), sources)
    } else {
        (
            [0.0, -0.095 * skel_scale, -0.025 * skel_scale],
            [0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0],
            vec!["SKEL_Head".to_string()],
        )
    };
    landmarks.push(SemanticLandmark {
        id: "face.mouth_center".into(),
        anchor_bone: "SKEL_Head".into(),
        source_bones: mouth_sources,
        local_from_anchor_m: mouth_local,
        outward_normal_local: mouth_outward,
        inward_axis_local: mouth_inward,
    });

    // 2. `face.nose_tip`
    let (nose_local, nose_sources) = match (head_idx, nose_idx) {
        (Some(h_idx), Some(ni)) => (
            canon_rel(h_idx, ni).to_array(),
            vec![rest_bones[ni].name.clone()],
        ),
        _ => (
            [0.0, -0.112 * skel_scale, 0.010 * skel_scale],
            vec!["SKEL_Head".to_string()],
        ),
    };
    landmarks.push(SemanticLandmark {
        id: "face.nose_tip".into(),
        anchor_bone: "SKEL_Head".into(),
        source_bones: nose_sources,
        local_from_anchor_m: nose_local,
        outward_normal_local: [0.0, -1.0, 0.0],
        inward_axis_local: [0.0, 1.0, 0.0],
    });

    // 3. `face.jaw_hinge`
    let (jaw_local, jaw_sources) = match (head_idx, jaw_idx) {
        (Some(h_idx), Some(ji)) => (
            canon_rel(h_idx, ji).to_array(),
            vec![rest_bones[ji].name.clone()],
        ),
        _ => (
            [0.0, -0.032 * skel_scale, -0.042 * skel_scale],
            vec!["SKEL_Head".to_string()],
        ),
    };
    landmarks.push(SemanticLandmark {
        id: "face.jaw_hinge".into(),
        anchor_bone: "SKEL_Head".into(),
        source_bones: jaw_sources,
        local_from_anchor_m: jaw_local,
        outward_normal_local: [0.0, -1.0, 0.0],
        inward_axis_local: [0.0, 1.0, 0.0],
    });

    // 4. `pelvis.corridor_entry`
    let pelvis_idx = idx_by_canon_id.get(&backlot_bridge::bones::SKEL_PELVIS).copied();
    let l_thigh_idx = idx_by_canon_id.get(&backlot_bridge::bones::SKEL_L_THIGH).copied();
    let r_thigh_idx = idx_by_canon_id.get(&backlot_bridge::bones::SKEL_R_THIGH).copied();
    let (pelvis_local, pelvis_sources) = match (pelvis_idx, l_thigh_idx, r_thigh_idx) {
        (Some(pi), Some(lt), Some(rt)) => {
            let mid = 0.5 * (canon_rel(pi, lt) + canon_rel(pi, rt));
            let entry = glam::Vec3::new(mid.x, mid.y - 0.08 * skel_scale, mid.z - 0.03 * skel_scale);
            (
                entry.to_array(),
                vec![
                    rest_bones[pi].name.clone(),
                    rest_bones[lt].name.clone(),
                    rest_bones[rt].name.clone(),
                ],
            )
        }
        _ => (
            [0.0, -0.10 * skel_scale, -0.06 * skel_scale],
            vec!["SKEL_Pelvis".to_string()],
        ),
    };
    landmarks.push(SemanticLandmark {
        id: "pelvis.corridor_entry".into(),
        anchor_bone: "SKEL_Pelvis".into(),
        source_bones: pelvis_sources,
        local_from_anchor_m: pelvis_local,
        outward_normal_local: [0.0, -1.0, 0.0],
        inward_axis_local: [0.0, 1.0, 0.0],
    });

    RigCalibration {
        schema_version: RIG_CALIBRATION_SCHEMA_VERSION,
        engine_profile: engine_profile.to_string(),
        game_build: game_build.to_string(),
        actor_handle,
        ped_model_hash,
        total_bones: snap.total_bones.max(bones.len() as u32),
        skel_scale,
        canon_to_rest_obj_rot: canon_to_rest_q.to_array(),
        skeleton_metrics: rest_metrics,
        sub_skeletons,
        bones,
        prop_sockets,
        landmarks,
        prop_geometries,
    }
}

/// The only natives a live backend may call before the safety gate confirms single-player.
const SESSION_PROBE_NATIVES: [u64; 3] = [
    rdr2_natives::NETWORK_IS_SESSION_STARTED,
    rdr2_natives::NETWORK_IS_IN_SESSION,
    rdr2_natives::NETWORK_IS_GAME_IN_PROGRESS,
];

/// RAGE 8/9 native ops adapter supporting `ScriptHookRdr2`, `DirectRage`, and deterministic
/// `StubFallback` execution. All live native calls execute inside MSVC SEH + script-fiber guards.
#[derive(Debug)]
pub struct Win32Rage9Ops {
    body_slots: Box<[Option<body_slots::Transaction>; 2]>,
    test_actor: test_actor::Slot,
    mode: LiveBackendMode,
    /// When bound, every live native call is refused unless this gate allows it.
    safety_gate: Option<&'static SafetyGate>,
    inner: StubNativeOps,
    scripthook: Option<crate::scripthook_rdr2::ScriptHookRdr2Exports>,
    direct_natives: LiveNativeHandlerTable,
    address_lib: Option<AddressLib>,
    crossmap: Option<NativeCrossmap>,
    module_base: u64,
    string_arena: NativeStringArena,
    sim_time_accum_sec: f64,
    anim_dicts_by_hash: BTreeMap<AnimDictHash, String>,
    clip_names_by_hash: BTreeMap<AnimClipHash, String>,
    /// Backlot canonical prop hash (`hash_canonical_str(name)`) -> `(joaat(name), name)`.
    prop_models_by_hash: BTreeMap<InternedId, (u32, String)>,
    active_ped_clips: BTreeMap<(EntityHandle, InternedId), (AnimDictHash, AnimClipHash)>,
    stream_ledger: ResourceStreamLedger,
    active_cam_handles: BTreeMap<SceneInstanceId, i32>,
    freecam_handle: i32,
    registered_prompts: BTreeMap<u64, i32>,
    prompt_modes: BTreeMap<u64, u8>,
    databinding_containers: BTreeMap<String, u64>,
    databinding_entries: BTreeMap<String, u64>,
    known_bone_names: BTreeMap<u16, String>,
    skeleton_queue: Arc<CrSkeletonWriteQueue>,
    skeleton_layout: SkeletonLayoutSpec,
    ragdoll_bounds_layout: RagdollBoundsLayoutSpec,
    physics_bone_prefixes: Vec<String>,
    explicitly_driven_physics_bones: Vec<u16>,
    ped_ik_reset_flags: PedIkResetFlagConfig,
    rage_pool_symbols: Option<DiscoveredRagePoolSymbols>,
    bone_map: BoneIdMap,
    retarget_profile: RetargetRigProfile,
    handle_to_entity_va: u64,
    live_skeleton_cache: BTreeMap<i32, CachedLiveSkeleton>,
    /// Optional synthetic `LiveEntitySkeletonSnapshot` overrides for deterministic unit tests of
    /// `export_rig_calibration` without a live game process.
    test_skeleton_snapshots: BTreeMap<i32, LiveEntitySkeletonSnapshot>,
    #[cfg(test)]
    test_owner: Option<(i32, u64)>,
    #[cfg(test)]
    test_witness: [Option<(i32, u64)>; 2],
    /// Last measured capsule-center-to-ground offset per ped (`GET_ENTITY_HEIGHT_ABOVE_GROUND`)
    /// so `set_actor_root_transform` is the exact vertical inverse of `capture_snapshot`.
    last_ground_offset_m: BTreeMap<i32, f32>,
    last_player_ped_id: i32,
    /// Non-player scene actors currently held in place; see [`SceneHold`].
    scene_holds: Vec<SceneHold>,
    // Suppress stale runner releases through this snapshot, even on raw handle reuse.
    retired_peds: [i32; 64],
    // At most 64 tracked plus 64 snapshot actors. Capacity is reserved once.
    ped_models: Vec<PedModel>,
    pending_releases: Vec<(EntityHandle, SceneRelease)>,
    deferred_outfit_failure: bool,
    // A drawable rebuild can outlive the rig cache. Keep the original CPed
    // until a fresh rig is bound or disappearance/reuse has been proved.
    suspended_owners: [(i32, u64); 64],
    retirement_overflow: bool,
    /// Live ped handles currently held under Epic #34 Layer-1 `Candidate B1` kinematic shell
    /// (`FREEZE_ENTITY_POSITION(true)` + collision ON + native IK disabled). Guaranteed unfrozen
    /// on release, unlock, or teardown.
    kinematic_shell_peds: BTreeSet<i32>,
    skeleton_tick: u64,
    last_published_skeleton_tick: u64,
    active_skeleton_actors: BTreeMap<EntityHandle, ActiveActorSkeletonState>,
    skeleton_state_dirty: bool,
    in_command_batch: bool,
    /// Only complete captures bound to the original actor, owner and model.
    live_outfit_snapshots: BTreeMap<u64, SavedOutfit>,
    /// Active native `GarmentActionKind::ExpressionSquash` weights keyed by `(ped, expression_hash)`.
    garment_expression_squashes: BTreeMap<(i32, u32), f32>,
    /// Active native `GarmentActionKind::SubMeshMask` chunk masks keyed by `(ped, slot_id)`.
    garment_submesh_masks: BTreeMap<(i32, u8), u32>,
    /// Queued vehicle spawns awaiting async `REQUEST_MODEL` / `HAS_MODEL_LOADED` completion.
    pending_vehicle_spawns: Vec<(u32, [f32; 3], f32, u8)>,
    /// Queued prop attachments awaiting async `REQUEST_MODEL` / `HAS_MODEL_LOADED` completion.
    pending_prop_attaches: Vec<PendingPropAttach>,
    /// Live attached prop handles keyed by `(actor, scene, prop_model_hash)` for leak-free cleanup.
    attached_live_props: BTreeMap<(EntityHandle, SceneInstanceId, InternedId), AttachedLiveProp>,
    /// Monotonic sequence counter ordering active attached props chronologically in `WorldSnapshot`.
    attached_prop_seq: u64,
    /// Queued `TASK_PLAY_ANIM` calls awaiting async `REQUEST_ANIM_DICT` / `HAS_ANIM_DICT_LOADED`.
    pending_anim_plays: Vec<PendingAnimPlay>,
    /// Ring buffer of recent live native / animation / camera calls for `backlot-cli live trace`.
    native_trace: VecDeque<LiveNativeTraceEntry>,
    native_trace_seq: u64,
    native_failures: u64,
    last_trace_tick: TickId,
    /// Last solved 6-DoF elbow swivel per `(actor, limb_slot_idx)` for temporal smoothness across ticks.
    last_six_dof_swivels: BTreeMap<(EntityHandle, usize), f32>,
}

impl Default for Win32Rage9Ops {
    fn default() -> Self {
        Self::new_stub_fallback()
    }
}

impl Win32Rage9Ops {
    pub fn new_stub_fallback() -> Self {
        let mut known_bone_names = BTreeMap::new();
        for name in [
            "FACIAL_facialRoot",
            "FACIAL_jaw",
            "FACIAL_lipLower",
            "FACIAL_lipUpper",
            "FACIAL_tongueA",
            "@role:face.jaw",
            "@role:face.cheek_l",
            "@role:face.cheek_r",
            "@role:face.lip_lower",
            "@role:face.lip_upper",
            "@role:face.lip_corner_l",
            "@role:face.lip_corner_r",
            "@role:face.nose_tip",
            "@role:face.tongue",
            "FB_Jaw",
            "FB_L_Lid_Upper",
            "FB_R_Lid_Upper",
            "FB_L_Brow_Out",
            "FB_R_Brow_Out",
            "MH_L_Elbow",
            "MH_R_Elbow",
            "MH_L_Knee",
            "MH_R_Knee",
            "RB_L_ForearmRoll",
            "RB_R_ForearmRoll",
            "RB_L_ThighRoll",
            "RB_R_ThighRoll",
        ] {
            known_bone_names.insert(backlot_bridge::resolve_bone_id(name), name.to_string());
        }
        Self {
            mode: LiveBackendMode::StubFallback,
            safety_gate: None,
            body_slots: Box::new([None, None]),
            test_actor: test_actor::Slot::default(),
            inner: StubNativeOps::default(),
            scripthook: None,
            direct_natives: LiveNativeHandlerTable::new(),
            address_lib: None,
            crossmap: None,
            module_base: 0,
            string_arena: NativeStringArena::new(DEFAULT_STRING_ARENA_CHUNK_BYTES),
            sim_time_accum_sec: 0.0,
            anim_dicts_by_hash: BTreeMap::new(),
            clip_names_by_hash: BTreeMap::new(),
            prop_models_by_hash: BTreeMap::new(),
            active_ped_clips: BTreeMap::new(),
            stream_ledger: ResourceStreamLedger::new(),
            active_cam_handles: BTreeMap::new(),
            freecam_handle: 0,
            registered_prompts: BTreeMap::new(),
            prompt_modes: BTreeMap::new(),
            databinding_containers: BTreeMap::new(),
            databinding_entries: BTreeMap::new(),
            known_bone_names,
            skeleton_queue: Arc::new(CrSkeletonWriteQueue::new()),
            skeleton_layout: SkeletonLayoutSpec::rdr2_rage8(),
            ragdoll_bounds_layout: RagdollBoundsLayoutSpec::rdr2_rage8(),
            physics_bone_prefixes: DEFAULT_PHYSICS_BONE_PREFIXES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            explicitly_driven_physics_bones: Vec::new(),
            ped_ik_reset_flags: PedIkResetFlagConfig::default(),
            rage_pool_symbols: None,
            bone_map: BoneIdMap::rdr2_rage8(),
            retarget_profile: RetargetRigProfile::rage9_biped_v1(),
            handle_to_entity_va: 0,
            live_skeleton_cache: BTreeMap::new(),
            test_skeleton_snapshots: BTreeMap::new(),
            #[cfg(test)]
            test_owner: None,
            #[cfg(test)]
            test_witness: [None; 2],
            last_ground_offset_m: BTreeMap::new(),
            last_player_ped_id: 0,
            scene_holds: Vec::new(),
            retired_peds: [0; 64],
            ped_models: Vec::with_capacity(128),
            pending_releases: Vec::with_capacity(64 * 8),
            deferred_outfit_failure: false,
            suspended_owners: [(0, 0); 64],
            retirement_overflow: false,
            kinematic_shell_peds: BTreeSet::new(),
            skeleton_tick: 0,
            last_published_skeleton_tick: 0,
            active_skeleton_actors: BTreeMap::new(),
            skeleton_state_dirty: false,
            in_command_batch: false,
            live_outfit_snapshots: BTreeMap::new(),
            garment_expression_squashes: BTreeMap::new(),
            garment_submesh_masks: BTreeMap::new(),
            pending_vehicle_spawns: Vec::new(),
            pending_prop_attaches: Vec::new(),
            attached_live_props: BTreeMap::new(),
            attached_prop_seq: 0,
            pending_anim_plays: Vec::new(),
            native_trace: VecDeque::with_capacity(256),
            native_trace_seq: 0,
            native_failures: 0,
            last_trace_tick: 0,
            last_six_dof_swivels: BTreeMap::new(),
        }
    }

    /// Attempt to connect to an already-loaded `ScriptHookRDR2.dll`, falling back cleanly to
    /// `StubFallback` when running offline or without `ScriptHookRDR2.dll`.
    pub fn auto_connected() -> Self {
        let mut ops = Self::new_stub_fallback();
        let _ = ops.auto_connect();
        ops
    }

    /// Construct a `Win32Rage9Ops` pinned explicitly to `StubFallback` without probing
    /// `ScriptHookRDR2.dll`.
    pub fn stub_fallback() -> Self {
        Self::new_stub_fallback()
    }

    /// Construct a `Win32Rage9Ops` pinned directly to resolved `ScriptHookRdr2Exports`.
    pub fn from_scripthook(scripthook: crate::scripthook_rdr2::ScriptHookRdr2Exports) -> Self {
        let mut ops = Self::new_stub_fallback();
        ops.scripthook = Some(scripthook);
        ops.mode = LiveBackendMode::ScriptHookRdr2;
        ops
    }

    /// Construct a `Win32Rage9Ops` backed directly by a resolved `LiveNativeHandlerTable`.
    pub fn from_direct_natives(
        direct_natives: LiveNativeHandlerTable,
        crossmap: Option<NativeCrossmap>,
        address_lib: Option<AddressLib>,
        module_base: u64,
    ) -> Self {
        let mut ops = Self::new_stub_fallback();
        ops.direct_natives = direct_natives;
        ops.crossmap = crossmap;
        ops.address_lib = address_lib;
        ops.module_base = module_base;
        if !ops.direct_natives.is_empty() {
            ops.mode = LiveBackendMode::DirectRage;
        }
        ops
    }

    pub fn auto_connect(&mut self) -> LiveBackendMode {
        if let Some(sh) = crate::scripthook_rdr2::ScriptHookRdr2Exports::try_connect_loaded() {
            self.scripthook = Some(sh);
            self.mode = LiveBackendMode::ScriptHookRdr2;
        } else if !self.direct_natives.is_empty() {
            self.mode = LiveBackendMode::DirectRage;
        } else {
            self.mode = LiveBackendMode::StubFallback;
        }
        self.mode
    }

    pub fn mode(&self) -> LiveBackendMode {
        self.mode
    }

    fn scene_hold_mut(&mut self, ped: i32) -> Option<&mut SceneHold> {
        self.scene_holds.iter_mut().find(|h| h.ped == ped)
    }

    /// `ped` is currently a scene actor: held, in a kinematic shell, or posed by Backlot.
    fn is_scene_ped(&self, ped: i32) -> bool {
        self.kinematic_shell_peds.contains(&ped)
            || self.scene_holds.iter().any(|h| h.ped == ped)
            || self
                .active_skeleton_actors
                .keys()
                .any(|a| Self::resolve_entity_id(*a) == ped)
    }

    /// Drops every per-ped scene record kept for `ped` (hold, kinematic shell, skeleton layers,
    /// IK pins, effectors, pelvis offset) without a native call. For a ped that no longer
    /// exists, so nothing keeps writing to its freed skeleton or waiting to release it.
    fn forget_scene_ped(&mut self, ped: i32) {
        if ped == 0 {
            return;
        }
        if !self.retired_peds.contains(&ped) {
            if let Some(slot) = self.retired_peds.iter_mut().find(|slot| **slot == 0) {
                *slot = ped;
            } else {
                self.retirement_overflow = true;
            }
        }
        self.live_skeleton_cache.remove(&ped);
        self.clear_suspended_owner(ped);
        self.last_ground_offset_m.remove(&ped);
        self.last_six_dof_swivels.retain(|(a, _), _| Self::resolve_entity_id(*a) != ped);
        self.pending_releases.retain(|&(actor, release)| {
            if Self::resolve_entity_id(actor) != ped {
                return true;
            }
            if let SceneRelease::Appearance(handle) = release {
                self.deferred_outfit_failure = true;
                self.inner.free_outfit_snapshot(handle);
            }
            false
        });
        self.active_ped_clips.retain(|(a, _), _| Self::resolve_entity_id(*a) != ped);
        self.pending_anim_plays.retain(|p| p.ped != ped);
        self.pending_prop_attaches.retain(|p| Self::resolve_entity_id(p.actor) != ped);
        self.attached_live_props.retain(|(a, _, _), _| Self::resolve_entity_id(*a) != ped);
        self.live_outfit_snapshots.retain(|&id, saved| {
            if Self::resolve_entity_id(saved.actor) != ped {
                return true;
            }
            self.inner.active_outfits.remove(&id);
            false
        });
        self.garment_expression_squashes.retain(|(owner, _), _| *owner != ped);
        self.garment_submesh_masks.retain(|(owner, _), _| *owner != ped);
        self.scene_holds.retain(|h| h.ped != ped);
        self.kinematic_shell_peds.remove(&ped);
        let before = self.active_skeleton_actors.len();
        self.active_skeleton_actors
            .retain(|actor, _| Self::resolve_entity_id(*actor) != ped);
        if self.active_skeleton_actors.len() != before {
            self.skeleton_queue.revoke_writes();
            self.skeleton_state_dirty = true;
            if !self.in_command_batch {
                let tick = self.skeleton_tick.saturating_add(1);
                self.publish_active_skeleton_actors(tick);
            }
        }
    }

    fn read_ped_model(&self, ped: i32) -> u32 {
        self.call_native_readonly(rdr2_natives::GET_ENTITY_MODEL, &[scripthook_rdr2::arg_i32(ped)])
            .map_or(0, |r| r[0] as u32)
    }

    fn resume_scene_releases(&mut self) {
        let mut pending = core::mem::take(&mut self.pending_releases);
        pending.retain(|&(actor, release)| {
            let ped = Self::resolve_entity_id(actor);
            if !self.cached_owner_current(ped) {
                return true;
            }
            match release {
                SceneRelease::Shell => self.set_kinematic_scene_shell(actor, false, false),
                SceneRelease::AmbientAi => self.set_ambient_ai_lock(actor, false),
                SceneRelease::Appearance(handle) => {
                    if !self.restore_outfit_snapshot(handle) {
                        self.deferred_outfit_failure = true;
                        self.record_native_trace("DEFERRED_OUTFIT_RESTORE", format!("ped={ped}"), false);
                    }
                }
                SceneRelease::StopClip(mask, blend) => self.stop_layered_clip(actor, mask, blend),
                SceneRelease::Detach(scene, prop) => self.detach_prop(actor, scene, prop),
                SceneRelease::CancelNavigation => self.cancel_navigation(actor),
                SceneRelease::EnableIk => self.set_ped_ik_control(actor, false, false, false),
            }
            false
        });
        self.pending_releases = pending;
    }

    fn model_unavailable(&self, ped: i32) -> bool {
        self.retirement_overflow || self.ped_models.iter().any(|m| m.ped == ped && m.current == 0)
    }

    /// Forgets every tracked scene ped that `DOES_ENTITY_EXIST` says is gone. One existence
    /// query per tracked ped (a handful during a scene, none otherwise); allocates nothing.
    fn prune_vanished_scene_peds(&mut self) -> [i32; 64] {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::arg_i32;

        const MAX_PER_TICK: usize = 64;
        let mut checked = [0i32; MAX_PER_TICK];
        let mut n_checked = 0usize;
        let tracked = self
            .scene_holds
            .iter()
            .map(|h| h.ped)
            .chain(self.kinematic_shell_peds.iter().copied())
            .chain(self.suspended_owners.iter().map(|&(ped, _)| ped))
            .chain(self.pending_releases.iter().map(|(a, _)| Self::resolve_entity_id(*a)))
            .chain(self.pending_anim_plays.iter().map(|p| p.ped))
            .chain(self.pending_prop_attaches.iter().map(|p| Self::resolve_entity_id(p.actor)))
            .chain(
                self.active_skeleton_actors
                    .keys()
                    .map(|a| Self::resolve_entity_id(*a)),
            );
        for ped in tracked {
            if ped == 0 || checked[..n_checked].contains(&ped) {
                continue;
            }
            if n_checked == checked.len() {
                self.retirement_overflow = true;
                break;
            }
            checked[n_checked] = ped;
            n_checked += 1;
        }

        // Validate the last snapshot's model before drains, holds and pose publication.
        // Reuse this one probe in the outgoing snapshot, including a failed read.
        let tracked = &checked[..n_checked];
        self.ped_models.retain(|m| tracked.contains(&m.ped));
        for &ped in tracked {
            let exists = self.call_native_readonly(rdr2_natives::DOES_ENTITY_EXIST, &[arg_i32(ped)])
                .map(|r| r[0] & 1 != 0);
            let model = if exists == Some(true) { self.read_ped_model(ped) } else { 0 };
            let mut changed = false;
            if let Some(record) = self.ped_models.iter_mut().find(|m| m.ped == ped) {
                record.current = model;
                if model != 0 {
                    changed = record.known != 0 && record.known != model;
                    record.known = model;
                }
            } else {
                self.ped_models.push(PedModel { ped, known: model, current: model });
            }
            if exists == Some(false) || changed || self.cached_owner_status(ped) == Some(false) {
                self.forget_scene_ped(ped);
            }
        }
        checked
    }

    /// The scene is moving `ped` itself; wait for it to settle before holding it again.
    fn scene_hold_note_scene_moved(&mut self, ped: i32) {
        if let Some(hold) = self.scene_hold_mut(ped) {
            hold.quiet_ticks = 0;
            hold.anchor = None;
        }
    }

    /// Keeps every held scene actor where its scene left it. Called once per script tick.
    ///
    /// Once an actor has gone [`SCENE_HOLD_SETTLE_TICKS`] without the scene moving it, its
    /// position becomes the anchor and it is told to stand still. If it later leaves the anchor
    /// (another script tasked it), it is put back and told to stand still again. No allocation
    /// unless an actor is actually put back.
    fn enforce_scene_holds(&mut self) {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32, decode_vec3};

        let mut i = 0;
        while i < self.scene_holds.len() {
            let mut hold = self.scene_holds[i];
            let ped = hold.ped;
            if ped == self.last_player_ped_id {
                self.scene_holds.remove(i);
                continue;
            }
            if hold.navigating || self.kinematic_shell_peds.contains(&ped) || !self.cached_owner_current(ped) {
                i += 1;
                continue;
            }
            hold.quiet_ticks = hold.quiet_ticks.saturating_add(1);
            if hold.quiet_ticks < SCENE_HOLD_SETTLE_TICKS {
                self.scene_holds[i] = hold;
                i += 1;
                continue;
            }
            let coords = self
                .call_native_readonly(
                    rdr2_natives::GET_ENTITY_COORDS,
                    &[arg_i32(ped), arg_bool(false), arg_bool(false)],
                )
                .map(decode_vec3)
                .filter(|c| c.iter().all(|v| v.is_finite()) && c.iter().any(|v| *v != 0.0));
            let heading = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_HEADING, &[arg_i32(ped)])
                .map(|r| f32::from_bits(r[0] as u32))
                .filter(|h| h.is_finite());
            let (Some(coords), Some(heading)) = (coords, heading) else {
                let exists = self
                    .call_native_readonly(rdr2_natives::DOES_ENTITY_EXIST, &[arg_i32(ped)])
                    .is_some_and(|r| (r[0] & 1) != 0);
                if exists {
                    self.scene_holds[i] = hold;
                    i += 1;
                } else {
                    self.scene_holds.remove(i);
                }
                continue;
            };
            if !hold.standing && !hold.native_anim_task {
                let _ = self.call_native_readonly(
                    rdr2_natives::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                    &[arg_i32(ped), arg_bool(true)],
                );
                let _ = self.call_native_readonly(
                    rdr2_natives::TASK_STAND_STILL,
                    &[arg_i32(ped), arg_i32(-1)],
                );
                hold.standing = true;
            }
            let Some((anchor, anchor_heading)) = hold.anchor else {
                hold.anchor = Some((coords, heading));
                self.scene_holds[i] = hold;
                self.record_native_trace(
                    "HOLD_SETTLE",
                    format!(
                        "ped={ped} at=[{:.2},{:.2},{:.2}] hdg={heading:.1}deg",
                        coords[0], coords[1], coords[2]
                    ),
                    true,
                );
                i += 1;
                continue;
            };
            let drift_m = (coords[0] - anchor[0]).hypot(coords[1] - anchor[1]);
            let turn_deg = heading_delta_deg(heading, anchor_heading).abs();
            let moved = if hold.native_anim_task {
                drift_m > SCENE_HOLD_MAX_DRIFT_NATIVE_ANIM_M
            } else {
                drift_m > SCENE_HOLD_MAX_DRIFT_M || turn_deg > SCENE_HOLD_MAX_TURN_DEG
            };
            if moved {
                let _ = self.call_native_readonly(
                    rdr2_natives::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                    &[arg_i32(ped), arg_bool(true)],
                );
                let _ = self.call_native_readonly(
                    rdr2_natives::CLEAR_PED_TASKS,
                    &[arg_i32(ped), arg_bool(true), arg_bool(false)],
                );
                let _ = self.call_native_readonly(
                    rdr2_natives::TASK_STAND_STILL,
                    &[arg_i32(ped), arg_i32(-1)],
                );
                let _ = self.call_native_readonly(
                    rdr2_natives::SET_ENTITY_COORDS_NO_OFFSET,
                    &[
                        arg_i32(ped),
                        arg_f32(anchor[0]),
                        arg_f32(anchor[1]),
                        arg_f32(anchor[2]),
                        arg_bool(false),
                        arg_bool(false),
                        arg_bool(false),
                    ],
                );
                let _ = self.call_native_readonly(
                    rdr2_natives::SET_ENTITY_HEADING,
                    &[arg_i32(ped), arg_f32(anchor_heading)],
                );
                hold.native_anim_task = false;
                hold.standing = true;
                hold.repins = hold.repins.saturating_add(1);
                // The trace ring holds 256 entries: log the first few, then every 30th.
                if hold.repins <= 4 || hold.repins.is_multiple_of(30) {
                    self.record_native_trace(
                        "HOLD_REPIN",
                        format!(
                            "ped={ped} drift={drift_m:.2}m turn={turn_deg:.0}deg count={}",
                            hold.repins
                        ),
                        true,
                    );
                }
            }
            self.scene_holds[i] = hold;
            i += 1;
        }
    }

    fn record_native_trace(&mut self, op: &str, detail: String, ok: bool) {
        self.native_failures = self.native_failures.saturating_add(u64::from(!ok));
        self.native_trace_seq = self.native_trace_seq.saturating_add(1);
        if self.native_trace.len() >= 256 {
            self.native_trace.pop_front();
        }
        self.native_trace.push_back(LiveNativeTraceEntry {
            seq: self.native_trace_seq,
            tick: self.last_trace_tick,
            op: op.to_string(),
            detail,
            ok,
        });
    }

    pub fn stub_inner(&self) -> &StubNativeOps {
        &self.inner
    }

    pub fn stub_inner_mut(&mut self) -> &mut StubNativeOps {
        &mut self.inner
    }

    pub fn skeleton_queue(&self) -> &CrSkeletonWriteQueue {
        self.skeleton_queue.as_ref()
    }

    pub fn skeleton_queue_arc(&self) -> Arc<CrSkeletonWriteQueue> {
        Arc::clone(&self.skeleton_queue)
    }

    /// Configure live `crSkeleton` symbol address, data-driven struct layout, and bone-ID map.
    pub fn configure_cr_skeleton(
        &mut self,
        handle_to_entity_va: u64,
        layout: SkeletonLayoutSpec,
        bone_map: BoneIdMap,
    ) {
        self.handle_to_entity_va = handle_to_entity_va;
        self.skeleton_layout = layout;
        self.bone_map = bone_map;
        self.live_skeleton_cache.clear();
    }

    /// Configure data-driven physics/helper bone prefixes preserved for native solvers.
    pub fn configure_physics_bone_prefixes(&mut self, prefixes: Vec<String>) {
        self.physics_bone_prefixes = prefixes;
    }

    /// Configure physics/helper bone IDs explicitly allowed to be driven by active layers.
    pub fn configure_explicitly_driven_physics_bones(&mut self, bone_ids: Vec<u16>) {
        self.explicitly_driven_physics_bones = bone_ids;
    }

    /// Configure data-driven `phBoundComposite` ragdoll capsule layout spec for CPU auto-calibration.
    pub fn configure_ragdoll_bounds_layout(&mut self, layout: RagdollBoundsLayoutSpec) {
        self.ragdoll_bounds_layout = layout;
        self.live_skeleton_cache.clear();
    }

    /// Configure data-driven skeleton retargeting profile (biped, quadruped, or custom rig).
    pub fn configure_retarget_profile(&mut self, profile: RetargetRigProfile) {
        self.retarget_profile = profile;
        self.live_skeleton_cache.clear();
    }

    /// Configure optional verified `SET_PED_RESET_FLAG` IDs for `set_ped_ik_control`.
    pub fn configure_ped_ik_reset_flags(&mut self, flags: PedIkResetFlagConfig) {
        self.ped_ik_reset_flags = flags;
    }

    /// Configure discovered encrypted RAGE entity pool RVAs for `DirectRage` world enumeration.
    pub fn configure_rage_pool_symbols(&mut self, symbols: DiscoveredRagePoolSymbols) {
        self.rage_pool_symbols = Some(symbols);
    }

    /// Register a synthetic [`LiveEntitySkeletonSnapshot`] for deterministic unit testing of
    /// [`GameBridge::export_rig_calibration`] without a live host RAGE process.
    pub fn register_test_skeleton_snapshot(
        &mut self,
        entity_id: i32,
        snap: LiveEntitySkeletonSnapshot,
    ) {
        self.test_skeleton_snapshots.insert(entity_id, snap);
    }

    /// Active `GarmentActionKind::ExpressionSquash` weight stored for `(ped, expression_hash)`.
    pub fn active_garment_expression_squash(&self, ped: i32, expression_hash: u32) -> Option<f32> {
        self.garment_expression_squashes
            .get(&(ped, expression_hash))
            .copied()
    }

    /// Active `GarmentActionKind::SubMeshMask` chunk mask stored for `(ped, slot_id)`.
    pub fn active_garment_submesh_mask(&self, ped: i32, slot_id: u8) -> Option<u32> {
        self.garment_submesh_masks.get(&(ped, slot_id)).copied()
    }

    fn cached_owner(&self, ped: i32) -> Option<u64> {
        self.live_skeleton_cache.get(&ped).map(|s| s.entity_ptr)
            .or_else(|| self.suspended_owners.iter().find(|v| v.0 == ped).map(|v| v.1))
            .filter(|&owner| owner != 0)
    }

    fn clear_suspended_owner(&mut self, ped: i32) {
        if let Some(slot) = self.suspended_owners.iter_mut().find(|v| v.0 == ped) {
            *slot = (0, 0);
        }
    }

    fn live_owner(&self, ped: i32) -> Option<u64> {
        #[cfg(test)]
        if let Some((id, owner)) = self.test_owner {
            return (ped == id).then_some(owner).or_else(|| self.test_witness.iter().flatten().find(|v| v.0 == ped).map(|v| v.1));
        }
        cr_skeleton_hook::live_owner(self.handle_to_entity_va, ped)
    }

    fn owner_resolver_available(&self) -> bool {
        #[cfg(test)]
        if self.test_owner.is_some() {
            return true;
        }
        self.handle_to_entity_va != 0
    }

    fn cached_owner_status(&self, ped: i32) -> Option<bool> {
        if !self.gate_allows_native(rdr2_natives::DOES_ENTITY_EXIST) {
            return None;
        }
        let Some(owner) = self.cached_owner(ped) else { return Some(true) };
        if !self.owner_resolver_available() {
            // Synthetic fixtures can carry a cached skeleton without a resolver.
            // A suspended live binding cannot be proven without one.
            return self.live_skeleton_cache.contains_key(&ped).then_some(true);
        }
        self.live_owner(ped).map(|now| now == owner)
    }

    /// A positive owner mismatch proves reuse even when the model read failed.
    /// Losing the owner probe alone must leave the old actor's release pending.
    fn release_identity_unknown(&self, ped: i32) -> bool {
        match self.cached_owner_status(ped) {
            None => true,
            Some(same) => same && self.model_unavailable(ped),
        }
    }

    fn cached_owner_current(&self, ped: i32) -> bool {
        !self.model_unavailable(ped) && self.cached_owner_status(ped) == Some(true)
    }

    /// All resolved indices, pins and rest transforms belong to one exact rig.
    /// Drop them together. The scene runner must submit new commands after refresh.
    fn invalidate_replaced_rig(&mut self, ped: i32, identity: Option<cr_skeleton_hook::SkeletonIdentity>) {
        if let Some(id) = identity {
            if self.cached_owner(ped).is_some_and(|owner| owner != id.entity) {
                self.forget_scene_ped(ped);
                return;
            }
            if self.live_skeleton_cache.get(&ped).is_some_and(|old| old.identity() == id) {
                return;
            }
        }
        if let Some(old) = self.live_skeleton_cache.remove(&ped) {
            if old.entity_ptr != 0 && (self.is_scene_ped(ped)
                || self.pending_releases.iter().any(|(a, _)| Self::resolve_entity_id(*a) == ped)
                || self.pending_anim_plays.iter().any(|item| item.ped == ped)
                || self.pending_prop_attaches.iter().any(|item| Self::resolve_entity_id(item.actor) == ped))
            {
                let Some(slot) = self.suspended_owners.iter_mut().find(|v| v.0 == 0 || v.0 == ped) else {
                    self.forget_scene_ped(ped);
                    return;
                };
                *slot = (ped, old.entity_ptr);
            }
        }
        self.last_six_dof_swivels.retain(|(a, _), _| Self::resolve_entity_id(*a) != ped);
        let before = self.active_skeleton_actors.len();
        self.active_skeleton_actors.retain(|a, _| Self::resolve_entity_id(*a) != ped);
        if self.active_skeleton_actors.len() != before {
            self.skeleton_queue.revoke_writes();
            self.skeleton_state_dirty = true;
            if !self.in_command_batch {
                self.publish_active_skeleton_actors(self.skeleton_tick);
            }
        }
    }

    fn validate_active_rigs(&mut self) {
        let enabled = self.gate_allows_native(rdr2_natives::DOES_ENTITY_EXIST)
            && self.pose_outcome(true).is_applied();
        // Advance by key so erasing a stale actor needs no temporary allocation.
        let mut next = self.active_skeleton_actors.keys().next().copied();
        while let Some(actor) = next {
            use std::ops::Bound::{Excluded, Unbounded};
            next = self.active_skeleton_actors.range((Excluded(actor), Unbounded))
                .next().map(|(&a, _)| a);
            let ped = Self::resolve_entity_id(actor);
            let live = (enabled && !self.model_unavailable(ped)).then(|| cr_skeleton_hook::live_identity(
                self.handle_to_entity_va, ped, &self.skeleton_layout,
            )).flatten();
            self.invalidate_replaced_rig(ped, live);
        }
    }

    fn resolve_or_refresh_cached_skeleton(&mut self, entity_id: i32) -> Option<CachedLiveSkeleton> {
        #[cfg(test)]
        if self.test_owner.is_some() {
            return self.cached_owner_current(entity_id)
                .then(|| self.live_skeleton_cache.get(&entity_id).cloned()).flatten();
        }
        if entity_id == 0 || self.handle_to_entity_va == 0 || !self.skeleton_layout.is_verified() {
            return None;
        }
        match self.cached_owner_status(entity_id) {
            Some(true) => {}
            Some(false) => {
                self.forget_scene_ped(entity_id);
                return None;
            }
            None => {
                self.invalidate_replaced_rig(entity_id, None);
                return None;
            }
        }
        let cur_tick = self.last_trace_tick;
        if let Some(existing) = self.live_skeleton_cache.get(&entity_id) {
            if cur_tick.saturating_sub(existing.cached_at_tick) < 30 {
                return Some(existing.clone());
            }
        }
        let snap = read_live_entity_skeleton(
            self.handle_to_entity_va,
            entity_id,
            &self.skeleton_layout,
        )
        .ok()?;

        let ragdoll_capsules = if self.ragdoll_bounds_layout.is_verified() {
            read_live_ragdoll_capsules(
                self.handle_to_entity_va,
                entity_id,
                &self.ragdoll_bounds_layout,
            )
            .unwrap_or_default()
        } else {
            Vec::new()
        };

        // Capture upper/lower base-body hashes on cache refresh for `AnatomyIdentityKey`.
        let (base_upper, base_lower) = self.query_base_body_hashes(entity_id);

        let mut cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &self.bone_map,
            &self.retarget_profile,
            cur_tick,
            &ragdoll_capsules,
            base_upper,
            base_lower,
        );
        let prev_entry = self.live_skeleton_cache.get(&entity_id);
        let prev_yaw = prev_entry.map(|e| e.canon_to_rest_yaw_deg);
        if let Some(prev) = prev_entry {
            if prev.cr_skeleton_ptr == cached.cr_skeleton_ptr
                && prev.skeleton_sig_hash == cached.skeleton_sig_hash
            {
                if let Some(heel_mm) = prev.calibrated_heel_mm {
                    cached.calibrated_heel_mm = Some(heel_mm);
                    cached.rest_metrics.heel_offset_mm = heel_mm;
                    cached.rest_metrics.recompute_hash();
                }
            }
        }
        self.invalidate_replaced_rig(entity_id, Some(cached.identity()));
        if self.retirement_overflow || self.retired_peds.contains(&entity_id) {
            return None;
        }
        self.clear_suspended_owner(entity_id);
        self.live_skeleton_cache.insert(entity_id, cached.clone());
        if prev_yaw != Some(cached.canon_to_rest_yaw_deg) {
            self.record_native_trace(
                "SKELETON_REST_ALIGN",
                format!(
                    "ped={entity_id} yaw_deg={:.1} q=[{:.3},{:.3},{:.3},{:.3}]",
                    cached.canon_to_rest_yaw_deg,
                    cached.canon_to_rest_obj_rot[0],
                    cached.canon_to_rest_obj_rot[1],
                    cached.canon_to_rest_obj_rot[2],
                    cached.canon_to_rest_obj_rot[3],
                ),
                true,
            );
        }
        Some(cached)
    }

    fn query_base_body_hashes(&self, ped: i32) -> (u64, u64) {
        if self.mode == LiveBackendMode::StubFallback || ped == 0 {
            return (0, 0);
        }
        let comps = self.snapshot_ped_shop_components(ped);
        let mut upper = 0u64;
        let mut lower = 0u64;
        for c in &comps {
            if upper == 0
                && (c.category_hash == rdr2_natives::PED_CATEGORY_BODIES_UPPER
                    || c.category_hash == rdr2_natives::PED_CATEGORY_SHIRTS_FULL)
            {
                upper = u64::from(c.component_hash);
            }
            if lower == 0
                && (c.category_hash == rdr2_natives::PED_CATEGORY_BODIES_LOWER
                    || c.category_hash == rdr2_natives::PED_CATEGORY_PANTS)
            {
                lower = u64::from(c.component_hash);
            }
        }
        (upper, lower)
    }

    pub fn register_anim_dict_name(&mut self, dict: AnimDictHash, name: impl Into<String>) {
        self.anim_dicts_by_hash.insert(dict, name.into());
    }

    pub fn register_clip_name(&mut self, clip: AnimClipHash, name: impl Into<String>) {
        self.clip_names_by_hash.insert(clip, name.into());
    }

    pub fn register_prop_model(&mut self, prop_hash: InternedId, name: impl Into<String>) {
        let name = name.into();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let model_joaat = crate::rdr2_natives::joaat(trimmed);
        self.prop_models_by_hash
            .insert(prop_hash, (model_joaat, trimmed.to_string()));
        self.stream_ledger.register_name(
            StreamResourceKind::Model,
            u64::from(model_joaat),
            trimmed.to_string(),
        );
    }

    fn resolve_prop_model_joaat(&self, prop_model_hash: InternedId) -> Option<(u32, String)> {
        if let Some((j, name)) = self.prop_models_by_hash.get(&prop_model_hash) {
            return (*j != 0).then(|| (*j, name.clone()));
        }
        if prop_model_hash != 0 && prop_model_hash <= u64::from(u32::MAX) {
            let j = prop_model_hash as u32;
            return Some((j, format!("0x{j:08X}")));
        }
        None
    }

    fn resolve_live_ped_bone_index(&mut self, ped: i32, bone_id: u16) -> i32 {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::arg_i32;

        let eng_id = self.bone_map.to_engine(CanonicalBoneId(bone_id)).0;
        let cached = if self.handle_to_entity_va != 0 {
            self.resolve_or_refresh_cached_skeleton(ped)
        } else {
            self.live_skeleton_cache.get(&ped).cloned()
        };
        if let Some(skel) = cached {
            if let Some(lb) = skel
                .bones_by_resolved_id
                .get(&bone_id)
                .or_else(|| skel.bones_by_engine_id.get(&eng_id))
                .or_else(|| skel.bones_by_engine_id.get(&bone_id))
            {
                return i32::from(lb.bone_index);
            }
        }
        self.call_native_readonly(
            rdr2_natives::GET_PED_BONE_INDEX,
            &[arg_i32(ped), arg_i32(i32::from(eng_id))],
        )
        .map(|r| r[0] as i32)
        .filter(|&idx| idx >= 0)
        .unwrap_or(0)
    }

    fn cleanup_live_prop_handle(&mut self, obj_handle: i32) {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        if self.mode == LiveBackendMode::StubFallback || obj_handle == 0 {
            return;
        }
        let exists = self
            .call_native_readonly(rdr2_natives::DOES_ENTITY_EXIST, &[arg_i32(obj_handle)])
            .is_none_or(|r| (r[0] & 1) != 0);
        if !exists {
            return;
        }
        let _ = self.call_native_readonly(
            rdr2_natives::DETACH_ENTITY,
            &[arg_i32(obj_handle), arg_bool(false), arg_bool(false)],
        );
        let _ = self.call_native_readonly(
            rdr2_natives::SET_ENTITY_AS_MISSION_ENTITY,
            &[arg_i32(obj_handle), arg_bool(true), arg_bool(true)],
        );
        let mut ent_slot: u64 = obj_handle as u32 as u64;
        let ptr = (&raw mut ent_slot) as usize as u64;
        let _ = self.call_native_readonly(rdr2_natives::DELETE_ENTITY, &[ptr]);
    }

    /// Measure a loaded RAGE model's local-space bounding box `(min, max)` via
    /// `MISC::GET_MODEL_DIMENSIONS` (`0xDCB8_DDD5_D054_A7E7`).
    ///
    /// Returns `None` in `StubFallback`, for model hash `0`, on native invocation failure,
    /// or whenever the output bounds are non-finite, inverted (`max < min`), degenerate
    /// (`extent_x + extent_y + extent_z <= 1e-4` m), or implausibly large (`>= 50.0` m).
    pub fn query_model_dimensions(&self, model_joaat: u32) -> Option<([f32; 3], [f32; 3])> {
        if self.mode == LiveBackendMode::StubFallback || model_joaat == 0 {
            return None;
        }
        let mut min_buf = ScrVector3::default();
        let mut max_buf = ScrVector3::default();
        self.call_native_readonly(
            crate::rdr2_natives::GET_MODEL_DIMENSIONS,
            &[
                u64::from(model_joaat),
                (&raw mut min_buf) as usize as u64,
                (&raw mut max_buf) as usize as u64,
            ],
        )?;
        let min = min_buf.to_array();
        let max = max_buf.to_array();
        if !min.iter().all(|v| v.is_finite()) || !max.iter().all(|v| v.is_finite()) {
            return None;
        }
        if max[0] < min[0] || max[1] < min[1] || max[2] < min[2] {
            return None;
        }
        let extent_x = max[0] - min[0];
        let extent_y = max[1] - min[1];
        let extent_z = max[2] - min[2];
        let extent_sum = extent_x + extent_y + extent_z;
        if !extent_sum.is_finite() || extent_sum <= 1e-4 || extent_sum >= 50.0 {
            return None;
        }
        Some((min, max))
    }

    /// Attach `obj_raw` to `ped` at a canonical offset and rotation relative to `bone_id`, routing
    /// hand attachments through the palm prop socket. Calling it again for an object that is
    /// already attached moves the attachment to the new pose.
    fn apply_live_prop_attachment(
        &mut self,
        ped: i32,
        obj_raw: i32,
        bone_id: u16,
        offset_local: [f32; 3],
        rotation_local_euler_deg: [f32; 3],
        pivot_offset_local: Option<[f32; 3]>,
    ) -> LivePropAttachment {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32};

        let off_canon_in = [
            if offset_local[0].is_finite() { offset_local[0] } else { 0.0 },
            if offset_local[1].is_finite() { offset_local[1] } else { 0.0 },
            if offset_local[2].is_finite() { offset_local[2] } else { 0.0 },
        ];
        let rot_canon_in = [
            if rotation_local_euler_deg[0].is_finite() { rotation_local_euler_deg[0] } else { 0.0 },
            if rotation_local_euler_deg[1].is_finite() { rotation_local_euler_deg[1] } else { 0.0 },
            if rotation_local_euler_deg[2].is_finite() { rotation_local_euler_deg[2] } else { 0.0 },
        ];

        // Route `SKEL_{R,L}_Hand` attachments through Rockstar's palm prop-socket `PH_{R,L}_Hand`
        // when present on the live skeleton (falling back cleanly to `SKEL_*_Hand` if absent),
        // then convert canonical offset/rotation + pivot compensation via the ADR 2.3 bijection.
        let cached_skel = if self.handle_to_entity_va != 0 {
            self.resolve_or_refresh_cached_skeleton(ped)
        } else {
            self.live_skeleton_cache.get(&ped).cloned()
        };
        let mut attached_socket_bone_id = bone_id;
        let mut eff_off_canon = off_canon_in;
        let mut eff_rot_canon = rot_canon_in;
        let mut attach_bone_index: Option<i32> = None;
        let mut attach_live_ret: Option<[f32; 4]> = None;

        if let Some(ref skel) = cached_skel {
            let preferred_ph = match bone_id {
                backlot_bridge::bones::SKEL_R_HAND => Some(backlot_bridge::bones::PH_R_HAND),
                backlot_bridge::bones::SKEL_L_HAND => Some(backlot_bridge::bones::PH_L_HAND),
                _ => None,
            };
            if let Some(ph_id) = preferred_ph {
                let ph_opt = skel.resolve_bone(ph_id, &self.bone_map);
                let hand_opt = skel.resolve_bone(bone_id, &self.bone_map);
                if let (Some(ph_bone), Some(hand_bone)) = (ph_opt, hand_opt) {
                    let ph_live_ret = skel.live_retarget_obj_rot_for(ph_bone);
                    if skel.composite_parent_index(ph_bone) == hand_bone.bone_index as i16 {
                        let hand_live_ret = skel.live_retarget_obj_rot_for(hand_bone);
                        let (sock_pos, sock_rot) = canonical_socket_pose_in_parent(
                            hand_live_ret,
                            ph_live_ret,
                            ph_bone.default_pos,
                            ph_bone.default_rot,
                        );
                        let (retargeted_off, retargeted_rot) =
                            retarget_prop_offset_between_hand_and_socket(
                                off_canon_in,
                                rot_canon_in,
                                sock_pos.to_array(),
                                sock_rot,
                            );
                        eff_off_canon = retargeted_off;
                        eff_rot_canon = retargeted_rot;
                        attached_socket_bone_id = ph_id;
                        attach_bone_index = Some(i32::from(ph_bone.bone_index));
                        attach_live_ret = Some(ph_live_ret);
                    } else {
                        attach_bone_index = Some(i32::from(hand_bone.bone_index));
                        attach_live_ret = Some(skel.live_retarget_obj_rot_for(hand_bone));
                    }
                } else if let Some(ph_bone) = ph_opt {
                    attached_socket_bone_id = ph_id;
                    attach_bone_index = Some(i32::from(ph_bone.bone_index));
                    attach_live_ret = Some(skel.live_retarget_obj_rot_for(ph_bone));
                } else if let Some(hand_bone) = hand_opt {
                    attach_bone_index = Some(i32::from(hand_bone.bone_index));
                    attach_live_ret = Some(skel.live_retarget_obj_rot_for(hand_bone));
                }
            } else if let Some(bone) = skel.resolve_bone(bone_id, &self.bone_map) {
                attach_bone_index = Some(i32::from(bone.bone_index));
                attach_live_ret = Some(skel.live_retarget_obj_rot_for(bone));
            } else {
                // If caller explicitly asked for `PH_{R,L}_Hand` on a rig lacking PH sockets,
                // fall back cleanly to the corresponding `SKEL_{R,L}_Hand`.
                let fallback_hand = match bone_id {
                    backlot_bridge::bones::PH_R_HAND => Some(backlot_bridge::bones::SKEL_R_HAND),
                    backlot_bridge::bones::PH_L_HAND => Some(backlot_bridge::bones::SKEL_L_HAND),
                    _ => None,
                };
                if let Some(hand_id) = fallback_hand {
                    if let Some(hand_bone) = skel.resolve_bone(hand_id, &self.bone_map) {
                        attached_socket_bone_id = hand_id;
                        attach_bone_index = Some(i32::from(hand_bone.bone_index));
                        attach_live_ret = Some(skel.live_retarget_obj_rot_for(hand_bone));
                    }
                }
            }
        }

        let bone_index = attach_bone_index
            .unwrap_or_else(|| self.resolve_live_ped_bone_index(ped, attached_socket_bone_id));
        let (off, rot) = canonical_prop_attach_to_engine_local(
            eff_off_canon,
            eff_rot_canon,
            attach_live_ret.unwrap_or(DEFAULT_CANON_TO_REST_OBJ_ROT),
            pivot_offset_local,
        );
        let _ = self.call_native_readonly(
            rdr2_natives::ATTACH_ENTITY_TO_ENTITY,
            &[
                arg_i32(obj_raw),
                arg_i32(ped),
                arg_i32(bone_index),
                arg_f32(off[0]),
                arg_f32(off[1]),
                arg_f32(off[2]),
                arg_f32(rot[0]),
                arg_f32(rot[1]),
                arg_f32(rot[2]),
                arg_bool(false), // p9
                arg_bool(false), // useSoftPinning
                arg_bool(false), // collision = false
                arg_bool(false), // isPed = false
                arg_i32(2),      // rotationOrder / vertexIndex = 2 (standard RAGE Euler order)
                arg_bool(true),  // fixedRot / syncRot = true
                arg_bool(false), // p15
                arg_bool(false), // p16
            ],
        );
        LivePropAttachment {
            attached_socket_bone_id,
            bone_index,
            engine_offset: off,
            engine_rot_deg: rot,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn try_spawn_and_attach_live_prop(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
        model_joaat: u32,
        bone_id: u16,
        offset_local: [f32; 3],
        rotation_local_euler_deg: [f32; 3],
    ) -> Option<i32> {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32, decode_vec3};

        let ped = Self::resolve_entity_id(actor);
        if self.mode == LiveBackendMode::StubFallback || ped == 0 || model_joaat == 0 {
            return None;
        }
        let loaded = self
            .call_native_readonly(rdr2_natives::HAS_MODEL_LOADED, &[u64::from(model_joaat)])
            .is_some_and(|r| (r[0] & 1) != 0);
        if !loaded {
            return None;
        }
        let ped_coords = self
            .call_native_readonly(
                rdr2_natives::GET_ENTITY_COORDS,
                &[arg_i32(ped), arg_bool(false), arg_bool(false)],
            )
            .map(decode_vec3)
            .unwrap_or([0.0, 0.0, 0.0]);
        let obj_raw = self
            .call_native_readonly(
                rdr2_natives::CREATE_OBJECT,
                &[
                    u64::from(model_joaat),
                    arg_f32(ped_coords[0]),
                    arg_f32(ped_coords[1]),
                    arg_f32(ped_coords[2]),
                    arg_bool(false), // isNetwork = false (strictly single-player)
                    arg_bool(true),  // bScriptHostObj = true
                    arg_bool(false), // dynamic = false (kinematic attached prop)
                    arg_bool(false),
                    arg_bool(false),
                ],
            )
            .map(|r| r[0] as i32)
            .unwrap_or(0);
        if obj_raw == 0 {
            self.record_native_trace(
                "PROP_ATTACH",
                format!("ped={ped} model=0x{model_joaat:08X} CREATE_OBJECT returned 0"),
                false,
            );
            return None;
        }
        let _ = self.call_native_readonly(
            rdr2_natives::SET_ENTITY_AS_MISSION_ENTITY,
            &[arg_i32(obj_raw), arg_bool(true), arg_bool(true)],
        );
        // Disable prop collision while attached so held items never shove or ragdoll partner peds.
        let _ = self.call_native_readonly(
            rdr2_natives::SET_ENTITY_COLLISION,
            &[arg_i32(obj_raw), arg_bool(false), arg_bool(false)],
        );
        // Measure prop bounding box ONCE right at spawn/attach time while the model archetype
        // is guaranteed resident (before `SET_MODEL_AS_NO_LONGER_NEEDED`) so we can compensate
        // asymmetric model pivots before calling `ATTACH_ENTITY_TO_ENTITY` and avoid per-tick
        // native calls during `capture_snapshot`.
        let bounds_min_max = self.query_model_dimensions(model_joaat);
        let bounds_half_extents = bounds_min_max.map(|(min, max)| {
            [
                0.5 * (max[0] - min[0]),
                0.5 * (max[1] - min[1]),
                0.5 * (max[2] - min[2]),
            ]
        });
        let pivot_offset_local = bounds_min_max.map(|(min, max)| {
            [
                0.5 * (min[0] + max[0]),
                0.5 * (min[1] + max[1]),
                0.5 * (min[2] + max[2]),
            ]
        });

        let LivePropAttachment {
            attached_socket_bone_id,
            bone_index,
            engine_offset: off,
            engine_rot_deg: rot,
        } = self.apply_live_prop_attachment(
            ped,
            obj_raw,
            bone_id,
            offset_local,
            rotation_local_euler_deg,
            pivot_offset_local,
        );
        if self
            .stream_ledger
            .refs(StreamResourceKind::Model, u64::from(model_joaat))
            == 0
        {
            let _ = self.call_native_readonly(
                rdr2_natives::SET_MODEL_AS_NO_LONGER_NEEDED,
                &[u64::from(model_joaat)],
            );
        }
        self.attached_prop_seq = self.attached_prop_seq.saturating_add(1);
        if let Some(prev) = self.attached_live_props.insert(
            (actor, scene, prop_model_hash),
            AttachedLiveProp {
                object_handle: obj_raw,
                model_joaat,
                prop_hash: prop_model_hash,
                bone_id,
                attached_socket_bone_id,
                bounds_half_extents,
                bounds_min_max,
                attached_seq: self.attached_prop_seq,
                offset_local,
                rotation_local_euler_deg,
            },
        ) {
            if prev.object_handle != obj_raw {
                self.cleanup_live_prop_handle(prev.object_handle);
            }
        }
        let bounds_detail = if let Some((min, max)) = bounds_min_max {
            let derived =
                AttachedPropSnapshot::from_min_max(actor, prop_model_hash, bone_id, min, max);
            format!(
                "half=[{:.3},{:.3},{:.3}] pivot=[{:.3},{:.3},{:.3}] r={:.3}m len={:.3}m",
                derived.bounds_half_extents[0],
                derived.bounds_half_extents[1],
                derived.bounds_half_extents[2],
                derived.pivot_offset_local[0],
                derived.pivot_offset_local[1],
                derived.pivot_offset_local[2],
                derived.radius_m,
                derived.length_m
            )
        } else {
            "bounds=none".to_string()
        };
        self.record_native_trace(
            "PROP_ATTACH",
            format!(
                "ped={ped} obj={obj_raw} model=0x{model_joaat:08X} req_bone={bone_id} sock_bone={attached_socket_bone_id} bone_idx={bone_index} off=[{:.3},{:.3},{:.3}] rot=[{:.1},{:.1},{:.1}] {bounds_detail}",
                off[0], off[1], off[2], rot[0], rot[1], rot[2]
            ),
            true,
        );
        Some(obj_raw)
    }

    pub fn register_bone_name(&mut self, bone_id: u16, name: impl Into<String>) {
        self.known_bone_names.insert(bone_id, name.into());
    }

    #[inline]
    fn resolve_entity_id(handle: EntityHandle) -> i32 {
        (handle.raw & 0x7FFF_FFFF) as i32
    }

    #[inline]
    fn compute_pose_layer_id(clip_hash: AnimClipHash, bone_mask: InternedId) -> u64 {
        let mixed = clip_hash.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ bone_mask
                .rotate_left(29)
                .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        if mixed == 0 {
            1
        } else {
            mixed
        }
    }

    fn publish_active_skeleton_actors(&mut self, tick: u64) {
        self.skeleton_tick = tick;
        let actors_map = &self.active_skeleton_actors;
        let fill = |dst: &mut Vec<CrActorSkeletonOverride>| {
            let mut next_pre_ik_slot = 0usize;
            for state in actors_map.values() {
                if !state.has_any_active_work() {
                    continue;
                }
                let scene_work = state.has_scene_work();
                let pre_ik_slot_idx = if scene_work && next_pre_ik_slot < MAX_PRE_IK_SLOTS {
                    let s = next_pre_ik_slot as u8;
                    next_pre_ik_slot += 1;
                    s
                } else {
                    u8::MAX
                };
                let mut combined_batch = CrSkeletonWriteBatch::new();
                let mut combined_layers = Vec::new();
                let mut owns_full_body_root = false;
                let mut has_pre_expr_ik = false;
                let mut pre_expr_ik_indices: Vec<u16> = Vec::new();
                for (&(clip_h, _), layer_entry) in &state.layers {
                    owns_full_body_root |= layer_entry.owns_full_body_root;
                    if backlot_bridge::is_pre_expr_ik_clip_hash(clip_h) {
                        has_pre_expr_ik = true;
                        for rl in &layer_entry.resolved_layers {
                            for w in &rl.writes {
                                pre_expr_ik_indices.push(w.bone_index);
                            }
                        }
                    }
                    combined_batch
                        .post_anim_pre_skinning
                        .extend_from_slice(&layer_entry.batch.post_anim_pre_skinning);
                    combined_batch
                        .post_base_pose_procedural
                        .extend_from_slice(&layer_entry.batch.post_base_pose_procedural);
                    combined_batch
                        .post_facial_and_helper
                        .extend_from_slice(&layer_entry.batch.post_facial_and_helper);
                    combined_layers.extend(layer_entry.resolved_layers.iter().cloned());
                }
                combined_layers.sort_by_key(|layer| layer.priority);
                let mut pub_ik_pins = state.live_ik_pins;
                let mut pub_six_dof = state.live_six_dof_effectors;
                let mut sc = state.self_collision;
                if !scene_work {
                    sc.enabled = false;
                }
                let mut skip_arms_mask = 0u8;
                if has_pre_expr_ik {
                    // Epic #34 Phase 2: suppress redundant post-expression Stage-2 IK & arm-vs-torso
                    // pushout on any limb already solved pre-expression in Stage-1 `crFrame` so RAGE
                    // `.yed` forearm/wrist expressions evaluate cleanly with zero post-hoc fighting.
                    // Only the arms that layer wrote are skipped; the other arm keeps its pushout.
                    let arm_written =
                        |idx: [u16; 3]| idx.iter().any(|i| pre_expr_ik_indices.contains(i));
                    if arm_written([sc.l_upper_arm_idx, sc.l_forearm_idx, sc.l_hand_idx]) {
                        skip_arms_mask |= 1;
                    }
                    if arm_written([sc.r_upper_arm_idx, sc.r_forearm_idx, sc.r_hand_idx]) {
                        skip_arms_mask |= 2;
                    }
                    for slot in 0..4 {
                        if let Some(ref eff) = pub_six_dof[slot] {
                            if pre_expr_ik_indices.contains(&eff.end_idx) {
                                pub_six_dof[slot] = None;
                            }
                        }
                        if let Some(ref pin) = pub_ik_pins[slot] {
                            if pre_expr_ik_indices.contains(&pin.end_idx) {
                                pub_ik_pins[slot] = None;
                            }
                        }
                    }
                }
                if pub_six_dof[LimbSlot::LeftHand as usize].is_some()
                    || pub_ik_pins[LimbSlot::LeftHand as usize].is_some()
                {
                    skip_arms_mask |= 1;
                }
                if pub_six_dof[LimbSlot::RightHand as usize].is_some()
                    || pub_ik_pins[LimbSlot::RightHand as usize].is_some()
                {
                    skip_arms_mask |= 2;
                }
                sc.skip_arms_mask = skip_arms_mask;
                let canonical_sample_bones = state
                    .canonical_sample_bones
                    .iter()
                    .copied()
                    .take(MAX_PRE_IK_BONES)
                    .collect();
                dst.push(CrActorSkeletonOverride {
                    actor: state.actor,
                    cr_skeleton_ptr: state.cr_skeleton_ptr,
                    expected_bone_count: state.expected_bone_count,
                    skel_scale: state.skel_scale,
                    owns_full_body_root,
                    pre_ik_slot_idx,
                    canonical_sample_bones,
                    batch: combined_batch,
                    resolved_layers: combined_layers,
                    self_collision: sc,
                    live_ik_pins: pub_ik_pins,
                    live_six_dof_effectors: pub_six_dof,
                    live_axial_effectors: state.live_axial_effectors,
                    live_pelvis_offset_world: state.live_pelvis_offset_world,
                    pelvis_bone_idx: state.pelvis_bone_idx,
                    pelvis_parent_idx: state.pelvis_parent_idx,
                });
            }
        };
        let published = self.skeleton_queue.publish_tick_with_fits(tick, fill, |actor| {
            actors_map.get(&actor)?.layers.get(&BODY_LAYER)?.fit.clone()
        });
        self.skeleton_state_dirty = !published;
        if published {
            self.last_published_skeleton_tick = tick;
        } else {
            // All spare slots are pinned. Fail closed until the next publication succeeds.
            self.skeleton_queue.revoke_writes();
        }
        set_cr_skeleton_has_active_overrides(self.skeleton_queue.has_active_overrides());
    }

    /// Shop identities in layer order for base-body queries and slot actions.
    /// These records have no rendered fingerprint and cannot authorize restoration.
    #[allow(unsafe_code)]
    fn snapshot_ped_shop_components(&self, ped: i32) -> Vec<Rdr2ComponentSnapshot> {
        let mut capture = [Rdr2ComponentSnapshot::default(); 128];
        let count = self.read_shop_components(ped, false, &mut capture).unwrap_or(0);
        capture[..count].to_vec()
    }

    // Story Mode only. isMpFemale stays false even for female single-player peds.
    fn check_wearable_candidate(&self, component: u32, candidate: u32) -> Result<ExactComponentKind, &'static str> {
        if candidate == u32::MAX {
            return Err("state output");
        }
        let count = self.call_native_readonly(
            rdr2_natives::GET_SHOP_ITEM_NUM_WEARABLE_STATES,
            &[component.into(), 0, 1],
        ).ok_or("handler")?[0];
        match count {
            0 if candidate == 0 => return Ok(ExactComponentKind::Stateless),
            0 => return Err("state mismatch"),
            1..=64 if candidate == 0 => return Err("state unknown"),
            1..=64 => {}
            _ => return Err("variants"),
        }
        // Only confirm membership of the independently observed output. An
        // available variant (even a unique one) never supplies a missing state.
        for index in 0..count {
            let state = self.call_native_readonly(
                rdr2_natives::GET_SHOP_ITEM_WEARABLE_STATE_BY_INDEX,
                &[component.into(), index, 0, 1],
            ).ok_or("handler")?[0] as u32;
            if state == candidate {
                return Ok(ExactComponentKind::Stateful);
            }
        }
        Err("state mismatch")
    }

    fn stable_outfit(
        &self,
        actor: EntityHandle,
        owner: u64,
        model: u32,
        capture: &mut [Rdr2ComponentSnapshot; 128],
    ) -> Result<usize, &'static str> {
        let ped = Self::resolve_entity_id(actor);
        let current = || owner != 0 && model != 0
            && self.actor_owner_matches(actor, owner) == Some(true)
            && self.read_ped_model(ped) == model;
        if !current() {
            return Err("binding");
        }
        let count = self.read_shop_components(ped, true, capture)?;
        if count == 0 || !current() {
            return Err("binding");
        }
        let mut check = [Rdr2ComponentSnapshot::default(); 128];
        if self.read_shop_components(ped, true, &mut check)? != count
            || check[..count] != capture[..count]
        {
            return Err("unstable");
        }
        if !current() {
            return Err("binding");
        }
        Ok(count)
    }

    /// Rendered indices include non-shop tags. Require every output even for
    /// tags that are only being fingerprinted, including zero-valued tints.
    fn read_rendered_tags(&self, ped: i32, snaps: &mut [Rdr2ComponentSnapshot]) -> Result<(), &'static str> {
        use crate::scripthook_rdr2::arg_i32;
        for (idx, slot) in snaps.iter_mut().enumerate() {
            let category_hash = self.call_native_readonly(
                rdr2_natives::GET_META_PED_COMPONENT_CATEGORY,
                &[arg_i32(ped), idx as u64, 0],
            ).ok_or("category")?[0] as u32;
            if matches!(category_hash, 0 | u32::MAX) {
                return Err("category");
            }
            let mut drawable_slot = u64::MAX;
            let mut albedo_slot = u64::MAX;
            let mut normal_slot = u64::MAX;
            let mut material_slot = u64::MAX;
            let guid = self.call_native_readonly(
                rdr2_natives::GET_META_PED_ASSET_GUID,
                &[
                    arg_i32(ped),
                    idx as u64,
                    (&raw mut drawable_slot) as usize as u64,
                    (&raw mut albedo_slot) as usize as u64,
                    (&raw mut normal_slot) as usize as u64,
                    (&raw mut material_slot) as usize as u64,
                ],
            );

            let mut palette_slot = u64::MAX;
            let mut tint0_slot = u64::MAX;
            let mut tint1_slot = u64::MAX;
            let mut tint2_slot = u64::MAX;
            let tint = self.call_native_readonly(
                rdr2_natives::GET_META_PED_ASSET_TINT,
                &[
                    arg_i32(ped),
                    idx as u64,
                    (&raw mut palette_slot) as usize as u64,
                    (&raw mut tint0_slot) as usize as u64,
                    (&raw mut tint1_slot) as usize as u64,
                    (&raw mut tint2_slot) as usize as u64,
                ],
            );

            if !guid.is_some_and(|r| r[0] as u32 == 1)
                || [drawable_slot, albedo_slot, normal_slot, material_slot]
                    .iter().any(|&v| v as u32 == u32::MAX)
            {
                return Err("GUID");
            }
            if !tint.is_some_and(|r| r[0] as u32 == 1)
                || palette_slot as u32 == u32::MAX
                || [tint0_slot, tint1_slot, tint2_slot].iter().any(|&v| v as u32 > 255)
            {
                return Err("tint");
            }
            *slot = Rdr2ComponentSnapshot {
                kind: ExactComponentKind::Retained,
                component_hash: 0,
                category_hash,
                wearable_state_hash: 0,
                drawable_hash: drawable_slot as u32,
                albedo_hash: albedo_slot as u32,
                normal_hash: normal_slot as u32,
                material_hash: material_slot as u32,
                palette_hash: palette_slot as u32,
                tint0: tint0_slot as i32,
                tint1: tint1_slot as i32,
                tint2: tint2_slot as i32,
                layer_order: rdr2_natives::rdr2_wardrobe_category_layer_order(category_hash),
            };
        }
        Ok(())
    }

    /// The diagnostic reader can skip unknown records. Exact captures cannot.
    fn read_shop_components(&self, ped: i32, exact: bool, snaps: &mut [Rdr2ComponentSnapshot; 128]) -> Result<usize, &'static str> {
        if self.mode == LiveBackendMode::StubFallback || ped == 0 {
            return Err("binding");
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};
        let count = self
            .call_native_readonly(rdr2_natives::GET_NUM_COMPONENTS_IN_PED, &[arg_i32(ped)])
            .map(|r| r[0] as i32)
            .unwrap_or(0);
        if count <= 0 || count > 128 || (exact && count > 64) {
            return Err("count");
        }
        let ped_type = match self.call_native_readonly(rdr2_natives::GET_META_PED_TYPE, &[arg_i32(ped)]) {
            Some([kind @ 0..=1, ..]) => kind,
            _ if exact => return Err("ped type"),
            _ => 0,
        };
        // A shop index and a rendered tag index need not refer to the same item.
        // Keep repeated non-clothing tags as separate fingerprints, including
        // direct drawables that never had a shop component.
        let mut len = 0;
        if exact {
            len = count as usize;
            self.read_rendered_tags(ped, &mut snaps[..len])?;
            for (i, item) in snaps[..len].iter().enumerate() {
                if fitting_clothing(item.category_hash)
                    && snaps[..i].iter().any(|c| c.category_hash == item.category_hash)
                {
                    return Err("duplicate garment");
                }
            }
        }
        for idx in 0..count {
            let mut out_flag = [0u64; 16];
            let mut out_state = [u64::MAX; 16];
            // Public native catalogs disagree about the fifth output's type. Keep the
            // full scratch buffer and treat only its first word as a candidate state.
            let comp_hash = self
                .call_native_readonly(
                    rdr2_natives::GET_SHOP_PED_COMPONENT_AT_INDEX,
                    &[
                        arg_i32(ped),
                        arg_i32(idx),
                        arg_bool(false),
                        out_flag.as_mut_ptr() as u64,
                        out_state.as_mut_ptr() as u64,
                    ],
                )
                .ok_or("shop output")?[0] as u32;
            if matches!(comp_hash, 0 | u32::MAX) {
                continue;
            }
            let category_hash = self
                .call_native_readonly(
                    rdr2_natives::GET_SHOP_PED_COMPONENT_CATEGORY,
                    &[u64::from(comp_hash), ped_type, arg_bool(false)],
                )
                .map(|r| r[0] as u32)
                .unwrap_or(0);

            if !exact {
                if !matches!(category_hash, 0 | u32::MAX)
                    && !snaps[..len].iter().any(|c| c.component_hash == comp_hash)
                {
                    snaps[len] = Rdr2ComponentSnapshot {
                        component_hash: comp_hash,
                        category_hash,
                        layer_order: rdr2_natives::rdr2_wardrobe_category_layer_order(category_hash),
                        ..Default::default()
                    };
                    len += 1;
                }
                continue;
            }
            if !fitting_clothing(category_hash) {
                continue;
            }
            let item = snaps[..len].iter_mut().find(|c| c.category_hash == category_hash)
                .ok_or("unmatched garment")?;
            if item.component_hash != 0 {
                return Err("duplicate shop");
            }
            item.wearable_state_hash = out_state[0] as u32;
            item.kind = self.check_wearable_candidate(comp_hash, item.wearable_state_hash)?;
            item.component_hash = comp_hash;
        }
        if exact && snaps[..len].iter().any(|c| fitting_clothing(c.category_hash) && c.component_hash == 0) {
            return Err("missing shop");
        }
        snaps[..len].sort_unstable_by_key(|c| (
            c.layer_order, c.category_hash, c.component_hash, c.drawable_hash,
            c.albedo_hash, c.normal_hash, c.material_hash, c.palette_hash, c.tint0, c.tint1, c.tint2,
        ));
        Ok(len)
    }

    fn exact_wardrobe_ready(&self) -> bool {
        use crate::rdr2_natives::*;
        self.safety_gate.is_some_and(SafetyGate::is_confirmed)
            && self.mode == LiveBackendMode::DirectRage
            && self.owner_resolver_available()
            && [
                DOES_ENTITY_EXIST, GET_ENTITY_MODEL, GET_META_PED_TYPE, GET_NUM_COMPONENTS_IN_PED,
                GET_META_PED_COMPONENT_CATEGORY, GET_SHOP_PED_COMPONENT_AT_INDEX, GET_SHOP_PED_COMPONENT_CATEGORY,
                GET_META_PED_ASSET_GUID, GET_META_PED_ASSET_TINT,
                GET_SHOP_ITEM_NUM_WEARABLE_STATES, GET_SHOP_ITEM_WEARABLE_STATE_BY_INDEX,
                REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY, APPLY_SHOP_ITEM_TO_PED,
                UPDATE_SHOP_ITEM_WEARABLE_STATE, SET_META_PED_TAG, UPDATE_PED_VARIATION,
            ].into_iter().all(|hash| self.native_resolvable(hash))
    }

    /// Re-apply a previously snapshotted list of meta-ped shop components strictly inside-out,
    /// restoring wearable states and material tints, then flushing once with `UPDATE_PED_VARIATION`.
    fn restore_ped_shop_components(
        &mut self,
        actor: EntityHandle,
        owner: u64,
        model: u32,
        components: &[Rdr2ComponentSnapshot],
    ) -> bool {
        let ped = Self::resolve_entity_id(actor);
        if self.mode == LiveBackendMode::StubFallback || ped == 0 || components.is_empty()
            || owner == 0 || model == 0 || self.actor_owner_matches(actor, owner) != Some(true)
            || self.read_ped_model(ped) != model
            || components.iter().any(|c| !c.is_captured())
        {
            return false;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::arg_i32;
        let exists = self
            .call_native_readonly(rdr2_natives::DOES_ENTITY_EXIST, &[arg_i32(ped)])
            .is_some_and(|r| (r[0] & 1) != 0);
        if !exists {
            return false;
        }
        let mut ordered = components.to_vec();
        sort_rdr2_components_inside_out(&mut ordered);
        self.apply_ordered_components(actor, owner, model, &ordered, &ordered)
    }

    fn apply_ordered_components(
        &mut self, actor: EntityHandle, owner: u64, model: u32,
        ordered: &[Rdr2ComponentSnapshot], expected: &[Rdr2ComponentSnapshot],
    ) -> bool {
        use crate::scripthook_rdr2::{arg_bool, arg_i32};
        let ped = Self::resolve_entity_id(actor);
        if self.actor_owner_matches(actor, owner) != Some(true) || self.read_ped_model(ped) != model {
            return false;
        }
        let mut applied = true;
        for comp in ordered.iter().filter(|c| c.kind != ExactComponentKind::Retained) {
            if self.actor_owner_matches(actor, owner) != Some(true) || self.read_ped_model(ped) != model {
                return false;
            }
            applied &= self.call_native_readonly(
                rdr2_natives::APPLY_SHOP_ITEM_TO_PED,
                &[
                    arg_i32(ped),
                    u64::from(comp.component_hash),
                    arg_bool(true),
                    arg_bool(false),
                    arg_bool(true),
                ],
            ).is_some();
            if comp.wearable_state_hash != 0 {
                applied &= self.call_native_readonly(
                    rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE,
                    &[
                        arg_i32(ped),
                        u64::from(comp.component_hash),
                        u64::from(comp.wearable_state_hash),
                        arg_bool(true),
                        arg_bool(false),
                        arg_bool(false),
                    ],
                ).is_some();
            }
            applied &= self.call_native_readonly(
                rdr2_natives::SET_META_PED_TAG,
                &[
                    arg_i32(ped),
                    u64::from(comp.drawable_hash),
                    u64::from(comp.albedo_hash),
                    u64::from(comp.normal_hash),
                    u64::from(comp.material_hash),
                    u64::from(comp.palette_hash),
                    arg_i32(comp.tint0),
                    arg_i32(comp.tint1),
                    arg_i32(comp.tint2),
                ],
            ).is_some();
        }
        let mut readback = [Rdr2ComponentSnapshot::default(); 128];
        self.flush_ped_variation(ped)
            && applied
            && self.stable_outfit(actor, owner, model, &mut readback)
                .is_ok_and(|count| readback[..count] == *expected)
    }

    fn flush_ped_variation(&mut self, ped: i32) -> bool {
        // UPDATE_PED_VARIATION reallocates CPedDrawable / crSkeleton: invalidate cached pointers
        // immediately so worker-thread crSkeleton hooks never write into freed memory.
        self.invalidate_replaced_rig(ped, None);
        if self.mode == LiveBackendMode::StubFallback {
            return true;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};
        self.call_native_readonly(
            rdr2_natives::UPDATE_PED_VARIATION,
            &[
                arg_i32(ped),
                arg_bool(false),
                arg_bool(true),
                arg_bool(true),
                arg_bool(true),
                arg_bool(false),
            ],
        )
        .is_some()
    }

    /// Map virtual `backlot@*` showcase animation dictionaries to real RDR2 archive dicts
    /// (or `None` when the dict is a virtual `.bclip`-only animation driven via `crSkeleton::Update`).
    fn resolve_live_anim_dict(dict: &str) -> Option<&str> {
        match dict {
            "backlot@poc@floss" => {
                let stats = cr_skeleton_hook_stats();
                if stats.installed && stats.write_enabled {
                    None
                } else {
                    Some("amb_misc@world_human_drunk_dancing@male@male_b@idle_a")
                }
            }
            d if d.starts_with("backlot@") => None,
            other => Some(other),
        }
    }

    fn resolve_live_anim_pair<'a>(dict: &'a str, clip: &'a str) -> Option<(&'a str, &'a str)> {
        if dict == "backlot@poc@floss" {
            let stats = cr_skeleton_hook_stats();
            if stats.installed && stats.write_enabled {
                return None;
            }
            return Some((
                "amb_misc@world_human_drunk_dancing@male@male_b@idle_a",
                "idle_b",
            ));
        }
        Self::resolve_live_anim_dict(dict).map(|d| (d, clip))
    }

    fn translate_hash(&self, canonical_hash: u64) -> u64 {
        self.crossmap
            .as_ref()
            .and_then(|m| m.translate(canonical_hash))
            .unwrap_or(canonical_hash)
    }

    /// Binds the process safety gate. From then on no native reaches the game unless the gate
    /// is confirmed; while it is still unknown only the three session-probe natives pass.
    pub fn bind_safety_gate(&mut self, gate: &'static SafetyGate) {
        self.safety_gate = Some(gate);
    }

    /// Whether `canonical_hash` has something to call in the current mode. ScriptHook resolves
    /// natives itself at call time and offers no lookup, so there a connected export table is
    /// all that can be known; the direct table is checked entry by entry.
    fn native_resolvable(&self, canonical_hash: u64) -> bool {
        match self.mode {
            LiveBackendMode::StubFallback => false,
            LiveBackendMode::ScriptHookRdr2 => self.scripthook.is_some(),
            LiveBackendMode::DirectRage => self
                .direct_natives
                .resolve_handler_va(self.crossmap.as_ref(), canonical_hash)
                .is_some(),
        }
    }

    /// The capability inputs that cost only a few atomic loads: backend, gate and skeleton
    /// state. The per-native lookups and the renderer state are left off, so this is what the
    /// per-op pose path reads.
    fn core_capability_inputs(&self) -> LiveCapabilityInputs {
        let hook = cr_skeleton_hook_stats();
        LiveCapabilityInputs {
            mode: self.mode,
            backend_attached: match self.mode {
                LiveBackendMode::StubFallback => false,
                LiveBackendMode::ScriptHookRdr2 => self.scripthook.is_some(),
                LiveBackendMode::DirectRage => !self.direct_natives.is_empty(),
            },
            gate: self.safety_gate.map(SafetyGate::state),
            skeleton_symbols_configured: self.handle_to_entity_va != 0,
            skeleton_layout_verified: self.skeleton_layout.is_verified(),
            skeleton_hook_installed: hook.installed,
            skeleton_hook_write_enabled: hook.write_enabled,
            ..LiveCapabilityInputs::DETACHED
        }
    }

    /// Reads the state the live capability set is computed from. Allocates nothing.
    pub fn live_capability_inputs(&self) -> LiveCapabilityInputs {
        use crate::rdr2_natives;
        LiveCapabilityInputs {
            garment_natives_resolved: [
                rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
                rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE,
                rdr2_natives::APPLY_SHOP_ITEM_TO_PED,
                rdr2_natives::UPDATE_PED_VARIATION,
            ]
            .iter()
            .all(|&hash| self.native_resolvable(hash)),
            probe_natives_resolved: [
                rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
                rdr2_natives::GET_SHAPE_TEST_RESULT,
            ]
            .iter()
            .all(|&hash| self.native_resolvable(hash)),
            prompt_natives_resolved: [
                rdr2_natives::UI_PROMPT_REGISTER_BEGIN,
                rdr2_natives::UI_PROMPT_REGISTER_END,
            ]
            .iter()
            .all(|&hash| self.native_resolvable(hash)),
            custom_mesh_renderer_ready: active_render_backend() == ActiveRenderBackend::Dx12
                && global_overlay_queue().is_hook_installed(),
            ..self.core_capability_inputs()
        }
    }

    /// What this backend can really do right now. See [`compute_live_capabilities`].
    pub fn live_capabilities(&self) -> CapabilitySet {
        compute_live_capabilities(self.live_capability_inputs())
    }

    /// Whether a native issued now would reach the game: attached, and the gate allows it.
    fn natives_reach_game(&self) -> bool {
        compute_live_capabilities(self.core_capability_inputs())
            .contains(Capability::GameCommands)
    }

    /// Outcome of a skeleton pose request that asked for something. `resolved` says whether
    /// the actor's live skeleton and the bones the request needs were found.
    fn pose_outcome(&self, resolved: bool) -> OpOutcome {
        if !compute_live_capabilities(self.core_capability_inputs())
            .contains(Capability::SkeletonPose)
        {
            OpOutcome::Unsupported
        } else if resolved {
            OpOutcome::Applied
        } else {
            OpOutcome::Failed
        }
    }

    fn gate_allows_native(&self, canonical_hash: u64) -> bool {
        let Some(gate) = self.safety_gate else {
            return true;
        };
        match gate.state() {
            GateState::Confirmed => true,
            GateState::Unknown => SESSION_PROBE_NATIVES.contains(&canonical_hash),
            GateState::Tripped => false,
        }
    }

    #[allow(unsafe_code)]
    fn call_native_readonly(&self, canonical_hash: u64, args: &[u64]) -> Option<[u64; 3]> {
        if !self.gate_allows_native(canonical_hash) {
            return None;
        }
        match self.mode {
            LiveBackendMode::StubFallback => None,
            LiveBackendMode::ScriptHookRdr2 => {
                let sh = self.scripthook.as_ref()?;
                let hash = self.translate_hash(canonical_hash);
                // SAFETY: Caller (`Rage9Bridge`) enforces execution strictly on the RAGE script fiber,
                // and `invoke_raw_slots` executes inside `crate::seh::try_seh`.
                unsafe { sh.invoke_raw_slots(hash, args) }.ok().flatten()
            }
            LiveBackendMode::DirectRage => {
                let mut ctx = ScrNativeCallContext::new();
                if SESSION_PROBE_NATIVES.contains(&canonical_hash)
                    || matches!(canonical_hash, rdr2_natives::DOES_STREAMED_TXD_EXIST | rdr2_natives::HAS_STREAMED_TXD_LOADED)
                {
                    ctx.mark_bool_unwritten();
                }
                for &arg in args {
                    if !ctx.push_u64(arg) {
                        return None;
                    }
                }
                // SAFETY: Caller enforces active RAGE script fiber; handler invokes inside MSVC SEH.
                let ok = unsafe {
                    self.direct_natives
                        .invoke_live_seh(self.crossmap.as_ref(), canonical_hash, &mut ctx)
                }
                .ok()?;
                ok.then_some([
                    ctx.result_storage[0],
                    ctx.result_storage[1],
                    ctx.result_storage[2],
                ])
            }
        }
    }

    fn start_surface_ray(&self, origin: [f32; 3], end: [f32; 3], ignore_ent: i32) -> Option<i32> {
        use crate::scripthook_rdr2::{arg_f32, arg_i32};

        self.call_native_readonly(
            rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
            &[
                arg_f32(origin[0]),
                arg_f32(origin[1]),
                arg_f32(origin[2]),
                arg_f32(end[0]),
                arg_f32(end[1]),
                arg_f32(end[2]),
                arg_i32(WorldProbeMask::GROUND_DEFAULT.bits() as i32),
                arg_i32(ignore_ent),
                arg_i32(7),
            ],
        )
        .map(|r| r[0] as i32)
    }

    fn finish_surface_ray(
        &self,
        sh_handle: i32,
        origin: [f32; 3],
        fallback_normal: Option<[f32; 3]>,
    ) -> Option<SurfaceHit> {
        use crate::scripthook_rdr2::arg_i32;

        // Rig evidence requires complete outputs, including an explicit
        // world hit (entity 0). Preserve the general raycast defaults.
        let strict = fallback_normal.is_none();
        let initial = if strict { f32::NAN } else { 0.0 };
        let mut hit_slot: u64 = 0;
        let mut end_coords = ScrVector3::from_array([initial; 3]);
        let mut surface_normal = ScrVector3::from_array([initial; 3]);
        let mut entity_hit_slot: u64 = if strict { u64::MAX } else { 0 };
        let ret = self.call_native_readonly(
            rdr2_natives::GET_SHAPE_TEST_RESULT,
            &[
                arg_i32(sh_handle),
                (&raw mut hit_slot) as usize as u64,
                (&raw mut end_coords) as usize as u64,
                (&raw mut surface_normal) as usize as u64,
                (&raw mut entity_hit_slot) as usize as u64,
            ],
        )?;
        // RAGE `GET_SHAPE_TEST_RESULT` returns status `2` (`SHAPETEST_STATUS_RESULTS_READY`).
        let status = ret[0] as i32;
        let hit = hit_slot as i32;
        if status != 2 || hit == 0 || (strict && (hit != 1 || (entity_hit_slot as i32) < 0)) {
            return None;
        }
        let hit_pos = [end_coords.x, end_coords.y, end_coords.z];
        let raw_n = [surface_normal.x, surface_normal.y, surface_normal.z];
        if !hit_pos.iter().all(|v| v.is_finite()) || !raw_n.iter().all(|v| v.is_finite()) {
            return None;
        }
        let n_len = (raw_n[0] * raw_n[0] + raw_n[1] * raw_n[1] + raw_n[2] * raw_n[2]).sqrt();
        let normal = if n_len.is_finite() && n_len > 1e-5 {
            [raw_n[0] / n_len, raw_n[1] / n_len, raw_n[2] / n_len]
        } else {
            fallback_normal?
        };
        let dx = hit_pos[0] - origin[0];
        let dy = hit_pos[1] - origin[1];
        let dz = hit_pos[2] - origin[2];
        let hit_dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if !hit_dist.is_finite() {
            return None;
        }
        let entity_hit = entity_hit_slot as i32;
        Some(SurfaceHit {
            position: hit_pos,
            normal,
            distance: hit_dist,
            hit_entity: (entity_hit != 0).then(|| EntityHandle::new(entity_hit as u32, 1)),
        })
    }

    fn push_cstr_ptr(&mut self, s: &str) -> u64 {
        self.string_arena.push_cstr(s) as usize as u64
    }

    /// Ground normal under an actor: one downward ray from the entity origin, through the
    /// existing gated surface probe, ignoring the actor itself. Reaches
    /// [`GROUND_NORMAL_PROBE_MARGIN_M`] below where the ground was measured, so an airborne
    /// actor gets the flat fallback rather than terrain far beneath it. Allocates nothing.
    fn probe_actor_ground_normal(
        &self,
        actor: EntityHandle,
        entity_origin: [f32; 3],
        ground_offset_m: f32,
    ) -> [f32; 3] {
        if !entity_origin.iter().all(|v| v.is_finite()) || !ground_offset_m.is_finite() {
            return FLAT_GROUND_NORMAL;
        }
        ground_normal_from_surface_hit(Rage9NativeOps::raycast_surface(
            self,
            entity_origin,
            [0.0, 0.0, -1.0],
            ground_offset_m.max(0.0) + GROUND_NORMAL_PROBE_MARGIN_M,
            &[actor],
        ))
    }

    fn query_focused_ped_id(&self, player_ped: i32) -> i32 {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        let Some(player_id) = self
            .call_native_readonly(rdr2_natives::PLAYER_ID, &[])
            .map(|r| r[0] as i32)
        else {
            return 0;
        };

        let mut target_slot: u64 = 0;
        let out_ptr = (&raw mut target_slot) as usize as u64;
        let mut found = self
            .call_native_readonly(
                rdr2_natives::GET_PLAYER_INTERACTION_TARGET_ENTITY,
                &[arg_i32(player_id), out_ptr, arg_bool(true), arg_bool(true)],
            )
            .is_some_and(|r| (r[0] & 1) != 0)
            && (target_slot as i32) > 0;

        if !found {
            target_slot = 0;
            let out_ptr2 = (&raw mut target_slot) as usize as u64;
            found = self
                .call_native_readonly(
                    rdr2_natives::GET_PLAYER_TARGET_ENTITY,
                    &[arg_i32(player_id), out_ptr2],
                )
                .is_some_and(|r| (r[0] & 1) != 0)
                && (target_slot as i32) > 0;
        }
        let target = target_slot as i32;
        if !found || target == player_ped {
            return 0;
        }
        let is_ped = self
            .call_native_readonly(rdr2_natives::IS_ENTITY_A_PED, &[arg_i32(target)])
            .is_some_and(|r| (r[0] & 1) != 0);
        if is_ped { target } else { 0 }
    }

    /// Safely walk a live decrypted RDR2 `fwBasePool` (`CPedPool` / `CVehiclePool`) inside a
    /// zero-`Drop` MSVC SEH block, converting active entity pointers into script handles via
    /// `fwScriptGuid::CreateGuid`.
    #[allow(unsafe_code)]
    fn enumerate_live_rage_pool_handles(
        module_base: u64,
        flag_rva: u64,
        key_rva: u64,
        val_rva: u64,
        decrypt_fn: fn(u8, u64, u64) -> u64,
        create_guid_rva: u64,
        max_handles: usize,
    ) -> Vec<i32> {
        if module_base == 0 || flag_rva == 0 || key_rva == 0 || val_rva == 0 || create_guid_rva == 0
        {
            return Vec::new();
        }
        #[cfg(target_os = "windows")]
        {
            use core::ffi::c_void;
            let cap = max_handles.min(128);
            let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::seh::try_seh(|| unsafe {
                    // ZERO `Drop` locals inside `try_seh`!
                    let mut buf = [0i32; 128];
                    let mut count = 0usize;
                    let is_plausible =
                        |p: usize| (0x0001_0000..=0x0000_7FFF_FFFF_FFFF).contains(&p);

                    let flag_ptr = (module_base + flag_rva) as usize;
                    let key_ptr = (module_base + key_rva) as usize;
                    let val_ptr = (module_base + val_rva) as usize;
                    let create_guid_va = (module_base + create_guid_rva) as usize;
                    if !is_plausible(flag_ptr)
                        || !is_plausible(key_ptr)
                        || !is_plausible(val_ptr)
                        || !is_plausible(create_guid_va)
                    {
                        return (buf, 0usize);
                    }
                    let is_set = *(flag_ptr as *const u8);
                    let key = *(key_ptr as *const u64);
                    let val = *(val_ptr as *const u64);
                    let pool_ptr = decrypt_fn(is_set, key, val) as usize;
                    if !is_plausible(pool_ptr) {
                        return (buf, 0usize);
                    }
                    // Verified `fwBasePool` offsets (`pe_image.bin` 0x010e62de..0x010e6304):
                    // +0x08 m_PoolAddress, +0x10 m_Flags, +0x18 m_Size, +0x1C m_ItemSize.
                    let data_base = *((pool_ptr + 0x08) as *const usize);
                    let flags_ptr = *((pool_ptr + 0x10) as *const usize);
                    let size = *((pool_ptr + 0x18) as *const u32) as usize;
                    let item_size = *((pool_ptr + 0x1C) as *const u32) as usize;
                    if !is_plausible(data_base)
                        || !is_plausible(flags_ptr)
                        || size == 0
                        || size > 16_384
                        || !(16..=65_536).contains(&item_size)
                    {
                        return (buf, 0usize);
                    }
                    let create_guid: unsafe extern "C" fn(*mut c_void) -> i32 =
                        core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> i32>(
                            create_guid_va,
                        );
                    for i in 0..size {
                        if count >= cap {
                            break;
                        }
                        let flag = *((flags_ptr + i) as *const u8);
                        if !is_rage_pool_slot_active(flag) {
                            continue;
                        }
                        let ent_ptr = data_base + i * item_size;
                        let guid = create_guid(ent_ptr as *mut c_void);
                        if guid > 0 {
                            buf[count] = guid;
                            count += 1;
                        }
                    }
                    (buf, count)
                })
            }));
            match probe {
                Ok(Ok((buf, count))) => buf[..count].to_vec(),
                _ => Vec::new(),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (decrypt_fn, max_handles);
            Vec::new()
        }
    }

    #[allow(unsafe_code)]
    fn query_live_peds_and_vehicles(&self, player_ped: i32) -> (Vec<i32>, Vec<i32>, i32) {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32, decode_vec3};

        let mut peds = match (&self.mode, &self.scripthook) {
            (LiveBackendMode::ScriptHookRdr2, Some(sh)) => {
                // SAFETY: Executed on active RAGE script fiber with SEH inside `world_get_all_peds`.
                unsafe { sh.world_get_all_peds(128) }
            }
            (LiveBackendMode::DirectRage, _) => {
                let mut found = Vec::new();
                // 1. Primary safe script-fiber discovery via `GET_PED_NEARBY_PEDS` using an
                //    aligned 64-bit `scrValue` array buffer (`buf[0] = max_count`).
                if player_ped != 0 {
                    let mut scr_buf = [0u64; 65];
                    scr_buf[0] = 64;
                    let count = self
                        .call_native_readonly(
                            rdr2_natives::GET_PED_NEARBY_PEDS,
                            &[
                                arg_i32(player_ped),
                                scr_buf.as_mut_ptr() as usize as u64,
                                arg_i32(-1),
                                arg_i32(-1),
                            ],
                        )
                        .map(|r| (r[0] as i32).clamp(0, 64) as usize)
                        .unwrap_or(0);
                    for &slot in &scr_buf[1..=count] {
                        let h = slot as i32;
                        if h > 0 && !found.contains(&h) {
                            found.push(h);
                        }
                    }
                }
                // 2. Augment/fallback via decrypted `CPedPool` when discovered pool RVAs are configured.
                if found.is_empty() {
                    if let Some(ref syms) = self.rage_pool_symbols {
                        found = Self::enumerate_live_rage_pool_handles(
                            self.module_base,
                            syms.ped_pool_flag_rva,
                            syms.ped_pool_key_rva,
                            syms.ped_pool_val_rva,
                            decrypt_rdr2_ped_pool_ptr,
                            syms.fw_script_guid_create_rva,
                            128,
                        );
                    }
                }
                found
            }
            _ => Vec::new(),
        };
        if player_ped != 0 && !peds.contains(&player_ped) {
            peds.insert(0, player_ped);
        }
        let focused_ped = self.query_focused_ped_id(player_ped);
        if focused_ped != 0 && !peds.contains(&focused_ped) {
            peds.push(focused_ped);
        }
        let vehicles = match (&self.mode, &self.scripthook) {
            (LiveBackendMode::ScriptHookRdr2, Some(sh)) => {
                // SAFETY: Executed on active RAGE script fiber with SEH inside `world_get_all_vehicles`.
                unsafe { sh.world_get_all_vehicles(64) }
            }
            (LiveBackendMode::DirectRage, _) => {
                let mut found = Vec::new();
                if player_ped != 0 {
                    let mut scr_buf = [0u64; 33];
                    scr_buf[0] = 32;
                    let count = self
                        .call_native_readonly(
                            rdr2_natives::GET_PED_NEARBY_VEHICLES,
                            &[arg_i32(player_ped), scr_buf.as_mut_ptr() as usize as u64],
                        )
                        .map(|r| (r[0] as i32).clamp(0, 32) as usize)
                        .unwrap_or(0);
                    for &slot in &scr_buf[1..=count] {
                        let h = slot as i32;
                        if h > 0 && !found.contains(&h) {
                            found.push(h);
                        }
                    }
                }
                if found.is_empty() {
                    if let Some(ref syms) = self.rage_pool_symbols {
                        found = Self::enumerate_live_rage_pool_handles(
                            self.module_base,
                            syms.vehicle_pool_flag_rva,
                            syms.vehicle_pool_key_rva,
                            syms.vehicle_pool_val_rva,
                            decrypt_rdr2_vehicle_pool_ptr,
                            syms.fw_script_guid_create_rva,
                            64,
                        );
                    }
                }
                if found.is_empty() && player_ped != 0 {
                    if let Some(coords) = self
                        .call_native_readonly(
                            rdr2_natives::GET_ENTITY_COORDS,
                            &[arg_i32(player_ped), arg_bool(false), arg_bool(false)],
                        )
                        .map(decode_vec3)
                    {
                        if let Some(veh) = self
                            .call_native_readonly(
                                rdr2_natives::GET_CLOSEST_VEHICLE,
                                &[
                                    arg_f32(coords[0]),
                                    arg_f32(coords[1]),
                                    arg_f32(coords[2]),
                                    arg_f32(60.0),
                                    0,
                                    arg_i32(70),
                                ],
                            )
                            .map(|r| r[0] as i32)
                            .filter(|&v| v > 0)
                        {
                            found.push(veh);
                        }
                    }
                }
                found
            }
            _ => Vec::new(),
        };
        (peds, vehicles, focused_ped)
    }

    /// Increment or decrement story-mode player cash balance in cents via RDR2 money natives.
    pub fn adjust_cash_cents(&mut self, delta_cents: i32) -> i32 {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::arg_i32;

        if self.mode == LiveBackendMode::StubFallback {
            return 0;
        }
        if delta_cents > 0 {
            let _ = self.call_native_readonly(
                rdr2_natives::MONEY_INCREMENT_CASH_BALANCE,
                &[arg_i32(delta_cents), 0x2FA7_9502],
            );
        } else if delta_cents < 0 {
            let amount = delta_cents.saturating_abs();
            let _ = self.call_native_readonly(
                rdr2_natives::MONEY_DECREMENT_CASH_BALANCE,
                &[arg_i32(amount), 0, 0x2FA7_9502],
            );
        }
        let balance = self
            .call_native_readonly(rdr2_natives::MONEY_GET_CASH_BALANCE, &[])
            .map(|r| r[0] as i32)
            .unwrap_or(0);
        self.record_native_trace(
            "ADJUST_CASH",
            format!("delta_cents={delta_cents} new_balance_cents={balance}"),
            true,
        );
        balance
    }

    /// Grant a weapon (e.g. `joaat("WEAPON_REVOLVER_CATTLEMAN")`) to `ped`.
    pub fn give_weapon(
        &mut self,
        ped: EntityHandle,
        weapon_hash: u32,
        ammo: i32,
        equip_now: bool,
    ) -> bool {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        let ped_id = Self::resolve_entity_id(ped);
        if self.mode == LiveBackendMode::StubFallback || ped_id == 0 {
            return false;
        }
        self.call_native_readonly(
            rdr2_natives::GIVE_DELAYED_WEAPON_TO_PED,
            &[
                arg_i32(ped_id),
                u64::from(weapon_hash),
                arg_i32(ammo.max(0)),
                arg_bool(equip_now),
                0x2CD4_19DC, // ADD_REASON_DEFAULT
            ],
        )
        .is_some()
    }

    /// Request a vehicle model stream and spawn when already resident, returning its handle.
    pub fn spawn_vehicle_at(
        &mut self,
        model_hash: u32,
        pos: [f32; 3],
        heading_deg: f32,
    ) -> Option<EntityHandle> {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32};

        if self.mode == LiveBackendMode::StubFallback || model_hash == 0 {
            return None;
        }
        let _ = self.call_native_readonly(
            rdr2_natives::REQUEST_MODEL,
            &[u64::from(model_hash), arg_bool(false)],
        );
        let loaded = self
            .call_native_readonly(rdr2_natives::HAS_MODEL_LOADED, &[u64::from(model_hash)])
            .is_some_and(|r| (r[0] & 1) != 0);
        if !loaded {
            if self.pending_vehicle_spawns.len() < 8 {
                self.pending_vehicle_spawns
                    .push((model_hash, pos, heading_deg, 120));
            }
            return None;
        }
        let res = self.call_native_readonly(
            rdr2_natives::CREATE_VEHICLE,
            &[
                u64::from(model_hash),
                arg_f32(pos[0]),
                arg_f32(pos[1]),
                arg_f32(pos[2]),
                arg_f32(heading_deg),
                arg_bool(false), // isNetwork = false (strictly single-player)
                arg_bool(false),
                arg_bool(false),
                arg_bool(true),
            ],
        )?;
        if self.stream_ledger.refs(StreamResourceKind::Model, u64::from(model_hash)) == 0 {
            let _ = self.call_native_readonly(
                rdr2_natives::SET_MODEL_AS_NO_LONGER_NEEDED,
                &[u64::from(model_hash)],
            );
        }
        let handle_raw = res[0] as i32;
        (handle_raw != 0).then(|| EntityHandle::new(handle_raw as u32, 1))
    }
}

/// Ground normal reported when no usable surface was found.
const FLAT_GROUND_NORMAL: [f32; 3] = [0.0, 0.0, 1.0];

/// Flattest `normal.z` still accepted as ground: `cos(60 deg)`. A hit facing further sideways
/// is a wall, a ledge edge or the flank of a prop, not something an actor stands on.
const GROUND_NORMAL_MIN_UP: f32 = 0.5;

/// How far below the measured ground a ground-normal probe looks before giving up.
const GROUND_NORMAL_PROBE_MARGIN_M: f32 = 0.6;

/// Most ground-normal probes one world snapshot may issue.
const MAX_GROUND_NORMAL_PROBES_PER_SNAPSHOT: usize = 6;

/// Turns a downward surface hit into a ground normal, or [`FLAT_GROUND_NORMAL`] when there is
/// no hit or the surface is too steep to be ground.
fn ground_normal_from_surface_hit(hit: Option<SurfaceHit>) -> [f32; 3] {
    match hit {
        Some(h)
            if h.normal.iter().all(|v| v.is_finite()) && h.normal[2] >= GROUND_NORMAL_MIN_UP =>
        {
            h.normal
        }
        _ => FLAT_GROUND_NORMAL,
    }
}

impl Rage9NativeOps for Win32Rage9Ops {
    fn test_actor(&mut self, command: TestActorCommand) -> Result<TestActorStatus, &'static str> {
        self.advance_test_actor(command)
    }

    fn reset_bench_stage(
        &mut self,
        anchor_pos: Option<[f32; 3]>,
        anchor_heading_deg: Option<f32>,
    ) -> Result<BenchStageAnchor, &'static str> {
        Win32Rage9Ops::reset_bench_stage(self, anchor_pos, anchor_heading_deg)
    }

    fn capabilities(&self) -> BridgeCapabilities {
        BridgeCapabilities {
            live: self.live_capabilities(),
            ..planned_rage9_capabilities()
        }
    }

    fn is_entity_valid(&self, handle: EntityHandle) -> bool {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.is_entity_valid(handle);
        }
        let ent = Self::resolve_entity_id(handle);
        if ent == 0 || self.retirement_overflow || self.retired_peds.contains(&ent)
            || !self.cached_owner_current(ent)
        {
            return false;
        }
        self.call_native_readonly(
            crate::rdr2_natives::DOES_ENTITY_EXIST,
            &[crate::scripthook_rdr2::arg_i32(ent)],
        )
        .is_some_and(|r| (r[0] & 1) != 0)
    }

    fn is_online_session_active(&mut self) -> bool {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.is_online_session_active();
        }
        self.probe_session() != SessionProbe::SinglePlayer
    }

    fn probe_session(&mut self) -> SessionProbe {
        if self.mode == LiveBackendMode::StubFallback {
            // Loaded but not attached: there is nothing to ask, so nothing is proved.
            return if self.inner.is_online_session_active() {
                SessionProbe::Online
            } else {
                SessionProbe::Unknown
            };
        }
        let answers = SESSION_PROBE_NATIVES.map(|hash| {
            if let LiveBackendMode::ScriptHookRdr2 = self.mode {
                let sh = self.scripthook.as_ref()?;
                // SAFETY: same active fiber contract as call_native_readonly.
                // The canary is internal to this probe, never a general grant.
                #[allow(unsafe_code)]
                return unsafe {
                    sh.probe_session_bool(
                        self.translate_hash(rdr2_natives::GET_FRAME_COUNT),
                        self.translate_hash(hash),
                        || !self.gate_allows_native(hash),
                    )
                }.ok().flatten();
            }
            match self.call_native_readonly(hash, &[])?[0] as u32 {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            }
        });
        SessionProbe::from_answers(&answers)
    }

    fn backend_mode_label(&self) -> &'static str {
        match self.mode {
            LiveBackendMode::StubFallback => "stub",
            LiveBackendMode::ScriptHookRdr2 => "scripthook",
            LiveBackendMode::DirectRage => "direct_rage",
        }
    }

    fn invoke_live_native(
        &mut self,
        name_or_hash: &str,
        args: &[LiveNativeArg],
    ) -> LiveNativeCallResult {
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, decode_vec3};

        if self.mode == LiveBackendMode::StubFallback {
            return LiveNativeCallResult {
                ok: false,
                native_name: name_or_hash.to_string(),
                error: Some("backend is StubFallback (not attached to live RAGE script fiber)".into()),
                ..LiveNativeCallResult::default()
            };
        }
        let Some((hash, name)) = rdr2_natives::resolve_native_name_or_hash(name_or_hash) else {
            return LiveNativeCallResult {
                ok: false,
                native_name: name_or_hash.to_string(),
                error: Some(format!(
                    "unknown native `{name_or_hash}` (use a canonical RDR2 name or 0x<hex> hash)"
                )),
                ..LiveNativeCallResult::default()
            };
        };
        if args.len() > MAX_NATIVE_ARGS {
            return LiveNativeCallResult {
                ok: false,
                native_name: name,
                native_hash_hex: format!("0x{hash:016X}"),
                error: Some(format!("too many args ({} > {MAX_NATIVE_ARGS})", args.len())),
                ..LiveNativeCallResult::default()
            };
        }

        let mut raw_args = Vec::with_capacity(args.len());
        for arg in args {
            match arg {
                LiveNativeArg::Int(v) => raw_args.push(*v as u64),
                LiveNativeArg::Float(f) => raw_args.push(arg_f32(*f)),
                LiveNativeArg::Bool(b) => raw_args.push(arg_bool(*b)),
                LiveNativeArg::Str(s) => {
                    if let Some(j) = s.strip_prefix("joaat:") {
                        raw_args.push(u64::from(rdr2_natives::joaat(j)));
                    } else {
                        raw_args.push(self.push_cstr_ptr(s));
                    }
                }
            }
        }

        let res = self.call_native_readonly(hash, &raw_args);
        match res {
            Some(ret) => {
                let ret_i32 = ret[0] as i32;
                let ret_f32 = f32::from_bits(ret[0] as u32);
                let ret_bool = (ret[0] & 1) != 0;
                let ret_vec3 = decode_vec3(ret);
                if !matches!(
                    name.as_str(),
                    "GET_ENTITY_COORDS" | "GET_ENTITY_ROTATION" | "GET_PED_BONE_COORDS"
                ) {
                    self.record_native_trace(
                        "CALL_NATIVE",
                        format!("{name}(argc={}) -> i32={ret_i32} f32={ret_f32:.3} raw=0x{:x}", raw_args.len(), ret[0]),
                        true,
                    );
                }
                LiveNativeCallResult {
                    ok: true,
                    native_name: name,
                    native_hash_hex: format!("0x{hash:016X}"),
                    ret_raw: ret,
                    ret_i32,
                    ret_f32,
                    ret_bool,
                    ret_vec3,
                    error: None,
                }
            }
            None => {
                self.record_native_trace(
                    "CALL_NATIVE",
                    format!("{name}(0x{hash:016X}) failed (unresolved handler or SEH fault)"),
                    false,
                );
                LiveNativeCallResult {
                    ok: false,
                    native_name: name,
                    native_hash_hex: format!("0x{hash:016X}"),
                    error: Some("native handler unresolved or faulted under SEH".into()),
                    ..LiveNativeCallResult::default()
                }
            }
        }
    }

    fn recent_native_traces(&self, limit: usize) -> Vec<LiveNativeTraceEntry> {
        let cap = if limit == 0 { 64 } else { limit.min(256) };
        let skip = self.native_trace.len().saturating_sub(cap);
        self.native_trace.iter().skip(skip).cloned().collect()
    }

    fn inspect_live_skeleton(
        &mut self,
        actor_raw: u32,
        set_write_enabled: Option<bool>,
    ) -> LiveSkeletonInspectResult {
        if let Some(en) = set_write_enabled {
            set_cr_skeleton_hook_write_enabled(en);
            self.record_native_trace(
                "CR_SKELETON_HOOK",
                format!("set_write_enabled={en}"),
                true,
            );
        }
        let stats = cr_skeleton_hook_stats();
        let mut out = LiveSkeletonInspectResult {
            hook_installed: stats.installed,
            hook_write_enabled: stats.write_enabled,
            hook_update_va_hex: format!("0x{:X}", stats.update_va),
            hook_handle_to_entity_va_hex: format!("0x{:X}", self.handle_to_entity_va),
            hook_total_calls: stats.total_update_calls,
            hook_matched_calls: stats.matched_update_calls,
            hook_bones_written: stats.bones_written_total,
            hook_post_facial_written: stats.post_facial_bones_written,
            hook_pre_expr_calls: stats.pre_expr_calls,
            hook_pre_expr_dofs_written: stats.pre_expr_dofs_written,
            hook_ik_pins_solved: stats.ik_pins_solved_total,
            hook_six_dof_solved: stats.six_dof_effectors_solved,
            six_dof_wrist_clamped_count: stats.six_dof_wrist_clamped_count,
            max_elbow_twist_deg: stats.max_elbow_twist_deg,
            hook_self_collision_pushouts: stats.self_collision_pushouts,
            hook_seh_faults: stats.seh_faults,
            ..LiveSkeletonInspectResult::default()
        };
        if self.mode == LiveBackendMode::StubFallback {
            out.error = Some("backend is StubFallback".into());
            return out;
        }
        let entity_id = if actor_raw != 0 {
            (actor_raw & 0x7FFF_FFFF) as i32
        } else {
            self.call_native_readonly(crate::rdr2_natives::PLAYER_PED_ID, &[])
                .map_or(0, |r| r[0] as i32)
        };
        out.entity_id = entity_id;
        if entity_id == 0 {
            out.error = Some("player ped handle is 0".into());
            return out;
        }
        if self.handle_to_entity_va == 0 {
            out.error = Some("handle_to_entity_va was not resolved at bootstrap".into());
            return out;
        }
        let snap = match read_live_entity_skeleton(
            self.handle_to_entity_va,
            entity_id,
            &self.skeleton_layout,
        ) {
            Ok(s) => s,
            Err(e) => {
                out.error = Some(e);
                return out;
            }
        };
        out.ok = true;
        out.entity_ptr_hex = format!("0x{:X}", snap.entity_ptr);
        out.cr_skeleton_ptr_hex = format!("0x{:X}", snap.cr_skeleton_ptr);
        out.transforms_ptr_hex = format!("0x{:X}", snap.transforms_ptr);
        out.num_sub_skeletons = snap.num_sub_skeletons;
        out.total_bones = snap.total_bones;
        out.skel_scale = snap.skel_scale;
        out.sub_skeleton_attachments = snap
            .sub_skeleton_attachments
            .iter()
            .map(|&(sub_i, cnt, attach)| [sub_i, u32::from(cnt), u32::from(attach)])
            .collect();
        let mut pre_ik_bones = Vec::new();
        if self
            .skeleton_queue
            .read_pre_ik_pose(snap.cr_skeleton_ptr, &mut pre_ik_bones)
            .is_some()
        {
            let cached_opt = self.live_skeleton_cache.get(&entity_id);
            let mut max_err_m = 0.0f32;
            for (canon_id, pre_tf) in &pre_ik_bones {
                let live_idx_opt = cached_opt
                    .and_then(|c| {
                        c.canonical_bone_indices
                            .iter()
                            .find_map(|&(cid, lidx, _)| (cid == *canon_id).then_some(lidx as usize))
                    })
                    .or_else(|| {
                        if *canon_id == backlot_bridge::bones::SKEL_ROOT {
                            Some(0)
                        } else {
                            let eng_id = self.bone_map.to_engine(CanonicalBoneId(*canon_id)).0;
                            snap.find_bone_by_engine_id(eng_id)
                                .map(|b| b.bone_index as usize)
                        }
                    });
                if let Some(live_idx) = live_idx_opt {
                    if let Some(post_pos) = snap.bone_world_pos(live_idx) {
                        let dx = pre_tf.position[0] - post_pos[0];
                        let dy = pre_tf.position[1] - post_pos[1];
                        let dz = pre_tf.position[2] - post_pos[2];
                        let d = (dx * dx + dy * dy + dz * dz).sqrt();
                        if d.is_finite() {
                            max_err_m = max_err_m.max(d);
                        }
                    }
                }
            }
            out.pre_ik_vs_post_ik_max_err_mm = max_err_m * 1000.0;
        }
        // Legacy flat worker-thread foot-floor clamp was replaced by Phase D terrain grounding.
        out.cached_foot_floor_z = None;
        if let Some(active) = self
            .active_skeleton_actors
            .values()
            .find(|e| Self::resolve_entity_id(e.actor) == entity_id)
        {
            for layer_entry in active.layers.values() {
                for layer in &layer_entry.resolved_layers {
                    for w in &layer.writes {
                        if !out.active_layer_bone_indices.contains(&w.bone_index) {
                            out.active_layer_bone_indices.push(w.bone_index);
                        }
                    }
                }
            }
        }

        const PROBE_BONES: &[(&str, u16)] = &[
            ("SKEL_ROOT", backlot_bridge::bones::SKEL_ROOT),
            ("SKEL_Pelvis", backlot_bridge::bones::SKEL_PELVIS),
            ("SKEL_Spine0", backlot_bridge::bones::SKEL_SPINE0),
            ("SKEL_Spine2", backlot_bridge::bones::SKEL_SPINE2),
            ("SKEL_Head", backlot_bridge::bones::SKEL_HEAD),
            ("SKEL_L_UpperArm", backlot_bridge::bones::SKEL_L_UPPER_ARM),
            ("SKEL_L_Forearm", backlot_bridge::bones::SKEL_L_FOREARM),
            ("SKEL_L_Hand", backlot_bridge::bones::SKEL_L_HAND),
            ("SKEL_R_UpperArm", backlot_bridge::bones::SKEL_R_UPPER_ARM),
            ("SKEL_R_Forearm", backlot_bridge::bones::SKEL_R_FOREARM),
            ("SKEL_R_Hand", backlot_bridge::bones::SKEL_R_HAND),
            ("SKEL_L_Thigh", backlot_bridge::bones::SKEL_L_THIGH),
            ("SKEL_L_Calf", backlot_bridge::bones::SKEL_L_CALF),
            ("SKEL_L_Foot", backlot_bridge::bones::SKEL_L_FOOT),
            ("SKEL_R_Thigh", backlot_bridge::bones::SKEL_R_THIGH),
            ("SKEL_R_Calf", backlot_bridge::bones::SKEL_R_CALF),
            ("SKEL_R_Foot", backlot_bridge::bones::SKEL_R_FOOT),
        ];

        for &(name, canon_id) in PROBE_BONES {
            let eng_id = self.bone_map.to_engine(CanonicalBoneId(canon_id)).0;
            let bone_opt = if canon_id == backlot_bridge::bones::SKEL_ROOT {
                snap.rest_bones.first()
            } else {
                snap.find_bone_by_engine_id(eng_id)
            };
            if let Some(bone) = bone_opt {
                let obj_pos = snap
                    .object_positions
                    .get(bone.bone_index as usize)
                    .copied()
                    .unwrap_or([0.0; 3]);
                let local_rot = snap.local_rotations.get(bone.bone_index as usize).copied();
                let local_pos = snap.local_positions.get(bone.bone_index as usize).copied();
                let computed_world = snap.bone_world_pos(bone.bone_index as usize);
                let native_world = self
                    .call_native_readonly(
                        crate::rdr2_natives::GET_PED_BONE_COORDS,
                        &[
                            crate::scripthook_rdr2::arg_i32(entity_id),
                            u64::from(bone.engine_bone_id),
                            crate::scripthook_rdr2::arg_f32(0.0),
                            crate::scripthook_rdr2::arg_f32(0.0),
                            crate::scripthook_rdr2::arg_f32(0.0),
                        ],
                    )
                    .map(crate::scripthook_rdr2::decode_vec3);
                let delta_m = match (computed_world, native_world) {
                    (Some(a), Some(b)) => {
                        let dx = a[0] - b[0];
                        let dy = a[1] - b[1];
                        let dz = a[2] - b[2];
                        Some((dx * dx + dy * dy + dz * dz).sqrt())
                    }
                    _ => None,
                };
                out.bones.push(LiveSkeletonBoneSample {
                    name: name.to_string(),
                    canonical_bone_id: canon_id,
                    engine_bone_id: bone.engine_bone_id,
                    bone_index: bone.bone_index,
                    parent_index: bone.parent_index,
                    object_pos: obj_pos,
                    default_rot: Some(bone.default_rot),
                    local_rot,
                    local_pos,
                    computed_world_pos: computed_world,
                    native_world_pos: native_world,
                    delta_m,
                });
            }
        }
        // Spike 0.2: append key right-arm `.yed` expression helper & sleeve bones so live
        // pre-expression transfer functions can be measured directly via `live skeleton`.
        const HELPER_PROBE_NAMES: &[&str] = &[
            "SKEL_R_Clavicle",
            "RB_R_ArmRoll",
            "RB_R_Shoulder01",
            "RB_R_Shoulder02",
            "MSL_R_Deltoid",
            "PH_R_ShoulderRootTwist",
            "SCALE_R_Forearm",
            "RB_R_ForeArmRoll",
            "RB_R_Wrist01",
            "RB_R_Wrist02",
            "RB_R_Wrist03",
            "MH_R_SleeveScaleSpring",
            "MH_R_SleeveScale01",
            "MH_R_SleeveScale02",
            "MH_R_CuffFlare",
            "PH_R_Hand",
            "UV_R_Wrist",
            "UV_R_WristJacket",
        ];
        for &helper_name in HELPER_PROBE_NAMES {
            if let Some(bone) = snap
                .rest_bones
                .iter()
                .find(|b| b.name.eq_ignore_ascii_case(helper_name))
            {
                let idx = bone.bone_index as usize;
                out.bones.push(LiveSkeletonBoneSample {
                    name: bone.name.clone(),
                    canonical_bone_id: backlot_bridge::resolve_bone_id(&bone.name),
                    engine_bone_id: bone.engine_bone_id,
                    bone_index: bone.bone_index,
                    parent_index: bone.parent_index,
                    object_pos: snap.object_positions.get(idx).copied().unwrap_or([0.0; 3]),
                    default_rot: Some(bone.default_rot),
                    local_rot: snap.local_rotations.get(idx).copied(),
                    local_pos: snap.local_positions.get(idx).copied(),
                    computed_world_pos: snap.bone_world_pos(idx),
                    native_world_pos: None,
                    delta_m: None,
                });
            }
        }

        // Watch this skeleton in `crmtNodeExpression(s)::Task` and report any captured `crFrame`
        // DOF writability census (`0..1280` bone indices + mover tracks, unioned across all
        // expression tasks executed on this skeleton).
        set_cr_frame_census_watch(snap.cr_skeleton_ptr);
        if let Some(raw) = read_cr_frame_census(snap.cr_skeleton_ptr) {
            let bit_set = |mask: &[u64; 20], idx: usize| -> bool {
                idx < 1280 && ((mask[idx >> 6] >> (idx & 63)) & 1) != 0
            };
            let mut canonical_rot_writable = Vec::new();
            let mut canonical_rot_missing = Vec::new();
            let mut canonical_trans_writable = Vec::new();
            for &(bone_name, canon_id) in backlot_bridge::bones::RAGE9_BIPED_V1_EXTENDED_BONES {
                let name = bone_name.to_string();
                let eng_id = self.bone_map.to_engine(CanonicalBoneId(canon_id)).0;
                let bone_opt = if canon_id == backlot_bridge::bones::SKEL_ROOT {
                    snap.rest_bones.first()
                } else {
                    snap.rest_bones
                        .iter()
                        .find(|b| {
                            !b.name.is_empty() && backlot_bridge::resolve_bone_id(&b.name) == canon_id
                        })
                        .or_else(|| snap.find_bone_by_engine_id(eng_id))
                };
                if let Some(b) = bone_opt {
                    let idx = b.bone_index as usize;
                    if bit_set(&raw.rot_writable_mask, idx) {
                        canonical_rot_writable.push(name.clone());
                    } else {
                        canonical_rot_missing.push(name.clone());
                    }
                    if bit_set(&raw.trans_writable_mask, idx) {
                        canonical_trans_writable.push(name);
                    }
                } else {
                    canonical_rot_missing.push(format!("{name}(absent)"));
                }
            }
            let mut helper_rot_writable = Vec::new();
            for &helper_name in HELPER_PROBE_NAMES {
                if let Some(b) = snap
                    .rest_bones
                    .iter()
                    .find(|b| b.name.eq_ignore_ascii_case(helper_name))
                {
                    if bit_set(&raw.rot_writable_mask, b.bone_index as usize) {
                        helper_rot_writable.push(b.name.clone());
                    }
                }
            }
            out.cr_frame_census = Some(backlot_bridge::LiveCrFrameDofCensus {
                frame_size: raw.frame_size,
                num_dofs: raw.num_dofs,
                has_pose_entries: raw.has_pose_entries,
                samples: raw.samples,
                mover_trans_writable: raw.mover_trans_writable,
                mover_rot_writable: raw.mover_rot_writable,
                canonical_rot_writable,
                canonical_rot_missing,
                canonical_trans_writable,
                helper_rot_writable,
            });
        }
        // Inspect live `@role:face.*` semantic facial bone resolution strictly within head-attached sub-skeletons.
        let inspect_comp_parents: Vec<i16> = (0..snap.rest_bones.len())
            .map(|idx| snap.composite_parent_index(idx as u16))
            .collect();
        let inspect_head_eng = self
            .bone_map
            .to_engine(CanonicalBoneId(backlot_bridge::bones::SKEL_HEAD))
            .0;
        let inspect_head_idx = snap.rest_bones.iter().position(|b| {
            (!b.name.is_empty()
                && backlot_bridge::resolve_bone_id(&b.name) == backlot_bridge::bones::SKEL_HEAD)
                || b.engine_bone_id == inspect_head_eng
        });
        let mut resolved_face: BTreeMap<&'static str, (u8, usize)> = BTreeMap::new();
        for (i, bone) in snap.rest_bones.iter().enumerate() {
            let in_facial_subskel = crate::facial_map::is_bone_in_facial_subskel(
                i,
                &snap.sub_skeleton_attachments,
                &inspect_comp_parents,
                inspect_head_idx,
            );
            for (role_tok, prio) in crate::facial_map::classify_facial_semantic_roles_strict(
                &bone.name,
                in_facial_subskel,
            ) {
                let prev = resolved_face.get(role_tok).map_or(0, |&(p, _)| p);
                if prio > prev {
                    resolved_face.insert(role_tok, (prio, i));
                }
            }
        }
        for (role_tok, (_, idx)) in &resolved_face {
            let b = &snap.rest_bones[*idx];
            out.facial_roles.push(format!(
                "{role_tok} -> `{}` (idx={}, eng_id={}, p={})",
                b.name, b.bone_index, b.engine_bone_id, b.parent_index
            ));
        }
        if resolved_face.len() < 7 {
            let sub0_n = snap
                .sub_skeleton_attachments
                .first()
                .map_or(0usize, |&(_, c, _)| c as usize);
            let sub1_names: Vec<String> = snap
                .rest_bones
                .iter()
                .skip(sub0_n)
                .filter(|b| !b.name.is_empty())
                .take(24)
                .map(|b| format!("{}(idx={},id={})", b.name, b.bone_index, b.engine_bone_id))
                .collect();
            if !sub1_names.is_empty() {
                out.facial_roles
                    .push(format!("sub1_sample: {}", sub1_names.join(", ")));
            }
        }
        out
    }

    fn export_rig_calibration(
        &mut self,
        actor_raw: u32,
        prop_models: &[String],
    ) -> Result<RigCalibration, String> {
        let engine_profile = if self.mode == LiveBackendMode::StubFallback {
            "stub_canonical"
        } else if self
            .bone_map
            .to_engine(CanonicalBoneId(backlot_bridge::bones::SKEL_PELVIS))
            .0
            == 56200
        {
            "rdr2_rage8"
        } else {
            "gta6_rage9"
        };
        let game_build = self.backend_mode_label();

        // Check registered test skeleton snapshot first (supports both live-mock & stub unit tests).
        let requested_id = (actor_raw & 0x7FFF_FFFF) as i32;
        if let Some(snap) = if requested_id != 0 {
            self.test_skeleton_snapshots.get(&requested_id).cloned()
        } else {
            self.test_skeleton_snapshots.values().next().cloned()
        } {
            let mut prop_geometries = Vec::new();
            for model_name in prop_models {
                let trimmed = model_name.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let model_joaat = crate::rdr2_natives::joaat(trimmed);
                let dims = self.query_model_dimensions(model_joaat).or_else(|| {
                    let canon_hash = backlot_bridge::hash_canonical_str(trimmed);
                    self.inner
                        .prop_model_min_max
                        .get(&canon_hash)
                        .or_else(|| self.inner.prop_model_min_max.get(&u64::from(model_joaat)))
                        .copied()
                });
                if let Some((min, max)) = dims {
                    prop_geometries.push(PropGeometry::from_min_max(trimmed, model_joaat, min, max));
                }
            }
            let resolved_actor = if actor_raw != 0 {
                actor_raw
            } else {
                snap.entity_id.max(0) as u32
            };
            return Ok(build_rig_calibration_from_snapshot(
                &snap,
                &self.bone_map,
                &self.retarget_profile,
                engine_profile,
                game_build,
                resolved_actor,
                0,
                &[],
                prop_geometries,
            ));
        }

        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.export_rig_calibration(actor_raw, prop_models);
        }

        let entity_id = if requested_id != 0 {
            requested_id
        } else {
            self.call_native_readonly(crate::rdr2_natives::PLAYER_PED_ID, &[])
                .map_or(0, |r| r[0] as i32)
        };
        if entity_id == 0 {
            return Err("player ped handle is 0".into());
        }
        if self.handle_to_entity_va == 0 {
            return Err("handle_to_entity_va was not resolved at bootstrap".into());
        }
        let snap = read_live_entity_skeleton(
            self.handle_to_entity_va,
            entity_id,
            &self.skeleton_layout,
        )?;
        let ped_model_hash = self
            .call_native_readonly(
                crate::rdr2_natives::GET_ENTITY_MODEL,
                &[crate::scripthook_rdr2::arg_i32(entity_id)],
            )
            .map_or(0, |r| u64::from(r[0] as u32));
        let ragdoll_capsules = if self.ragdoll_bounds_layout.is_verified() {
            read_live_ragdoll_capsules(
                self.handle_to_entity_va,
                entity_id,
                &self.ragdoll_bounds_layout,
            )
            .unwrap_or_default()
        } else {
            Vec::new()
        };

        let mut prop_geometries = Vec::new();
        for model_name in prop_models {
            let trimmed = model_name.trim();
            if trimmed.is_empty() {
                continue;
            }
            let model_joaat = crate::rdr2_natives::joaat(trimmed);
            if let Some((min, max)) = self.query_model_dimensions(model_joaat) {
                prop_geometries.push(PropGeometry::from_min_max(trimmed, model_joaat, min, max));
            }
        }

        let calib = build_rig_calibration_from_snapshot(
            &snap,
            &self.bone_map,
            &self.retarget_profile,
            engine_profile,
            game_build,
            entity_id as u32,
            ped_model_hash,
            &ragdoll_capsules,
            prop_geometries,
        );
        self.record_native_trace(
            "EXPORT_RIG_CALIBRATION",
            format!(
                "ped={entity_id} bones={} subs={} sockets={} landmarks={} props={}",
                calib.bones.len(),
                calib.sub_skeletons.len(),
                calib.prop_sockets.len(),
                calib.landmarks.len(),
                calib.prop_geometries.len(),
            ),
            true,
        );
        Ok(calib)
    }

    fn configure_runtime_tables(
        &mut self,
        address_lib: Option<AddressLib>,
        crossmap: Option<NativeCrossmap>,
        module_base: u64,
    ) {
        if address_lib.is_some() {
            self.address_lib = address_lib;
        }
        if crossmap.is_some() {
            self.crossmap = crossmap;
        }
        if module_base != 0 {
            self.module_base = module_base;
        }
    }

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.capture_snapshot(tick, out);
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32, decode_vec3};

        // Preserve persistent per-actor active skeleton layers across ticks so `has_active_override_for_ped`
        // accurately freezes `foot_floor_z` during 30-tick refreshes and sibling layers/actors are
        // never wiped mid-frame. Only clear `skeleton_queue` when zero active layers remain.
        self.skeleton_tick = tick;
        self.retired_peds.fill(0);
        self.retirement_overflow = false;
        // Never republish a second stale actor partway through pruning.
        let was_batching = self.in_command_batch;
        self.in_command_batch = true;
        let tracked = self.prune_vanished_scene_peds();
        self.validate_active_rigs();
        self.in_command_batch = was_batching;
        if self.skeleton_state_dirty
            || (self.active_skeleton_actors.is_empty() && self.skeleton_queue.has_active_overrides())
        {
            self.publish_active_skeleton_actors(tick);
        }

        out.clear_in_place();
        out.tick = tick;
        self.last_trace_tick = tick;
        self.string_arena.reset();

        // Pruning already discarded releases for changed owners. Stop/detach
        // before draining streams, so cancellation cannot start new work.
        self.resume_scene_releases();

        // Drain any queued vehicle spawns once their streamed model finishes loading.
        if !self.pending_vehicle_spawns.is_empty() {
            let pending = core::mem::take(&mut self.pending_vehicle_spawns);
            for (model_hash, pos, heading_deg, retries) in pending {
                let loaded = self
                    .call_native_readonly(rdr2_natives::HAS_MODEL_LOADED, &[u64::from(model_hash)])
                    .is_some_and(|r| (r[0] & 1) != 0);
                if loaded {
                    let _ = self.call_native_readonly(
                        rdr2_natives::CREATE_VEHICLE,
                        &[
                            u64::from(model_hash),
                            crate::scripthook_rdr2::arg_f32(pos[0]),
                            crate::scripthook_rdr2::arg_f32(pos[1]),
                            crate::scripthook_rdr2::arg_f32(pos[2]),
                            crate::scripthook_rdr2::arg_f32(heading_deg),
                            arg_bool(false),
                            arg_bool(false),
                            arg_bool(false),
                            arg_bool(true),
                        ],
                    );
                    if self.stream_ledger.refs(StreamResourceKind::Model, u64::from(model_hash)) == 0 {
                        let _ = self.call_native_readonly(
                            rdr2_natives::SET_MODEL_AS_NO_LONGER_NEEDED,
                            &[u64::from(model_hash)],
                        );
                    }
                } else if retries > 1 {
                    let _ = self.call_native_readonly(
                        rdr2_natives::REQUEST_MODEL,
                        &[u64::from(model_hash), arg_bool(false)],
                    );
                    self.pending_vehicle_spawns
                        .push((model_hash, pos, heading_deg, retries - 1));
                }
            }
        }

        // Drain any queued prop attachments once their streamed model finishes loading.
        if !self.pending_prop_attaches.is_empty() {
            let mut pending = core::mem::take(&mut self.pending_prop_attaches);
            pending.retain_mut(|item| {
                if !self.cached_owner_current(Self::resolve_entity_id(item.actor)) {
                    return true;
                }
                if self
                    .try_spawn_and_attach_live_prop(
                        item.actor,
                        item.scene,
                        item.prop_model_hash,
                        item.model_joaat,
                        item.bone_id,
                        item.offset_local,
                        item.rotation_local_euler_deg,
                    )
                    .is_none()
                    && item.retries > 1
                {
                    let _ = self.call_native_readonly(
                        rdr2_natives::REQUEST_MODEL,
                        &[u64::from(item.model_joaat), arg_bool(false)],
                    );
                    item.retries -= 1;
                    return true;
                }
                false
            });
            self.pending_prop_attaches = pending;
        }

        // Drain any queued animations once their streamed anim dict finishes loading.
        if !self.pending_anim_plays.is_empty() {
            let mut pending = core::mem::take(&mut self.pending_anim_plays);
            pending.retain_mut(|item| {
                if !self.cached_owner_current(item.ped) {
                    return true;
                }
                let d_ptr = self.push_cstr_ptr(&item.dict);
                let loaded = self
                    .call_native_readonly(rdr2_natives::HAS_ANIM_DICT_LOADED, &[d_ptr])
                    .is_some_and(|r| (r[0] & 1) != 0);
                if loaded {
                    let d_ptr2 = self.push_cstr_ptr(&item.dict);
                    let c_ptr = self.push_cstr_ptr(&item.clip);
                    let ok = self
                        .call_native_readonly(
                            rdr2_natives::TASK_PLAY_ANIM,
                            &[
                                arg_i32(item.ped),
                                d_ptr2,
                                c_ptr,
                                crate::scripthook_rdr2::arg_f32(item.blend_in_speed),
                                crate::scripthook_rdr2::arg_f32(item.blend_out_speed),
                                arg_i32(-1),
                                arg_i32(item.flags),
                                crate::scripthook_rdr2::arg_f32(item.phase),
                                arg_bool(false),
                                0,
                                arg_bool(false),
                                0,
                                arg_bool(false),
                            ],
                        )
                        .is_some();
                    self.record_native_trace(
                        "TASK_PLAY_ANIM",
                        format!(
                            "ped={} dict=`{}` clip=`{}` flags={} (async) ok={ok}",
                            item.ped, item.dict, item.clip, item.flags
                        ),
                        ok,
                    );
                } else if item.retries > 1 {
                    let d_ptr2 = self.push_cstr_ptr(&item.dict);
                    let _ = self.call_native_readonly(rdr2_natives::REQUEST_ANIM_DICT, &[d_ptr2]);
                    item.retries -= 1;
                    return true;
                } else {
                    self.record_native_trace(
                        "TASK_PLAY_ANIM",
                        format!(
                            "ped={} dict=`{}` clip=`{}` timed out waiting for dict load",
                            item.ped, item.dict, item.clip
                        ),
                        false,
                    );
                }
                false
            });
            self.pending_anim_plays = pending;
        }

        // Capture live RAGE rendered camera pose & FOV for 3D overlay projection and Freecam init.
        let cam_pos = self
            .call_native_readonly(rdr2_natives::GET_FINAL_RENDERED_CAM_COORD, &[])
            .map(decode_vec3)
            .filter(|p| p.iter().all(|v| v.is_finite()) && (p[0] != 0.0 || p[1] != 0.0 || p[2] != 0.0))
            .or_else(|| {
                self.call_native_readonly(rdr2_natives::GET_GAMEPLAY_CAM_COORD, &[])
                    .map(decode_vec3)
                    .filter(|p| p.iter().all(|v| v.is_finite()) && (p[0] != 0.0 || p[1] != 0.0 || p[2] != 0.0))
            });
        let cam_rot_deg = self
            .call_native_readonly(rdr2_natives::GET_FINAL_RENDERED_CAM_ROT, &[arg_i32(2)])
            .map(decode_vec3)
            .filter(|r| r.iter().all(|v| v.is_finite()))
            .or_else(|| {
                self.call_native_readonly(rdr2_natives::GET_GAMEPLAY_CAM_ROT, &[arg_i32(2)])
                    .map(decode_vec3)
                    .filter(|r| r.iter().all(|v| v.is_finite()))
            });
        let cam_fov = self
            .call_native_readonly(rdr2_natives::GET_FINAL_RENDERED_CAM_FOV, &[])
            .map(|r| f32::from_bits(r[0] as u32))
            .filter(|v| v.is_finite() && *v >= 10.0 && *v <= 145.0)
            .or_else(|| {
                self.call_native_readonly(rdr2_natives::GET_GAMEPLAY_CAM_FOV, &[])
                    .map(|r| f32::from_bits(r[0] as u32))
                    .filter(|v| v.is_finite() && *v >= 10.0 && *v <= 145.0)
            })
            .unwrap_or(50.0);
        if let (Some(pos), Some(rot_deg)) = (cam_pos, cam_rot_deg) {
            let pitch = rot_deg[0].to_radians();
            let roll = rot_deg[1].to_radians();
            let yaw = rot_deg[2].to_radians();
            let q = glam::Quat::from_rotation_z(yaw)
                * glam::Quat::from_rotation_x(pitch)
                * glam::Quat::from_rotation_y(roll);
            out.listener_transform = Some(TransformPod::from_glam(glam::Vec3::from_array(pos), q));
            out.camera_fov_deg = cam_fov;
        }

        // Sample mouse/gamepad look & move axes only while an unlocked scripted camera is active
        // so normal gameplay pays zero extra native calls.
        if self.freecam_handle != 0 {
            let sample_axis = |control_hash: u32| -> f32 {
                self.call_native_readonly(
                    rdr2_natives::GET_DISABLED_CONTROL_NORMAL,
                    &[arg_i32(0), u64::from(control_hash)],
                )
                .map(|r| f32::from_bits(r[0] as u32))
                .filter(|v| v.is_finite())
                .unwrap_or(0.0)
                .clamp(-10.0, 10.0)
            };
            out.camera_look_xy = [
                sample_axis(rdr2_natives::INPUT_LOOK_LR),
                sample_axis(rdr2_natives::INPUT_LOOK_UD),
            ];
            out.camera_move_xy = [
                sample_axis(rdr2_natives::INPUT_MOVE_LR),
                sample_axis(rdr2_natives::INPUT_MOVE_UD),
            ];
        }

        let delta_sec = self
            .call_native_readonly(rdr2_natives::GET_FRAME_TIME, &[])
            .map(|r| f32::from_bits(r[0] as u32))
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(1.0 / 60.0)
            .clamp(0.0005, 0.25);
        out.delta_sec = delta_sec;
        self.sim_time_accum_sec += delta_sec as f64;
        out.sim_time_sec = self.sim_time_accum_sec;

        let player_ped = self
            .call_native_readonly(rdr2_natives::PLAYER_PED_ID, &[])
            .map(|r| r[0] as i32)
            .unwrap_or(0);
        if player_ped != 0 {
            self.last_player_ped_id = player_ped;
            out.player_handle = EntityHandle::new(player_ped as u32, 1);
        }
        // Before the peds are read, so the snapshot sees held actors where they belong.
        self.enforce_scene_holds();

        let (mut peds, vehicles, focused_ped) = self.query_live_peds_and_vehicles(player_ped);
        if focused_ped != 0 {
            out.lock_on_target = Some(EntityHandle::new(focused_ped as u32, 1));
        }
        // The snapshot keeps at most 64 peds. Move the player, the focused ped and every
        // current scene actor to the front first (stable, in place, no allocation) so pool
        // order alone can never drop a scene actor from the snapshot and abort its scene.
        let mut front = 0usize;
        for i in 0..peds.len() {
            let ped = peds[i];
            if ped != 0 && (ped == player_ped || ped == focused_ped || self.is_scene_ped(ped)) {
                peds[front..=i].rotate_right(1);
                front += 1;
            }
        }
        let default_skel = SkeletonMetrics::preset_average();
        let mut ground_normal_probes = 0usize;

        // Nearby queries can omit a held or fitted actor entirely. Include these
        // owners without growing the pool vector or duplicating a snapshot.
        let retired = self.retired_peds;
        let omitted = tracked.into_iter().take_while(|&ped| ped != 0)
            .filter(|ped| !peds.contains(ped) && !retired.contains(ped));
        let test_ped = self.verified_test_ped().filter(|p| !retired.contains(p));
        let ordered = peds[..front].iter().copied().filter(|&p| p == player_ped)
            .chain(test_ped)
            .chain(peds[..front].iter().copied().chain(omitted)
                .chain(peds[front..].iter().copied())
                .filter(|&p| p != player_ped && Some(p) != test_ped));
        for ped_id in ordered.take(64) {
            if ped_id == 0 {
                continue;
            }
            let ped_arg = arg_i32(ped_id);
            let exists = self
                .call_native_readonly(rdr2_natives::DOES_ENTITY_EXIST, &[ped_arg])
                .is_some_and(|r| (r[0] & 1) != 0);
            if !exists {
                continue;
            }
            let rage_coords = self
                .call_native_readonly(
                    rdr2_natives::GET_ENTITY_COORDS,
                    &[ped_arg, arg_bool(false), arg_bool(false)],
                )
                .map(decode_vec3)
                .unwrap_or([0.0, 0.0, 0.0]);
            let heading_deg = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_HEADING, &[ped_arg])
                .map(|r| f32::from_bits(r[0] as u32))
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
            let velocity = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_VELOCITY, &[ped_arg])
                .map(decode_vec3)
                .unwrap_or([0.0, 0.0, 0.0]);
            let model_hash = if let Some(record) = self.ped_models.iter().find(|m| m.ped == ped_id) {
                u64::from(record.current)
            } else {
                let model = self.read_ped_model(ped_id);
                self.ped_models.push(PedModel { ped: ped_id, known: model, current: model });
                u64::from(model)
            };
            let hp = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_HEALTH, &[ped_arg])
                .map(|r| r[0] as i32 as f32)
                .unwrap_or(100.0);
            let max_hp = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_MAX_HEALTH, &[ped_arg])
                .map(|r| (r[0] as i32).max(1) as f32)
                .unwrap_or(100.0);
            let is_dead = self
                .call_native_readonly(rdr2_natives::IS_ENTITY_DEAD, &[ped_arg])
                .is_some_and(|r| (r[0] & 1) != 0);
            let in_combat = self
                .call_native_readonly(rdr2_natives::IS_PED_IN_COMBAT, &[ped_arg, 0])
                .is_some_and(|r| (r[0] & 1) != 0);
            let is_ragdoll = self
                .call_native_readonly(rdr2_natives::IS_PED_RAGDOLL, &[ped_arg])
                .is_some_and(|r| (r[0] & 1) != 0);
            let in_vehicle = self
                .call_native_readonly(rdr2_natives::IS_PED_IN_ANY_VEHICLE, &[ped_arg, arg_bool(false)])
                .is_some_and(|r| (r[0] & 1) != 0);
            let using_scenario = self
                .call_native_readonly(rdr2_natives::IS_PED_USING_ANY_SCENARIO, &[ped_arg])
                .is_some_and(|r| (r[0] & 1) != 0);
            let attached_to_prop = self
                .call_native_readonly(rdr2_natives::IS_ENTITY_ATTACHED, &[ped_arg])
                .is_some_and(|r| (r[0] & 1) != 0);
            let vehicle_handle = if in_vehicle {
                self.call_native_readonly(
                    rdr2_natives::GET_VEHICLE_PED_IS_IN,
                    &[ped_arg, arg_bool(false)],
                )
                .map(|r| r[0] as i32)
                .filter(|&vh| vh != 0)
                .map(|vh| EntityHandle::new(vh as u32, 1))
            } else {
                None
            };

            let mut flags = ActorStateFlags::empty();
            if ped_id == player_ped {
                flags.insert(ActorStateFlags::IS_PLAYER);
            }
            if is_dead {
                flags.insert(ActorStateFlags::DEAD);
            }
            if in_combat {
                flags.insert(ActorStateFlags::IN_COMBAT);
            }
            if is_ragdoll {
                flags.insert(ActorStateFlags::RAGDOLL);
            }
            if in_vehicle {
                flags.insert(ActorStateFlags::IN_VEHICLE);
            }
            if using_scenario {
                flags.insert(ActorStateFlags::USING_SCENARIO);
            }
            if attached_to_prop {
                flags.insert(ActorStateFlags::ATTACHED_TO_PROP);
            }

            let handle = EntityHandle::new(ped_id as u32, 1);
            // Resolve cached live skeleton BEFORE deriving ground root so fallback capsule-to-sole
            // offset and grounded footwear heel calibration use measured skeleton/physics geometry
            // with zero hardcoded `0.9 m` / `25 mm` magic numbers.
            // Scene actors are always sampled: IK solved against default bones would aim at the
            // wrong shoulders/hips and jump when the ped crosses the 12-actor boundary.
            let mut cached_skel = if (ped_id == player_ped
                || ped_id == focused_ped
                || out.actors.len() < 12
                || self.is_scene_ped(ped_id))
                && self.owner_resolver_available()
            {
                self.resolve_or_refresh_cached_skeleton(ped_id)
            } else {
                None
            };
            if !self.skeleton_state_dirty {
                if let Some(receipt) = self
                    .active_skeleton_actors
                    .get(&handle)
                    .and_then(|s| s.layers.get(&BODY_LAYER))
                    .and_then(|layer| layer.fit.as_deref())
                {
                    flags.insert(ActorStateFlags::BODY_FIT_ACTIVE);
                    if receipt.confirmed(
                        cached_skel.as_ref().map(CachedLiveSkeleton::identity),
                        &self.skeleton_queue,
                    ) {
                        flags.insert(ActorStateFlags::BODY_FIT_CONFIRMED);
                    }
                }
            }
            let height_above_ground = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_HEIGHT_ABOVE_GROUND, &[ped_arg])
                .map(|r| f32::from_bits(r[0] as u32))
                .filter(|h| h.is_finite());
            let fallback_pelvis_offset_m = cached_skel
                .as_ref()
                .map_or(default_skel.pelvis_height_mm, |c| c.rest_metrics.pelvis_height_mm)
                as f32
                / 1000.0;
            let measured_ground_offset_m = match height_above_ground {
                Some(h) if (0.25..=1.50).contains(&h) => h,
                _ => fallback_pelvis_offset_m.clamp(0.40, 1.40),
            };
            // Latch `last_ground_offset_m` while the ped is standing under native RAGE control so
            // mid-scene kneeling/alignment never feeds oscillating `GET_ENTITY_HEIGHT_ABOVE_GROUND`
            // readings back into `set_actor_root_transform` (eliminating vertical entry jitter).
            let scene_work = self
                .active_skeleton_actors
                .get(&handle)
                .is_some_and(ActiveActorSkeletonState::has_scene_work);
            let ground_offset_m = if scene_work {
                *self
                    .last_ground_offset_m
                    .entry(ped_id)
                    .or_insert(measured_ground_offset_m)
            } else {
                self.last_ground_offset_m
                    .insert(ped_id, measured_ground_offset_m);
                measured_ground_offset_m
            };
            let ground_pos = rage_entity_coords_to_ground_root(rage_coords, ground_offset_m);
            let yaw_rad = rage_heading_deg_to_backlot_rad(heading_deg);
            let root = TransformPod::from_glam(
                glam::Vec3::from_array(ground_pos),
                glam::Quat::from_rotation_z(yaw_rad),
            );
            // Sample live `crSkeleton` world bones (< 2 us/ped) for the player, focused ped, and
            // up to 10 nearby NPCs so runtime IK, anti-clipping, and paired alignment see live poses,
            // while using pose-invariant rest-pose + ragdoll-calibrated `SkeletonMetrics` and a
            // stable `AnatomyIdentityKey` cached on `CachedLiveSkeleton`.
            let live_bones = cached_skel.as_ref().and_then(|cached| {
                sample_live_world_bones_fast(
                    self.handle_to_entity_va,
                    ped_id,
                    &self.skeleton_layout,
                    &cached.canonical_bone_indices,
                )
            });
            // One-shot grounded idle footwear heel calibration: while the ped is standing on
            // ground under native RAGE control (no active Backlot overrides), measure exact ankle
            // height above the RAGE physics ground plane so Level-0 grounding matches boots,
            // barefoot, and high heels to ~2 mm without hardcoded 25 mm offsets.
            if let (Some(ref mut cached), Some(ref lb)) = (&mut cached_skel, &live_bones) {
                if cached.calibrated_heel_mm.is_none()
                    && !scene_work
                    && !in_vehicle
                    && !is_ragdoll
                    && !is_dead
                    && height_above_ground.is_some_and(|h| (0.50..=1.35).contains(&h))
                {
                    let lf_z = lb
                        .iter()
                        .find_map(|&(id, tf)| (id == backlot_bridge::bones::SKEL_L_FOOT).then_some(tf.position[2]))
                        .filter(|z| z.is_finite());
                    let rf_z = lb
                        .iter()
                        .find_map(|&(id, tf)| (id == backlot_bridge::bones::SKEL_R_FOOT).then_some(tf.position[2]))
                        .filter(|z| z.is_finite());
                    if let (Some(lz), Some(rz)) = (lf_z, rf_z) {
                        let min_ankle_z = lz.min(rz);
                        let measured_heel_m = min_ankle_z - ground_pos[2];
                        if (0.02..=0.22).contains(&measured_heel_m) {
                            let raw_mm = (measured_heel_m * 1000.0).round() as u16;
                            let q_mm = (((raw_mm.saturating_add(2)) / 5) * 5).clamp(20, 220);
                            cached.calibrated_heel_mm = Some(q_mm);
                            cached.rest_metrics.heel_offset_mm = q_mm;
                            cached.rest_metrics.recompute_hash();
                            if let Some(entry) = self.live_skeleton_cache.get_mut(&ped_id) {
                                entry.calibrated_heel_mm = Some(q_mm);
                                entry.rest_metrics.heel_offset_mm = q_mm;
                                entry.rest_metrics.recompute_hash();
                            }
                        }
                    }
                }
            }
            if live_bones.is_none() {
                flags.insert(ActorStateFlags::BONES_REFERENCE_FALLBACK);
            }
            let (bones, skel_metrics) = match (&cached_skel, live_bones) {
                (Some(cached), Some(lb)) => {
                    flags.insert(
                        ActorStateFlags::BONES_LIVE_WORLD_SPACE | ActorStateFlags::BONES_CANONICAL_ROTATIONS,
                    );
                    (lb, cached.rest_metrics)
                }
                (Some(cached), None) => (default_biped_bones(root, cached.rest_metrics), cached.rest_metrics),
                (None, Some(lb)) => {
                    flags.insert(ActorStateFlags::BONES_LIVE_WORLD_SPACE);
                    let metrics = SkeletonMetrics::from_live_world_bones(root, &lb);
                    (lb, metrics)
                }
                (None, None) => (default_biped_bones(root, default_skel), default_skel),
            };
            let anatomy_key = if let Some(ref cached) = cached_skel {
                AnatomyIdentityKey {
                    ped_model_hash: model_hash,
                    base_body_upper_hash: cached.base_body_upper_hash,
                    base_body_lower_hash: cached.base_body_lower_hash,
                    skeleton_sig_hash: cached.skeleton_sig_hash,
                    weight_bucket_q: 0,
                }
            } else {
                AnatomyIdentityKey {
                    ped_model_hash: model_hash,
                    ..AnatomyIdentityKey::default()
                }
            };
            let start = out.bones.len() as u32;
            let len = bones.len() as u16;
            out.bones.extend(bones);
            let pre_ik_bone_slice = if scene_work {
                if let Some(ref cached) = cached_skel {
                    let mut pre_buf = Vec::new();
                    if self
                        .skeleton_queue
                        .read_pre_ik_pose(cached.cr_skeleton_ptr, &mut pre_buf)
                        .is_some()
                        && !pre_buf.is_empty()
                    {
                        let pre_start = out.pre_ik_bones.len() as u32;
                        let pre_len = pre_buf.len().min(u16::MAX as usize) as u16;
                        out.pre_ik_bones
                            .extend(pre_buf.into_iter().take(usize::from(pre_len)));
                        (pre_start, pre_len)
                    } else {
                        (0, 0)
                    }
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            };
            let calibrated_hands = cached_skel
                .as_ref()
                .map_or([None, None], |c| c.calibrated_hands.clone());

            // A real ground normal costs one synchronous shape test per actor per snapshot, so
            // only the actors a scene can involve are probed: the player, the focused ped and
            // anyone Backlot is posing, up to a fixed budget. Everyone else, and anyone seated
            // in a vehicle, keeps the flat fallback.
            let ground_normal = if !in_vehicle
                && ground_normal_probes < MAX_GROUND_NORMAL_PROBES_PER_SNAPSHOT
                && (ped_id == player_ped || ped_id == focused_ped || scene_work)
            {
                ground_normal_probes += 1;
                self.probe_actor_ground_normal(handle, rage_coords, ground_offset_m)
            } else {
                FLAT_GROUND_NORMAL
            };

            out.actors.push(ActorSnapshot {
                handle,
                actor_seed: ped_id as u64,
                archetype_hash: model_hash,
                root,
                velocity,
                ground_normal,
                skeleton: skel_metrics,
                bone_slice: (start, len),
                pre_ik_bone_slice,
                calibrated_hands,
                flags,
                wearables: WearableFlags::empty(),
                outfit_hash: model_hash,
                health_norm: (hp / max_hp).clamp(0.0, 1.0),
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle,
                vehicle_seat: None,
                interior_id: 0,
                active_weapon_hash: 0,
                anatomy_key,
            });
        }

        for veh_id in vehicles.into_iter().take(32) {
            if veh_id == 0 {
                continue;
            }
            let veh_arg = arg_i32(veh_id);
            let rage_coords = self
                .call_native_readonly(
                    rdr2_natives::GET_ENTITY_COORDS,
                    &[veh_arg, arg_bool(false), arg_bool(false)],
                )
                .map(decode_vec3)
                .unwrap_or([0.0, 0.0, 0.0]);
            let heading_deg = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_HEADING, &[veh_arg])
                .map(|r| f32::from_bits(r[0] as u32))
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
            let velocity = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_VELOCITY, &[veh_arg])
                .map(decode_vec3)
                .unwrap_or([0.0, 0.0, 0.0]);
            let model_hash = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_MODEL, &[veh_arg])
                .map(|r| r[0] & 0xFFFF_FFFF)
                .unwrap_or(0);
            let yaw_rad = rage_heading_deg_to_backlot_rad(heading_deg);
            out.vehicles.push(VehicleSnapshot {
                handle: EntityHandle::new(veh_id as u32, 1),
                model_hash,
                class_hash: 0,
                root: TransformPod::from_glam(
                    glam::Vec3::from_array(rage_coords),
                    glam::Quat::from_rotation_z(yaw_rad),
                ),
                velocity,
                bounds_half_extents: [1.0, 2.2, 0.9],
                seat_count: 2,
                occupants: Vec::new(),
                engine_running: true,
                locked: false,
                health_norm: 1.0,
                plate_hash: 0,
            });
        }

        let loaded_dicts: Vec<AnimDictHash> = self
            .anim_dicts_by_hash
            .keys()
            .copied()
            .filter(|&d| self.anim_dict_status(d) == AnimDictStatus::Loaded)
            .collect();
        out.loaded_anim_dicts.extend(loaded_dicts);

        // Emit cached attached prop dimensions in chronological attach order with zero per-tick native calls.
        let mut last_prop_seq = 0u64;
        for _ in 0..self.attached_live_props.len() {
            let Some((&(actor, _, _), prop)) = self
                .attached_live_props
                .iter()
                .filter(|(_, p)| p.attached_seq > last_prop_seq)
                .min_by_key(|(_, p)| p.attached_seq)
            else {
                break;
            };
            last_prop_seq = prop.attached_seq;
            if let Some((min, max)) = prop.bounds_min_max {
                out.attached_props
                    .push(AttachedPropSnapshot::from_min_max(
                        actor,
                        prop.prop_hash,
                        prop.bone_id,
                        min,
                        max,
                    ));
            } else if let Some(half_extents) = prop.bounds_half_extents {
                out.attached_props
                    .push(AttachedPropSnapshot::from_half_extents(
                        actor,
                        prop.prop_hash,
                        prop.bone_id,
                        half_extents,
                    ));
            }
        }
    }

    fn request_anim_dict(&mut self, dict: AnimDictHash) {
        if !self.stream_ledger.request(StreamResourceKind::AnimDict, dict, None, 0) {
            return;
        }
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.request_anim_dict(dict);
        } else if let Some(name) = self.anim_dicts_by_hash.get(&dict) {
            if let Some(live_name) = Self::resolve_live_anim_dict(name) {
                let ptr = self.string_arena.push_cstr(live_name) as usize as u64;
                let ok = self
                    .call_native_readonly(crate::rdr2_natives::REQUEST_ANIM_DICT, &[ptr])
                    .is_some();
                self.record_native_trace(
                    "REQUEST_ANIM_DICT",
                    format!("req=`{name}` live=`{live_name}` ok={ok}"),
                    ok,
                );
            } else {
                self.record_native_trace(
                    "REQUEST_ANIM_DICT",
                    format!("virtual=`{name}` -> auto-loaded"),
                    true,
                );
            }
        } else {
            self.inner.request_anim_dict(dict);
        }
    }

    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.anim_dict_status(dict);
        }
        if let Some(name) = self.anim_dicts_by_hash.get(&dict) {
            let Some(live_name) = Self::resolve_live_anim_dict(name) else {
                return AnimDictStatus::Loaded;
            };
            if live_name.len() < 255 {
                let mut buf = [0u8; 256];
                buf[..live_name.len()].copy_from_slice(live_name.as_bytes());
                buf[live_name.len()] = 0;
                if let Some(res) = self.call_native_readonly(
                    crate::rdr2_natives::HAS_ANIM_DICT_LOADED,
                    &[buf.as_ptr() as usize as u64],
                ) {
                    return if (res[0] & 1) != 0 {
                        AnimDictStatus::Loaded
                    } else {
                        AnimDictStatus::Loading
                    };
                }
            }
        }
        self.inner.anim_dict_status(dict)
    }

    fn release_anim_dict(&mut self, dict: AnimDictHash) {
        if !self.stream_ledger.release(StreamResourceKind::AnimDict, dict) {
            return;
        }
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.release_anim_dict(dict);
        } else if let Some(name) = self.anim_dicts_by_hash.get(&dict) {
            if let Some(live_name) = Self::resolve_live_anim_dict(name) {
                let ptr = self.string_arena.push_cstr(live_name) as usize as u64;
                let _ = self.call_native_readonly(crate::rdr2_natives::REMOVE_ANIM_DICT, &[ptr]);
            }
        } else {
            self.inner.release_anim_dict(dict);
        }
    }

    fn streamed_texture_status(&self, id: u32) -> Option<StreamedTextureStatus> {
        use rdr2_natives::{DOES_STREAMED_TXD_EXIST, HAS_STREAMED_TXD_LOADED};
        let safe = || self.safety_gate.is_some_and(SafetyGate::is_confirmed);
        if !safe() || self.mode != LiveBackendMode::DirectRage || matches!(id, 0 | u32::MAX)
            || !self.native_resolvable(DOES_STREAMED_TXD_EXIST)
            || !self.native_resolvable(HAS_STREAMED_TXD_LOADED)
        {
            return None;
        }
        let exists = self.call_native_readonly(DOES_STREAMED_TXD_EXIST, &[id.into()])?[0];
        if !safe() {
            return None;
        }
        let loaded = self.call_native_readonly(HAS_STREAMED_TXD_LOADED, &[id.into()])?[0];
        if !safe() {
            return None;
        }
        match (exists, loaded) {
            (0, 0) => Some(StreamedTextureStatus::Missing),
            (1, 0) => Some(StreamedTextureStatus::Registered),
            (1, 1) => Some(StreamedTextureStatus::Loaded),
            _ => None,
        }
    }

    fn owns_body_transaction(&self, target: BodyBinding) -> bool {
        self.body_slots.iter().flatten().any(|tx| tx.binding == target)
    }

    fn retire_recycled_body_slots(&mut self, generations: &BTreeMap<u32, u32>) {
        for slot in self.body_slots.iter_mut() {
            if slot.as_ref().is_some_and(|tx| {
                let actor = tx.binding.actor;
                generations.get(&actor.raw).is_some_and(|&generation| generation != actor.gen)
            }) {
                *slot = None;
            }
        }
    }

    fn body_slot_transaction(&mut self, target: BodyBinding, command: BodySlotCommand)
        -> Result<BodySlotStatus, BodySlotError>
    {
        self.update_body_slots(target, command)
    }

    fn rendered_body_slots(&self, actor: EntityHandle) -> Result<RenderedBodySlots, &'static str> {
        use crate::rdr2_natives::*;
        use crate::scripthook_rdr2::arg_i32;
        let confirmed = || self.safety_gate.is_some_and(SafetyGate::is_confirmed);
        if !confirmed() {
            return Err("gate");
        }
        if self.mode != LiveBackendMode::DirectRage || !actor.is_valid() || actor.gen == 0
            || !self.owner_resolver_available()
        {
            return Err("binding");
        }
        let ped = i32::try_from(actor.raw).map_err(|_| "binding")?;
        let owner = self.live_owner(ped).filter(|&v| v != 0).ok_or("binding")?;
        let model = self.read_ped_model(ped);
        let current = || confirmed() && !matches!(model, 0 | u32::MAX)
            && self.actor_owner_matches(actor, owner) == Some(true)
            && self.read_ped_model(ped) == model;
        let read = || {
            let count = self.call_native_readonly(GET_NUM_COMPONENTS_IN_PED, &[arg_i32(ped)])
                .ok_or("count")?[0] as u32;
            if !(1..=64).contains(&count) {
                return Err("count");
            }
            let mut slots = RenderedBodySlots { model, ..Default::default() };
            for index in 0..count {
                let category = self.call_native_readonly(GET_META_PED_COMPONENT_CATEGORY,
                    &[arg_i32(ped), index.into(), 0]).ok_or("category")?[0] as u32;
                let slot = match category {
                    PED_CATEGORY_BODIES_UPPER => &mut slots.upper,
                    PED_CATEGORY_BODIES_LOWER => &mut slots.lower,
                    0 | u32::MAX => return Err("category"),
                    _ => continue,
                };
                if slot.is_some() {
                    return Err("duplicate");
                }
                // The handler can write either 32-bit values or full native slots.
                let mut hashes = [u64::MAX; 4];
                let [d, a, n, m] = hashes.each_mut().map(|v| v as *mut u64 as usize as u64);
                let ok = self.call_native_readonly(GET_META_PED_ASSET_GUID,
                    &[arg_i32(ped), index.into(), d, a, n, m]);
                let [drawable, albedo, normal, material] = hashes.map(|v| v as u32);
                if !ok.is_some_and(|r| r[0] as u32 == 1) || drawable == 0
                    || [drawable, albedo, normal, material].contains(&u32::MAX)
                {
                    return Err("GUID");
                }
                *slot = Some(RenderedBodySlot { category, drawable, albedo, normal, material });
            }
            Ok((count, slots))
        };
        if !current() {
            return Err("binding");
        }
        let first = read()?;
        if !current() || read()? != first || !current() {
            return Err("unstable");
        }
        Ok(first.1)
    }


    fn capture_exact_outfit(&self, actor: EntityHandle) -> Option<(u64, ExactOutfit)> {
        if !self.exact_wardrobe_ready() || !actor.is_valid() {
            return None;
        }
        let ped = i32::try_from(actor.raw).ok()?;
        let owner = self.live_owner(ped).filter(|&v| v != 0)?;
        let model = self.read_ped_model(ped);
        let mut capture = [Rdr2ComponentSnapshot::default(); 128];
        let count = self.stable_outfit(actor, owner, model, &mut capture).ok()?;
        let mut outfit = ExactOutfit { model: model.into(), count, ..Default::default() };
        outfit.components.get_mut(..count)?.copy_from_slice(&capture[..count]);
        Some((owner, outfit))
    }

    fn fitting_clothing_count(&self, actor: EntityHandle, owner: u64) -> Option<usize> {
        let (now, outfit) = self.capture_exact_outfit(actor)?;
        if now != owner {
            return None;
        }
        fitting_count(&outfit)
    }

    fn remove_fitting_clothing(&mut self, actor: EntityHandle, owner: u64, original: &ExactOutfit) -> bool {
        let Some((now, before)) = self.capture_exact_outfit(actor) else {
            return false;
        };
        if now != owner || &before != original || fitting_count(original).is_none() {
            return false;
        }
        let ped = Self::resolve_entity_id(actor);
        let items = &original.components[..original.count];
        let bound = |ops: &Self| ops.actor_owner_matches(actor, owner) == Some(true)
            && u64::from(ops.read_ped_model(ped)) == original.model;
        let removed = items.iter().rev().filter(|c| fitting_clothing(c.category_hash)).all(|c| {
            bound(self) && self.call_native_readonly(
                rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
                &[scripthook_rdr2::arg_i32(ped), c.category_hash.into(), 0, 1],
            ).is_some()
        });
        if bound(self) && self.flush_ped_variation(ped) && removed
            && self.capture_exact_outfit(actor).is_some_and(|(current, after)| {
                current == owner && after.model == original.model
                    && items.iter().filter(|c| !fitting_clothing(c.category_hash))
                        .eq(after.components[..after.count].iter())
            })
        {
            return true;
        }
        // A void native can fail after earlier layers have already disappeared.
        // The caller retains its snapshot until it also verifies restoration.
        let _ = self.restore_exact_outfit(actor, owner, original);
        false
    }

    fn exact_coat_ready(&self, actor: EntityHandle, owner: u64) -> bool {
        self.capture_exact_outfit(actor).is_some_and(|(now, outfit)| {
            now == owner && outfit.count >= 2 && single_coat(&outfit).is_some()
        })
    }

    fn remove_exact_coat(&mut self, actor: EntityHandle, owner: u64) -> bool {
        let Some((current, before)) = self.capture_exact_outfit(actor) else {
            return false;
        };
        if owner != current || before.count < 2 || single_coat(&before).is_none() {
            return false;
        }
        let ped = Self::resolve_entity_id(actor);
        let removed = self.call_native_readonly(
            rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
            &[scripthook_rdr2::arg_i32(ped), rdr2_natives::PED_CATEGORY_COATS.into(), 0, 1],
        ).is_some() && self.flush_ped_variation(ped);
        if removed && self.capture_exact_outfit(actor).is_some_and(|(now, after)| {
            now == owner && only_coat_missing(&before, &after)
        }) {
            return true;
        }
        // A failed flush may still have removed the coat. The caller also retains
        // its preflight snapshot for retry if a complete read is unavailable.
        let _ = self.restore_exact_outfit(actor, owner, &before);
        false
    }

    fn restore_exact_outfit(&mut self, actor: EntityHandle, owner: u64, outfit: &ExactOutfit) -> bool {
        let Some((current, before)) = self.capture_exact_outfit(actor) else {
            return false;
        };
        if current != owner || before.model != outfit.model || outfit.count > outfit.components.len() {
            return false;
        }
        let expected = &outfit.components[..outfit.count];
        if &before == outfit {
            return true;
        }
        let retained = &before.components[..before.count];
        if (!only_coat_missing(outfit, &before) && fitting_count(outfit).is_none())
            || outfit.components[outfit.count..].iter().any(|c| *c != Rdr2ComponentSnapshot::default())
            || !expected.iter().filter(|c| retained.contains(c)).eq(retained.iter())
        {
            return false;
        }
        let mut missing = [Rdr2ComponentSnapshot::default(); 64];
        let mut count = 0;
        for item in expected.iter().filter(|c| !retained.contains(c)) {
            if !fitting_clothing(item.category_hash) || !item.is_captured()
                || item.layer_order != rdr2_natives::rdr2_wardrobe_category_layer_order(item.category_hash)
                || retained.iter().any(|c| c.component_hash == item.component_hash)
                || [item.drawable_hash, item.albedo_hash, item.normal_hash,
                    item.material_hash, item.palette_hash].contains(&u32::MAX)
                || [item.tint0, item.tint1, item.tint2].iter().any(|&v| !(0..=255).contains(&v))
                || self.check_wearable_candidate(item.component_hash, item.wearable_state_hash) != Ok(item.kind)
            {
                return false;
            }
            missing[count] = *item;
            count += 1;
        }
        count > 0 && self.apply_ordered_components(actor, owner, before.model as u32,
            &missing[..count], expected)
    }

    fn probe_outfit_capture(&self, actor: EntityHandle, safe: bool) -> Result<usize, &'static str> {
        if !safe || !self.safety_gate.is_some_and(SafetyGate::is_confirmed) {
            return Err("gate");
        }
        if !actor.is_valid() || !self.owner_resolver_available() {
            return Err("binding");
        }
        if !self.exact_wardrobe_ready() {
            return Err("handler");
        }
        let ped = i32::try_from(actor.raw).map_err(|_| "binding")?;
        let owner = self.live_owner(ped).filter(|&owner| owner != 0).ok_or("binding")?;
        let model = self.read_ped_model(ped);
        let mut capture = [Rdr2ComponentSnapshot::default(); 128];
        self.stable_outfit(actor, owner, model, &mut capture)
    }

    fn alloc_outfit_snapshot(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
    ) -> Option<OutfitPoolHandle> {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.alloc_outfit_snapshot(actor, scene);
        }
        let ped = Self::resolve_entity_id(actor);
        // No verified current-state reader. Avoid even querying diagnostic components
        // on ordinary scene starts until exact capture is available.
        const CAN_READ_CURRENT_WEARABLE: bool = false;
        if !CAN_READ_CURRENT_WEARABLE {
            return None;
        }
        let owner = self.live_owner(ped).filter(|&owner| owner != 0)?;
        let model = self.read_ped_model(ped);
        if model == 0 || self.actor_owner_matches(actor, owner) != Some(true) {
            return None;
        }
        let mut capture = [Rdr2ComponentSnapshot::default(); 128];
        let count = self.stable_outfit(actor, owner, model, &mut capture).ok()?;
        let components = capture[..count].to_vec();
        let handle = self.inner.alloc_outfit_snapshot(actor, scene)?;
        self.live_outfit_snapshots.insert(handle.0, SavedOutfit { actor, owner, model, components });
        Some(handle)
    }

    fn restore_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.restore_outfit_snapshot(handle);
        }
        let restored = self.live_outfit_snapshots.remove(&handle.0).is_some_and(|saved| {
            let ped = Self::resolve_entity_id(saved.actor);
            if !self.inner.active_outfits.get(&handle.0).is_some_and(|&(actor, _)| actor == saved.actor)
                || self.actor_owner_matches(saved.actor, saved.owner) != Some(true)
                || self.read_ped_model(ped) != saved.model
            {
                return false;
            }
            self.garment_expression_squashes.retain(|&(p, _), _| p != ped);
            self.garment_submesh_masks.retain(|&(p, _), _| p != ped);
            self.restore_ped_shop_components(saved.actor, saved.owner, saved.model, &saved.components)
                && self.actor_owner_matches(saved.actor, saved.owner) == Some(true)
                && self.read_ped_model(ped) == saved.model
        });
        if !restored {
            self.inner.free_outfit_snapshot(handle);
            return false;
        }
        self.inner.restore_outfit_snapshot(handle)
    }

    fn free_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool {
        self.live_outfit_snapshots.remove(&handle.0);
        self.inner.free_outfit_snapshot(handle)
    }

    fn set_pairwise_no_collision(&mut self, a: EntityHandle, b: EntityHandle, suppress: bool) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_pairwise_no_collision(a, b, suppress);
            return;
        }
        if suppress {
            let ea = Self::resolve_entity_id(a);
            let eb = Self::resolve_entity_id(b);
            if ea != 0 && eb != 0 {
                let _ = self.call_native_readonly(
                    crate::rdr2_natives::SET_ENTITY_NO_COLLISION_ENTITY,
                    &[
                        crate::scripthook_rdr2::arg_i32(ea),
                        crate::scripthook_rdr2::arg_i32(eb),
                        crate::scripthook_rdr2::arg_bool(true),
                    ],
                );
            }
        }
    }

    fn set_ambient_ai_lock(&mut self, actor: EntityHandle, locked: bool) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_ambient_ai_lock(actor, locked);
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped != 0 {
            use crate::rdr2_natives;
            use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32, decode_vec3};

            let is_test_actor = self.test_actor.matches_handle(ped);
            if is_test_actor && self.verified_test_ped() != Some(ped) {
                return;
            }

            // Fail-safe guard: unlocking ambient AI always guarantees any active Layer-1
            // kinematic shell on this ped (including the player!) is released BEFORE task
            // handoff so `FREEZE_ENTITY_POSITION` is cleared prior to ambient locomotion.
            if !locked && self.kinematic_shell_peds.contains(&ped) {
                self.set_kinematic_scene_shell(actor, false, false);
            }

            if !locked && is_test_actor {
                self.scene_holds.retain(|h| h.ped != ped);
                let _ = self.stand_test_actor(ped);
                return;
            }

            let _ = self.call_native_readonly(
                rdr2_natives::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                &[arg_i32(ped), arg_bool(locked)],
            );
            // Halt ambient walking/scenario tasks on non-player NPCs immediately so they wait
            // cleanly for Stage-1 approach instead of wandering away; on unlock, release all
            // task locks and jumpstart preemptable ambient wandering so camp/mission and town
            // NPCs resume living naturally instead of idling indefinitely in `CTaskDoNothing`.
            if ped != self.last_player_ped_id {
                if locked {
                    let _ = self.call_native_readonly(
                        rdr2_natives::CLEAR_PED_TASKS,
                        &[arg_i32(ped), arg_bool(true), arg_bool(false)],
                    );
                    let _ = self.call_native_readonly(
                        rdr2_natives::TASK_STAND_STILL,
                        &[arg_i32(ped), arg_i32(-1)],
                    );
                    if self.scene_hold_mut(ped).is_none() {
                        self.scene_holds.push(SceneHold {
                            ped,
                            navigating: false,
                            quiet_ticks: 0,
                            anchor: None,
                            native_anim_task: false,
                            standing: true,
                            repins: 0,
                        });
                    }
                } else {
                    self.scene_holds.retain(|h| h.ped != ped);
                    // Clear `keep_task` first so Rockstar's camp/story/combat scripts can
                    // preempt our fallback ambient task on the very next tick (never hijack!).
                    let _ = self.call_native_readonly(
                        rdr2_natives::SET_PED_KEEP_TASK,
                        &[arg_i32(ped), arg_bool(false)],
                    );

                    let dead = self
                        .call_native_readonly(rdr2_natives::IS_ENTITY_DEAD, &[arg_i32(ped)])
                        .is_some_and(|r| (r[0] & 1) != 0);
                    let ragdoll = self
                        .call_native_readonly(rdr2_natives::IS_PED_RAGDOLL, &[arg_i32(ped)])
                        .is_some_and(|r| (r[0] & 1) != 0);
                    let in_combat = self
                        .call_native_readonly(rdr2_natives::IS_PED_IN_COMBAT, &[arg_i32(ped)])
                        .is_some_and(|r| (r[0] & 1) != 0);
                    let in_vehicle = self
                        .call_native_readonly(
                            rdr2_natives::IS_PED_IN_ANY_VEHICLE,
                            &[arg_i32(ped), arg_bool(false)],
                        )
                        .is_some_and(|r| (r[0] & 1) != 0);
                    let is_mission = self
                        .call_native_readonly(
                            rdr2_natives::IS_ENTITY_A_MISSION_ENTITY,
                            &[arg_i32(ped)],
                        )
                        .is_some_and(|r| (r[0] & 1) != 0);

                    // Queried before clearing: a dead, ragdolling or fighting ped keeps the task
                    // the game gave it (that is usually why the scene was aborted).
                    if !(dead || ragdoll || in_combat) {
                        let _ = self.call_native_readonly(
                            rdr2_natives::CLEAR_PED_SECONDARY_TASK,
                            &[arg_i32(ped)],
                        );
                        let _ = self.call_native_readonly(
                            rdr2_natives::CLEAR_PED_TASKS,
                            &[arg_i32(ped), arg_bool(true), arg_bool(true)],
                        );
                    }

                    let resume_mode = if dead || ragdoll || in_combat || in_vehicle {
                        "clear_only"
                    } else if is_mission {
                        // Camp gang members & story NPCs (`IS_ENTITY_A_MISSION_ENTITY == true`):
                        // keep them naturally wandering within a local 8 m area (never mark
                        // no-longer-needed!) so they leave the scene spot gracefully while camp
                        // scripts can reclaim them at any tick.
                        if let Some(coords) = self
                            .call_native_readonly(
                                rdr2_natives::GET_ENTITY_COORDS,
                                &[arg_i32(ped), arg_bool(false), arg_bool(false)],
                            )
                            .map(decode_vec3)
                            .filter(|c| c.iter().all(|v| v.is_finite()))
                        {
                            let _ = self.call_native_readonly(
                                rdr2_natives::TASK_WANDER_IN_AREA,
                                &[
                                    arg_i32(ped),
                                    arg_f32(coords[0]),
                                    arg_f32(coords[1]),
                                    arg_f32(coords[2]),
                                    arg_f32(8.0),
                                    arg_f32(2.0),
                                    arg_f32(3.0),
                                    arg_i32(1),
                                ],
                            );
                            "wander_in_area"
                        } else {
                            "clear_only"
                        }
                    } else {
                        let _ = self.call_native_readonly(
                            rdr2_natives::TASK_WANDER_STANDARD,
                            &[arg_i32(ped), arg_f32(10.0), arg_i32(10)],
                        );
                        "wander_standard"
                    };
                    self.record_native_trace(
                        "AI_RELEASE",
                        format!("ped={ped} mission={is_mission} resume={resume_mode}"),
                        true,
                    );
                }
            }
        }
    }

    fn set_kinematic_scene_shell(
        &mut self,
        actor: EntityHandle,
        enabled: bool,
        disable_native_ik: bool,
    ) {
        self.inner
            .set_kinematic_scene_shell(actor, enabled, disable_native_ik);
        if self.mode == LiveBackendMode::StubFallback {
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped == 0 {
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        // Candidate B1 (Epic #34 Spike 0.1 winner): freeze entity position while keeping world
        // collision ON (zero floor-fall risk, live combat/damage detection preserved) and toggle
        // RDR2's four verified `CBaseIkManager` natives.
        let _ = self.call_native_readonly(
            rdr2_natives::FREEZE_ENTITY_POSITION,
            &[arg_i32(ped), arg_bool(enabled)],
        );
        let ik_allow = !enabled || !disable_native_ik;
        for hash in [
            rdr2_natives::SET_PED_CAN_LEG_IK,
            rdr2_natives::SET_PED_CAN_TORSO_IK,
            rdr2_natives::SET_PED_CAN_TORSO_REACT_IK,
            rdr2_natives::SET_PED_CAN_HEAD_IK,
        ] {
            let _ = self.call_native_readonly(hash, &[arg_i32(ped), arg_bool(ik_allow)]);
        }
        if enabled {
            self.kinematic_shell_peds.insert(ped);
        } else {
            self.kinematic_shell_peds.remove(&ped);
        }
        self.record_native_trace(
            "KINEMATIC_SHELL",
            format!("ped={ped} enabled={enabled} ik_allow={ik_allow}"),
            true,
        );
    }

    fn take_deferred_outfit_failure(&mut self) -> bool {
        core::mem::take(&mut self.deferred_outfit_failure)
    }

    fn has_pending_scene_releases(&self) -> bool {
        !self.pending_releases.is_empty()
    }

    fn defer_scene_release(&mut self, actor: EntityHandle, release: SceneRelease) -> bool {
        let ped = Self::resolve_entity_id(actor);
        if self.retired_peds.contains(&ped)
            || !self.gate_allows_native(rdr2_natives::DOES_ENTITY_EXIST)
            || !self.release_identity_unknown(ped)
        {
            return false;
        }
        if self.pending_releases.contains(&(actor, release)) {
            return true;
        }
        if self.pending_releases.len() == self.pending_releases.capacity() {
            return false;
        }
        self.pending_releases.push((actor, release));
        true
    }

    fn forget_vanished_actor(&mut self, actor: EntityHandle) {
        let ped = Self::resolve_entity_id(actor);
        if !self.release_identity_unknown(ped) {
            self.forget_scene_ped(ped);
        }
    }

    fn extract_from_scenario(
        &mut self,
        actor: EntityHandle,
        step_out_pos: Option<[f32; 3]>,
        heading_rad: f32,
    ) {
        self.inner
            .extract_from_scenario(actor, step_out_pos, heading_rad);
        if self.mode == LiveBackendMode::StubFallback {
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped == 0 {
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32, decode_vec3};

        // Live RDR2 seated camp scenarios (logs, benches, chairs) often report
        // `IS_PED_USING_ANY_SCENARIO == true` with `IS_ENTITY_ATTACHED == false` and
        // `height_above_ground ~ 0.51 m` (vs `~0.99 m` standing). When no explicit
        // `step_out_pos` was computed from dynamic `CObject` OBBs, detect low seated HAG
        // BEFORE clearing tasks and synthesize a `+0.65 m` front-normal step-out so the
        // ped steps cleanly clear of static bench/log geometry instead of popping on top of it.
        let mut effective_rage_step_out: Option<([f32; 3], f32)> = step_out_pos.map(|pos| {
            let ground_offset_m = self
                .last_ground_offset_m
                .get(&ped)
                .copied()
                .unwrap_or(0.95)
                .max(0.95);
            (
                ground_root_to_rage_entity_coords(pos, ground_offset_m),
                backlot_heading_rad_to_rage_deg(heading_rad),
            )
        });
        if effective_rage_step_out.is_none() {
            let pre_hag: f32 = self
                .call_native_readonly(
                    rdr2_natives::GET_ENTITY_HEIGHT_ABOVE_GROUND,
                    &[arg_i32(ped)],
                )
                .map(|r| f32::from_bits(r[0] as u32))
                .unwrap_or(1.0);
            if pre_hag.is_finite() && pre_hag > 0.05 && pre_hag < 0.78 {
                if let (Some(coords), Some(hdg_deg)) = (
                    self.call_native_readonly(
                        rdr2_natives::GET_ENTITY_COORDS,
                        &[arg_i32(ped), arg_bool(false), arg_bool(false)],
                    )
                    .map(decode_vec3),
                    self.call_native_readonly(rdr2_natives::GET_ENTITY_HEADING, &[arg_i32(ped)])
                        .map(|r| f32::from_bits(r[0] as u32)),
                ) {
                    let h = hdg_deg.to_radians();
                    let step = 0.65f32;
                    let lift_z = (0.98f32 - pre_hag).clamp(0.0, 0.50);
                    effective_rage_step_out = Some((
                        [
                            coords[0] - h.sin() * step,
                            coords[1] + h.cos() * step,
                            coords[2] + lift_z,
                        ],
                        hdg_deg,
                    ));
                }
            }
        }

        // Spike 0.1C verified 1-frame scenario/attachment release:
        let _ = self.call_native_readonly(
            rdr2_natives::CLEAR_PED_TASKS_IMMEDIATELY,
            &[arg_i32(ped), arg_bool(true), arg_bool(true)],
        );
        let did_step_out = effective_rage_step_out.is_some();
        if let Some((rage_pos, heading_deg)) = effective_rage_step_out {
            let _ = self.call_native_readonly(
                rdr2_natives::SET_ENTITY_COORDS_NO_OFFSET,
                &[
                    arg_i32(ped),
                    arg_f32(rage_pos[0]),
                    arg_f32(rage_pos[1]),
                    arg_f32(rage_pos[2]),
                    arg_bool(false),
                    arg_bool(false),
                    arg_bool(false),
                ],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::SET_ENTITY_HEADING,
                &[arg_i32(ped), arg_f32(heading_deg)],
            );
            self.scene_hold_note_scene_moved(ped);
        }
        self.record_native_trace(
            "SCENARIO_EXTRACT",
            format!("ped={ped} step_out={did_step_out}"),
            true,
        );
    }

    fn reserve_anchor(&mut self, anchor_id: u64, scene: Option<SceneInstanceId>) -> bool {
        self.inner.reserve_anchor(anchor_id, scene)
    }

    fn navigate_to_anchor(
        &mut self,
        actor: EntityHandle,
        target_world: [f32; 3],
        heading_rad: f32,
        stop_radius_m: f32,
        speed_mps: f32,
    ) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner
                .navigate_to_anchor(actor, target_world, heading_rad, stop_radius_m, speed_mps);
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped != 0 {
            use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32, decode_vec3};
            if let Some(hold) = self.scene_hold_mut(ped) {
                hold.navigating = true;
                hold.quiet_ticks = 0;
                hold.anchor = None;
                hold.standing = false;
            }
            // Convert Backlot walk/jog/sprint m/s into RAGE moveBlendRatio (1.0=walk, 2.0=run, 3.0=sprint).
            let move_blend = (speed_mps / 1.4).clamp(1.0, 3.0);
            let heading_deg = backlot_heading_rad_to_rage_deg(heading_rad);
            let stop_r = stop_radius_m.max(0.05);
            let ped_coords = self
                .call_native_readonly(
                    crate::rdr2_natives::GET_ENTITY_COORDS,
                    &[arg_i32(ped), arg_bool(false), arg_bool(false)],
                )
                .map(decode_vec3);
            let horiz_dist = ped_coords.map_or(0.0, |c| {
                (target_world[0] - c[0]).hypot(target_world[1] - c[1])
            });
            // Epic #34 Decision #4: use straight-line approach ONLY within 1.8 m so actors do not
            // walk blindly into camp tables/benches; use verified 9-arg `TASK_FOLLOW_NAV_MESH_TO_COORD`
            // beyond 1.8 m so RAGE routes cleanly around world furniture and obstacles.
            let (mode_label, ok) = if horiz_dist <= 1.8 {
                let res = self.call_native_readonly(
                    crate::rdr2_natives::TASK_GO_STRAIGHT_TO_COORD,
                    &[
                        arg_i32(ped),
                        arg_f32(target_world[0]),
                        arg_f32(target_world[1]),
                        arg_f32(target_world[2]),
                        arg_f32(move_blend),
                        arg_i32(6000),
                        arg_f32(heading_deg),
                        arg_f32(stop_r),
                        arg_i32(0),
                    ],
                );
                ("straight", res.is_some())
            } else {
                let res = self.call_native_readonly(
                    crate::rdr2_natives::TASK_FOLLOW_NAV_MESH_TO_COORD,
                    &[
                        arg_i32(ped),
                        arg_f32(target_world[0]),
                        arg_f32(target_world[1]),
                        arg_f32(target_world[2]),
                        arg_f32(move_blend),
                        arg_i32(12000),
                        arg_f32(stop_r.max(0.20)),
                        arg_i32(0),
                        arg_f32(heading_deg),
                    ],
                );
                ("navmesh", res.is_some())
            };
            self.record_native_trace(
                "NAV_APPROACH",
                format!(
                    "ped={ped} mode={mode_label} dist={horiz_dist:.2}m dest=[{:.2},{:.2},{:.2}] hdg={heading_deg:.1}deg ok={ok}",
                    target_world[0], target_world[1], target_world[2]
                ),
                ok,
            );
        }
    }

    fn cancel_navigation(&mut self, actor: EntityHandle) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.cancel_navigation(actor);
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped != 0 {
            use crate::scripthook_rdr2::{arg_bool, arg_i32};
            let _ = self.call_native_readonly(
                crate::rdr2_natives::CLEAR_PED_TASKS,
                &[arg_i32(ped), arg_bool(true), arg_bool(false)],
            );
            // The tasks just cleared included any stand-still; the hold re-settles and re-issues
            // it once the scene has finished aligning the actor.
            if let Some(hold) = self.scene_hold_mut(ped) {
                hold.navigating = false;
                hold.quiet_ticks = 0;
                hold.anchor = None;
                hold.native_anim_task = false;
                hold.standing = false;
            }
        }
    }

    fn play_layered_clip(&mut self, params: LayeredClipParams) {
        self.active_ped_clips
            .insert((params.actor, params.bone_mask), (params.dict, params.clip));
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.play_layered_clip(params);
            return;
        }
        let ped = Self::resolve_entity_id(params.actor);
        let dict = self.anim_dicts_by_hash.get(&params.dict).cloned();
        let clip = self.clip_names_by_hash.get(&params.clip).cloned();
        if ped != 0 {
            if let (Some(dict_s), Some(clip_s)) = (dict, clip) {
                if let Some((live_dict, live_clip)) = Self::resolve_live_anim_pair(&dict_s, &clip_s)
                {
                    use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32};
                    if let Some(hold) = self.scene_hold_mut(ped) {
                        hold.native_anim_task = true;
                        hold.standing = false;
                    }
                    let live_dict_s = live_dict.to_string();
                    let live_clip_s = live_clip.to_string();
                    let blend_in_speed = (1.0 / params.blend_in_sec.max(0.05)).clamp(1.0, 16.0);
                    let blend_out_speed = -(1.0 / params.blend_out_sec.max(0.05)).clamp(1.0, 16.0);
                    let flags = if params.bone_mask != 0 && dict_s != "backlot@poc@floss" {
                        17 // upper-body + loop
                    } else {
                        1 // full-body loop
                    };
                    let d_ptr = self.push_cstr_ptr(&live_dict_s);
                    let loaded = self
                        .call_native_readonly(crate::rdr2_natives::HAS_ANIM_DICT_LOADED, &[d_ptr])
                        .is_some_and(|r| (r[0] & 1) != 0);
                    if !loaded {
                        let d_ptr2 = self.push_cstr_ptr(&live_dict_s);
                        let _ = self.call_native_readonly(
                            crate::rdr2_natives::REQUEST_ANIM_DICT,
                            &[d_ptr2],
                        );
                        self.pending_anim_plays.retain(|p| p.ped != ped);
                        self.pending_anim_plays.push(PendingAnimPlay {
                            ped,
                            dict: live_dict_s.clone(),
                            clip: live_clip_s.clone(),
                            blend_in_speed,
                            blend_out_speed,
                            flags,
                            phase: params.phase.clamp(0.0, 1.0),
                            retries: 120,
                        });
                        self.record_native_trace(
                            "REQUEST_ANIM_DICT",
                            format!("streaming dict=`{live_dict_s}` for ped={ped} clip=`{live_clip_s}`"),
                            true,
                        );
                    } else {
                        let d_ptr2 = self.push_cstr_ptr(&live_dict_s);
                        let c_ptr = self.push_cstr_ptr(&live_clip_s);
                        let ok = self
                            .call_native_readonly(
                                crate::rdr2_natives::TASK_PLAY_ANIM,
                                &[
                                    arg_i32(ped),
                                    d_ptr2,
                                    c_ptr,
                                    arg_f32(blend_in_speed),
                                    arg_f32(blend_out_speed),
                                    arg_i32(-1),
                                    arg_i32(flags),
                                    arg_f32(params.phase.clamp(0.0, 1.0)),
                                    arg_bool(false),
                                    0,
                                    arg_bool(false),
                                    0,
                                    arg_bool(false),
                                ],
                            )
                            .is_some();
                        self.record_native_trace(
                            "TASK_PLAY_ANIM",
                            format!(
                                "ped={ped} dict=`{live_dict_s}` clip=`{live_clip_s}` flags={flags} blend={blend_in_speed:.1} ok={ok}"
                            ),
                            ok,
                        );
                    }
                }
            }
        }
    }

    fn stop_layered_clip(&mut self, actor: EntityHandle, bone_mask: InternedId, blend_out_sec: f32) {
        let mut to_stop = Vec::new();
        if bone_mask == 0 {
            let keys: Vec<(EntityHandle, InternedId)> = self
                .active_ped_clips
                .keys()
                .filter(|(a, _)| *a == actor)
                .copied()
                .collect();
            for key in keys {
                if let Some(pair) = self.active_ped_clips.remove(&key) {
                    to_stop.push(pair);
                }
            }
        } else if let Some(pair) = self.active_ped_clips.remove(&(actor, bone_mask)) {
            to_stop.push(pair);
        }

        // Remove ONLY the target actor's matching layers without ever disturbing sibling actors
        // or active live Stage-2 IK pins / pelvis offsets!
        let mut skeleton_changed = false;
        if let Some(state) = self.active_skeleton_actors.get_mut(&actor) {
            let before = state.layers.len();
            // Fits outlive scene teardown. Only an explicit empty fit or actor retirement removes one.
            state.layers.retain(|key, entry| {
                *key == BODY_LAYER || (bone_mask != 0 && entry.bone_mask != bone_mask)
            });
            if state.layers.len() != before {
                skeleton_changed = true;
                if !state.has_any_active_work() {
                    self.active_skeleton_actors.remove(&actor);
                } else {
                    state.update_collision_weight();
                }
            }
        }
        if skeleton_changed {
            self.skeleton_state_dirty = true;
            if !self.in_command_batch {
                let tick = self.skeleton_tick.saturating_add(1);
                self.publish_active_skeleton_actors(tick);
            }
        }

        if self.mode == LiveBackendMode::StubFallback {
            self.inner.stop_layered_clip(actor, bone_mask, blend_out_sec);
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped != 0 {
            self.pending_anim_plays.retain(|p| p.ped != ped);
            let mut stopped_any_task = false;
            for (dict_h, clip_h) in to_stop {
                if let (Some(dict_s), Some(clip_s)) = (
                    self.anim_dicts_by_hash.get(&dict_h).cloned(),
                    self.clip_names_by_hash.get(&clip_h).cloned(),
                ) {
                    if let Some((live_dict, live_clip)) =
                        Self::resolve_live_anim_pair(&dict_s, &clip_s)
                    {
                        let d_ptr = self.push_cstr_ptr(live_dict);
                        let c_ptr = self.push_cstr_ptr(live_clip);
                        let ok = self
                            .call_native_readonly(
                                crate::rdr2_natives::STOP_ANIM_TASK,
                                &[
                                    crate::scripthook_rdr2::arg_i32(ped),
                                    d_ptr,
                                    c_ptr,
                                    crate::scripthook_rdr2::arg_f32(
                                        -blend_out_sec.max(0.05).recip().min(8.0),
                                    ),
                                ],
                            )
                            .is_some();
                        self.record_native_trace(
                            "STOP_ANIM_TASK",
                            format!("ped={ped} dict=`{live_dict}` clip=`{live_clip}` ok={ok}"),
                            ok,
                        );
                        stopped_any_task = true;
                    }
                }
            }
            let cleared_tasks = !stopped_any_task && bone_mask == 0;
            if cleared_tasks {
                let _ = self.call_native_readonly(
                    crate::rdr2_natives::CLEAR_PED_TASKS,
                    &[
                        crate::scripthook_rdr2::arg_i32(ped),
                        crate::scripthook_rdr2::arg_bool(false),
                        crate::scripthook_rdr2::arg_bool(false),
                    ],
                );
            }
            // Either way the actor is left without a task of ours; the hold gives the animation
            // a moment to blend out, then stands the actor still again where it was held.
            if stopped_any_task || cleared_tasks {
                if let Some(hold) = self.scene_hold_mut(ped) {
                    hold.native_anim_task = false;
                    hold.standing = false;
                    hold.quiet_ticks = 0;
                }
            }
        }
    }

    fn set_two_bone_ik_pin(
        &mut self,
        actor: EntityHandle,
        limb: LimbSlot,
        target_world: [f32; 3],
        pole_world: [f32; 3],
        weight: f32,
    ) -> OpOutcome {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner
                .set_two_bone_ik_pin(actor, limb, target_world, pole_world, weight);
        }
        let slot_idx = limb as usize;
        if slot_idx >= 4 {
            return self.pose_outcome(false);
        }
        let active_pin = weight.is_finite()
            && weight > 1e-4
            && target_world.iter().all(|v| v.is_finite())
            && pole_world.iter().all(|v| v.is_finite());

        if !active_pin {
            let mut changed = false;
            if let Some(state) = self.active_skeleton_actors.get_mut(&actor) {
                if state.live_ik_pins[slot_idx].take().is_some() {
                    changed = true;
                    if !state.has_any_active_work() {
                        self.active_skeleton_actors.remove(&actor);
                    }
                }
            }
            if changed {
                self.skeleton_state_dirty = true;
                if !self.in_command_batch {
                    let tick = self.skeleton_tick.saturating_add(1);
                    self.publish_active_skeleton_actors(tick);
                }
            }
            return OpOutcome::Applied;
        }

        let ped = Self::resolve_entity_id(actor);
        let cached_skel = if ped != 0 {
            if self.mode != LiveBackendMode::StubFallback && self.handle_to_entity_va != 0 {
                self.resolve_or_refresh_cached_skeleton(ped)
            } else {
                self.live_skeleton_cache.get(&ped).cloned()
            }
        } else {
            None
        };
        let Some(skel) = cached_skel else {
            return self.pose_outcome(false);
        };
        let Some((upper_parent_idx, upper_idx, mid_idx, end_idx)) =
            skel.resolve_limb_chain(limb, &self.bone_map)
        else {
            return self.pose_outcome(false);
        };
        let (pelvis_bone_idx, pelvis_parent_idx) = skel
            .resolve_pelvis_offset_target(&self.bone_map)
            .unwrap_or((0, -1));
        let pin = LiveTwoBoneIkPin {
            upper_parent_idx,
            upper_idx,
            mid_idx,
            end_idx,
            target_world,
            pole_world,
            weight: weight.clamp(0.0, 1.0),
            keep_end_level: matches!(limb, LimbSlot::LeftFoot | LimbSlot::RightFoot),
        };

        let state = self
            .active_skeleton_actors
            .entry(actor)
            .or_insert_with(|| ActiveActorSkeletonState {
                actor,
                cr_skeleton_ptr: skel.cr_skeleton_ptr,
                expected_bone_count: skel.total_bones as u16,
                skel_scale: skel.skel_scale,
                self_collision: skel.self_collision,
                canonical_sample_bones: skel
                    .canonical_bone_indices
                    .iter()
                    .copied()
                    .take(MAX_PRE_IK_BONES)
                    .collect(),
                layers: BTreeMap::new(),
                live_ik_pins: [None; 4],
                live_six_dof_effectors: [None; 4],
                live_axial_effectors: [None; 3],
                live_pelvis_offset_world: None,
                pelvis_bone_idx,
                pelvis_parent_idx,
            });
        state.cr_skeleton_ptr = skel.cr_skeleton_ptr;
        state.expected_bone_count = skel.total_bones as u16;
        state.skel_scale = skel.skel_scale;
        if state.canonical_sample_bones.is_empty() && !skel.canonical_bone_indices.is_empty() {
            state.canonical_sample_bones = skel
                .canonical_bone_indices
                .iter()
                .copied()
                .take(MAX_PRE_IK_BONES)
                .collect();
        }
        state.pelvis_bone_idx = pelvis_bone_idx;
        state.pelvis_parent_idx = pelvis_parent_idx;
        state.live_ik_pins[slot_idx] = Some(pin);

        self.skeleton_state_dirty = true;
        if !self.in_command_batch {
            let tick = self.skeleton_tick.saturating_add(1);
            self.publish_active_skeleton_actors(tick);
        }
        self.pose_outcome(true)
    }

    fn set_six_dof_effector(&mut self, params: SixDofEffectorParams) -> OpOutcome {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_six_dof_effector(params);
        }
        let pos_w = if params.position_weight.is_finite() {
            params.position_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ori_w = if params.orientation_weight.is_finite() {
            params.orientation_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let active_eff = (pos_w > 1e-4 || ori_w > 1e-4)
            && params.target_world.iter().all(|v| v.is_finite())
            && params.source_offset_local.iter().all(|v| v.is_finite());

        // Handle non-limb axial effectors (`SKEL_Head`, `SKEL_Pelvis`, `SKEL_Spine0..3`) alongside
        // the 4 limb chains so head/pelvis/spine contact anchors reach the live skeleton.
        let axial_slot = match params.source_bone_id {
            backlot_bridge::bones::SKEL_HEAD => Some((0usize, false)),
            backlot_bridge::bones::SKEL_PELVIS => Some((1usize, true)),
            backlot_bridge::bones::SKEL_SPINE0
            | backlot_bridge::bones::SKEL_SPINE1
            | backlot_bridge::bones::SKEL_SPINE2
            | backlot_bridge::bones::SKEL_SPINE3 => Some((2usize, false)),
            _ => None,
        };
        if let Some((slot_idx, is_pelvis)) = axial_slot {
            if !active_eff {
                let mut changed = false;
                if let Some(state) = self.active_skeleton_actors.get_mut(&params.actor) {
                    if state.live_axial_effectors[slot_idx].take().is_some() {
                        changed = true;
                        if !state.has_any_active_work() {
                            self.active_skeleton_actors.remove(&params.actor);
                        }
                    }
                }
                if changed {
                    self.skeleton_state_dirty = true;
                    if !self.in_command_batch {
                        let tick = self.skeleton_tick.saturating_add(1);
                        self.publish_active_skeleton_actors(tick);
                    }
                }
                return OpOutcome::Applied;
            }
            let ped = Self::resolve_entity_id(params.actor);
            let cached_skel = if ped != 0 {
                if self.mode != LiveBackendMode::StubFallback && self.handle_to_entity_va != 0 {
                    self.resolve_or_refresh_cached_skeleton(ped)
                } else {
                    self.live_skeleton_cache.get(&ped).cloned()
                }
            } else {
                None
            };
            let Some(skel) = cached_skel else {
                return self.pose_outcome(false);
            };
            let Some(live_bone) = skel.resolve_bone(params.source_bone_id, &self.bone_map) else {
                return self.pose_outcome(false);
            };
            let parent_idx = skel.composite_parent_index(live_bone);
            let live_rest_obj_rot = skel
                .canonical_bone_indices
                .iter()
                .find_map(|&(cid, _, rest)| (cid == params.source_bone_id).then_some(rest))
                .unwrap_or_else(|| skel.live_retarget_obj_rot_for(live_bone));
            let (pelvis_bone_idx, pelvis_parent_idx) = skel
                .resolve_pelvis_offset_target(&self.bone_map)
                .unwrap_or((0, -1));
            let eff = LiveAxialEffector {
                parent_idx,
                bone_idx: live_bone.bone_index,
                is_pelvis,
                align_mode: params.align_mode,
                source_offset_local: params.source_offset_local,
                source_rot_local: params.source_rot_local,
                target_world: params.target_world,
                target_rot_canon_world: params.target_rot,
                live_rest_obj_rot,
                position_weight: pos_w,
                orientation_weight: ori_w,
            };
            let state = self
                .active_skeleton_actors
                .entry(params.actor)
                .or_insert_with(|| ActiveActorSkeletonState {
                    actor: params.actor,
                    cr_skeleton_ptr: skel.cr_skeleton_ptr,
                    expected_bone_count: skel.total_bones as u16,
                    skel_scale: skel.skel_scale,
                    self_collision: skel.self_collision,
                    canonical_sample_bones: skel
                        .canonical_bone_indices
                        .iter()
                        .copied()
                        .take(MAX_PRE_IK_BONES)
                        .collect(),
                    layers: BTreeMap::new(),
                    live_ik_pins: [None; 4],
                    live_six_dof_effectors: [None; 4],
                    live_axial_effectors: [None; 3],
                    live_pelvis_offset_world: None,
                    pelvis_bone_idx,
                    pelvis_parent_idx,
                });
            state.cr_skeleton_ptr = skel.cr_skeleton_ptr;
            state.expected_bone_count = skel.total_bones as u16;
            state.skel_scale = skel.skel_scale;
            if state.canonical_sample_bones.is_empty() && !skel.canonical_bone_indices.is_empty() {
                state.canonical_sample_bones = skel
                    .canonical_bone_indices
                    .iter()
                    .copied()
                    .take(MAX_PRE_IK_BONES)
                    .collect();
            }
            state.pelvis_bone_idx = pelvis_bone_idx;
            state.pelvis_parent_idx = pelvis_parent_idx;
            state.live_axial_effectors[slot_idx] = Some(eff);
            self.skeleton_state_dirty = true;
            if !self.in_command_batch {
                let tick = self.skeleton_tick.saturating_add(1);
                self.publish_active_skeleton_actors(tick);
            }
            return self.pose_outcome(true);
        }

        let Some(limb) = (match params.source_bone_id {
            backlot_bridge::bones::SKEL_L_HAND => Some(LimbSlot::LeftHand),
            backlot_bridge::bones::SKEL_R_HAND => Some(LimbSlot::RightHand),
            backlot_bridge::bones::SKEL_L_FOOT => Some(LimbSlot::LeftFoot),
            backlot_bridge::bones::SKEL_R_FOOT => Some(LimbSlot::RightFoot),
            _ => None,
        }) else {
            return self.pose_outcome(false);
        };
        let slot_idx = limb as usize;

        if !active_eff {
            self.last_six_dof_swivels.remove(&(params.actor, slot_idx));
            let mut changed = false;
            if let Some(state) = self.active_skeleton_actors.get_mut(&params.actor) {
                if state.live_six_dof_effectors[slot_idx].take().is_some() {
                    changed = true;
                    if !state.has_any_active_work() {
                        self.active_skeleton_actors.remove(&params.actor);
                    }
                }
            }
            if changed {
                self.skeleton_state_dirty = true;
                if !self.in_command_batch {
                    let tick = self.skeleton_tick.saturating_add(1);
                    self.publish_active_skeleton_actors(tick);
                }
            }
            return OpOutcome::Applied;
        }

        let ped = Self::resolve_entity_id(params.actor);
        let cached_skel = if ped != 0 {
            if self.mode != LiveBackendMode::StubFallback && self.handle_to_entity_va != 0 {
                self.resolve_or_refresh_cached_skeleton(ped)
            } else {
                self.live_skeleton_cache.get(&ped).cloned()
            }
        } else {
            None
        };
        let Some(skel) = cached_skel else {
            return self.pose_outcome(false);
        };
        let Some((upper_parent_idx, upper_idx, mid_idx, end_idx)) =
            skel.resolve_limb_chain(limb, &self.bone_map)
        else {
            return self.pose_outcome(false);
        };
        let end_live_rest_obj_rot = skel
            .canonical_bone_indices
            .iter()
            .find_map(|&(cid, _, rest)| (cid == params.source_bone_id).then_some(rest))
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let (pelvis_bone_idx, pelvis_parent_idx) = skel
            .resolve_pelvis_offset_target(&self.bone_map)
            .unwrap_or((0, -1));
        let is_leg = matches!(limb, LimbSlot::LeftFoot | LimbSlot::RightFoot);
        let (_, mid_id, _) = backlot_bridge::limb_chain_bone_ids(limb);
        let mid_neutral_local_rot = skel
            .resolve_bone(mid_id, &self.bone_map)
            .map_or([0.0, 0.0, 0.0, 1.0], |b| b.retarget_rest_local_rot);
        let end_neutral_local_rot = skel
            .resolve_bone(params.source_bone_id, &self.bone_map)
            .map_or([0.0, 0.0, 0.0, 1.0], |b| b.retarget_rest_local_rot);
        let prev_swivel_hint_rad = self
            .skeleton_queue
            .read_six_dof_swivel(skel.cr_skeleton_ptr, slot_idx)
            .or_else(|| {
                self.last_six_dof_swivels
                    .get(&(params.actor, slot_idx))
                    .copied()
            })
            .unwrap_or(0.0);
        self.last_six_dof_swivels
            .insert((params.actor, slot_idx), prev_swivel_hint_rad);
        let (clavicle_idx, spine3_idx, forearm_roll_idx) = if is_leg {
            (-1, -1, -1)
        } else {
            let clav_id = if limb == LimbSlot::LeftHand {
                backlot_bridge::bones::SKEL_L_CLAVICLE
            } else {
                backlot_bridge::bones::SKEL_R_CLAVICLE
            };
            let clav = skel
                .resolve_bone(clav_id, &self.bone_map)
                .map_or(-1, |b| i16::try_from(b.bone_index).unwrap_or(-1));
            let spine3 = skel
                .resolve_bone(backlot_bridge::bones::SKEL_SPINE3, &self.bone_map)
                .map_or(-1, |b| i16::try_from(b.bone_index).unwrap_or(-1));
            let roll_names = if limb == LimbSlot::LeftHand {
                ["RB_L_ForeArmRoll", "RB_L_ForearmRoll"]
            } else {
                ["RB_R_ForeArmRoll", "RB_R_ForearmRoll"]
            };
            let forearm_roll = roll_names
                .iter()
                .find_map(|name| {
                    let bid = backlot_bridge::resolve_bone_id(name);
                    skel.resolve_bone(bid, &self.bone_map)
                        .and_then(|b| i16::try_from(b.bone_index).ok())
                })
                .unwrap_or(-1);
            (clav, spine3, forearm_roll)
        };
        let eff = LiveSixDofEffector {
            upper_parent_idx,
            upper_idx,
            mid_idx,
            end_idx,
            source_offset_local: params.source_offset_local,
            source_rot_local: params.source_rot_local,
            target_world: params.target_world,
            target_rot_canon_world: params.target_rot,
            end_live_rest_obj_rot,
            position_weight: pos_w,
            orientation_weight: ori_w,
            is_leg,
            clavicle_idx,
            spine3_idx,
            spine_reach_share: if is_leg { 0.0 } else { LIVE_SIX_DOF_ARM_REACH_SHARE },
            end_neutral_local_rot,
            max_wrist_deviation_deg: if is_leg {
                0.0
            } else {
                crate::cr_skeleton::SIX_DOF_DEFAULT_MAX_WRIST_DEVIATION_DEG
            },
            min_elbow_interior_deg: if is_leg {
                0.0
            } else {
                crate::cr_skeleton::SIX_DOF_DEFAULT_MIN_ELBOW_INTERIOR_DEG
            },
            // Canonical hand space: digits point along `+X` on the left hand, `-X` on the right.
            end_distal_axis_local: match limb {
                LimbSlot::LeftHand => [1.0, 0.0, 0.0],
                LimbSlot::RightHand => [-1.0, 0.0, 0.0],
                LimbSlot::LeftFoot | LimbSlot::RightFoot => [0.0; 3],
            },
            align_mode: params.align_mode,
            forearm_roll_idx,
            mid_neutral_local_rot,
            prev_swivel_hint_rad,
        };

        let state = self
            .active_skeleton_actors
            .entry(params.actor)
            .or_insert_with(|| ActiveActorSkeletonState {
                actor: params.actor,
                cr_skeleton_ptr: skel.cr_skeleton_ptr,
                expected_bone_count: skel.total_bones as u16,
                skel_scale: skel.skel_scale,
                self_collision: skel.self_collision,
                canonical_sample_bones: skel
                    .canonical_bone_indices
                    .iter()
                    .copied()
                    .take(MAX_PRE_IK_BONES)
                    .collect(),
                layers: BTreeMap::new(),
                live_ik_pins: [None; 4],
                live_six_dof_effectors: [None; 4],
                live_axial_effectors: [None; 3],
                live_pelvis_offset_world: None,
                pelvis_bone_idx,
                pelvis_parent_idx,
            });
        state.cr_skeleton_ptr = skel.cr_skeleton_ptr;
        state.expected_bone_count = skel.total_bones as u16;
        state.skel_scale = skel.skel_scale;
        if state.canonical_sample_bones.is_empty() && !skel.canonical_bone_indices.is_empty() {
            state.canonical_sample_bones = skel
                .canonical_bone_indices
                .iter()
                .copied()
                .take(MAX_PRE_IK_BONES)
                .collect();
        }
        state.pelvis_bone_idx = pelvis_bone_idx;
        state.pelvis_parent_idx = pelvis_parent_idx;
        state.live_six_dof_effectors[slot_idx] = Some(eff);

        self.skeleton_state_dirty = true;
        if !self.in_command_batch {
            let tick = self.skeleton_tick.saturating_add(1);
            self.publish_active_skeleton_actors(tick);
        }
        self.pose_outcome(true)
    }

    fn set_pelvis_offset(&mut self, actor: EntityHandle, delta_world: [f32; 3], weight: f32) -> OpOutcome {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_pelvis_offset(actor, delta_world, weight);
        }
        let delta_finite = delta_world.iter().all(|v| v.is_finite());
        let delta_nonzero = delta_finite
            && (delta_world[0] * delta_world[0]
                + delta_world[1] * delta_world[1]
                + delta_world[2] * delta_world[2])
                > 1e-10;
        let active_offset = weight.is_finite() && weight > 1e-4 && delta_nonzero;

        if !active_offset {
            let mut changed = false;
            if let Some(state) = self.active_skeleton_actors.get_mut(&actor) {
                if state.live_pelvis_offset_world.take().is_some() {
                    changed = true;
                    if !state.has_any_active_work() {
                        self.active_skeleton_actors.remove(&actor);
                    }
                }
            }
            if changed {
                self.skeleton_state_dirty = true;
                if !self.in_command_batch {
                    let tick = self.skeleton_tick.saturating_add(1);
                    self.publish_active_skeleton_actors(tick);
                }
            }
            return OpOutcome::Applied;
        }

        let ped = Self::resolve_entity_id(actor);
        let cached_skel = if ped != 0 {
            if self.mode != LiveBackendMode::StubFallback && self.handle_to_entity_va != 0 {
                self.resolve_or_refresh_cached_skeleton(ped)
            } else {
                self.live_skeleton_cache.get(&ped).cloned()
            }
        } else {
            None
        };
        let Some(skel) = cached_skel else {
            return self.pose_outcome(false);
        };
        let Some((pelvis_bone_idx, pelvis_parent_idx)) =
            skel.resolve_pelvis_offset_target(&self.bone_map)
        else {
            return self.pose_outcome(false);
        };

        let state = self
            .active_skeleton_actors
            .entry(actor)
            .or_insert_with(|| ActiveActorSkeletonState {
                actor,
                cr_skeleton_ptr: skel.cr_skeleton_ptr,
                expected_bone_count: skel.total_bones as u16,
                skel_scale: skel.skel_scale,
                self_collision: skel.self_collision,
                canonical_sample_bones: skel
                    .canonical_bone_indices
                    .iter()
                    .copied()
                    .take(MAX_PRE_IK_BONES)
                    .collect(),
                layers: BTreeMap::new(),
                live_ik_pins: [None; 4],
                live_six_dof_effectors: [None; 4],
                live_axial_effectors: [None; 3],
                live_pelvis_offset_world: None,
                pelvis_bone_idx,
                pelvis_parent_idx,
            });
        state.cr_skeleton_ptr = skel.cr_skeleton_ptr;
        state.expected_bone_count = skel.total_bones as u16;
        state.skel_scale = skel.skel_scale;
        if state.canonical_sample_bones.is_empty() && !skel.canonical_bone_indices.is_empty() {
            state.canonical_sample_bones = skel
                .canonical_bone_indices
                .iter()
                .copied()
                .take(MAX_PRE_IK_BONES)
                .collect();
        }
        state.pelvis_bone_idx = pelvis_bone_idx;
        state.pelvis_parent_idx = pelvis_parent_idx;
        state.live_pelvis_offset_world = Some((delta_world, weight.clamp(0.0, 1.0)));

        self.skeleton_state_dirty = true;
        if !self.in_command_batch {
            let tick = self.skeleton_tick.saturating_add(1);
            self.publish_active_skeleton_actors(tick);
        }
        self.pose_outcome(true)
    }

    fn set_euphoria_stiffness(
        &mut self,
        actor: EntityHandle,
        body_part_mask: u32,
        stiffness: f32,
        damping: f32,
    ) {
        self.inner
            .set_euphoria_stiffness(actor, body_part_mask, stiffness, damping);
    }

    fn set_gaze_target(&mut self, actor: EntityHandle, target_world: [f32; 3], weight: f32) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_gaze_target(actor, target_world, weight);
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped != 0 && weight > 0.01 {
            use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32};
            let _ = self.call_native_readonly(
                crate::rdr2_natives::TASK_LOOK_AT_COORD,
                &[
                    arg_i32(ped),
                    arg_f32(target_world[0]),
                    arg_f32(target_world[1]),
                    arg_f32(target_world[2]),
                    arg_i32(1500),
                    0,
                    0,
                    arg_bool(false),
                ],
            );
        }
    }

    fn set_facial_expression(
        &mut self,
        actor: EntityHandle,
        expression: InternedId,
        weight: f32,
    ) {
        self.inner.set_facial_expression(actor, expression, weight);
    }

    fn set_playback_rate(&mut self, actor: EntityHandle, bone_mask: InternedId, rate: f32) {
        self.inner.set_playback_rate(actor, bone_mask, rate);
    }

    fn apply_bone_pose_overrides(
        &mut self,
        actor: EntityHandle,
        clip_hash: AnimClipHash,
        bone_mask: InternedId,
        additive: bool,
        weight: f32,
        overrides: &[BonePoseOverride],
    ) -> OpOutcome {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.apply_bone_pose_overrides(
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight,
                overrides,
            );
        }
        let layer_key = (clip_hash, bone_mask);
        let body_fit = layer_key == BODY_LAYER;
        if body_fit
            && (additive
                || !(weight == 0.0 && overrides.is_empty()
                    || weight == 1.0 && valid_body_fit(overrides)))
        {
            return OpOutcome::Failed;
        }
        if overrides.is_empty() || !weight.is_finite() || weight <= 0.0 {
            // Remove ONLY the matching `(clip_hash, bone_mask)` layer; preserve sibling layers on
            // the same actor and remove the actor entry only once all layers are gone.
            let mut changed = false;
            if let Some(state) = self.active_skeleton_actors.get_mut(&actor) {
                if state.layers.remove(&layer_key).is_some() {
                    if body_fit {
                        self.skeleton_queue.revoke_writes();
                    }
                    changed = true;
                    if !state.has_any_active_work() {
                        self.active_skeleton_actors.remove(&actor);
                    } else {
                        state.update_collision_weight();
                    }
                }
            }
            if changed {
                self.skeleton_state_dirty = true;
                if !self.in_command_batch {
                    let tick = self.skeleton_tick.saturating_add(1);
                    self.publish_active_skeleton_actors(tick);
                }
            }
            return OpOutcome::Applied;
        }

        // Pre-resolve live `crSkeleton*`, composite bone indices, and rest-pose orientations on
        // the script fiber so worker-thread `crSkeleton::Update` / Stage 1 `crFrame` hooks perform
        // zero allocations/lookups.
        let ped = Self::resolve_entity_id(actor);
        let cached_skel = if ped != 0 {
            if self.mode != LiveBackendMode::StubFallback && self.handle_to_entity_va != 0 {
                self.resolve_or_refresh_cached_skeleton(ped)
            } else {
                self.live_skeleton_cache.get(&ped).cloned()
            }
        } else {
            None
        };

        let shared_origin = bone_mask == backlot_bridge::hash_canonical_str("shared_origin_full_body");
        if shared_origin {
            // Imported pair motion needs a real root and the resolved worker path. A raw
            // Mat34 fallback cannot retain the native offsets for rotation-only tracks.
            let Some(skel) = &cached_skel else {
                return self.pose_outcome(false);
            };
            if additive
                || skel.cr_skeleton_ptr == 0
                || skel.root_bone.is_none()
                || !(skel.skel_scale > 0.1 && skel.skel_scale < 10.0)
            {
                return self.pose_outcome(false);
            }
        }

        // Without a resolved live skeleton the layer is still queued by bone name, but the
        // worker hook has no `crSkeleton*` to match it to: reported as failed, not applied.
        let skeleton_resolved = cached_skel.is_some();
        if body_fit {
            let usable = cached_skel.as_ref().is_some_and(|s| {
                s.cr_skeleton_ptr != 0 && (1..=u16::MAX as u32).contains(&s.total_bones)
            });
            if !usable
                || (self.mode != LiveBackendMode::StubFallback
                    && (!self.pose_outcome(true).is_applied()
                        || cr_skeleton_hook::live_identity(self.handle_to_entity_va, ped, &self.skeleton_layout)
                            != cached_skel.as_ref().map(CachedLiveSkeleton::identity)))
            {
                return self.pose_outcome(false);
            }
        }
        let mut root_writes = Vec::new();
        let mut pre_skin_writes = Vec::new();
        let mut post_facial_writes = Vec::new();
        let mut layer_batch = CrSkeletonWriteBatch::new();
        let is_pre_expr_ik = backlot_bridge::is_pre_expr_ik_clip_hash(clip_hash);
        let non_facial_pass = if backlot_bridge::is_closed_loop_procedural_clip_hash(clip_hash) {
            CrSkeletonPassOrder::PostBasePoseProcedural
        } else {
            CrSkeletonPassOrder::PostAnimPreSkinning
        };
        let owns_full_body_root = !additive
            && overrides.iter().any(|o| {
                o.bone_id == backlot_bridge::bones::SKEL_PELVIS
                    || o.bone_id == backlot_bridge::bones::SKEL_ROOT
            });

        if let Some(ref skel) = cached_skel {
            let mut root_rot: Option<[f32; 4]> = None;
            let mut root_rot_w: f32 = 0.0;
            let mut root_trans: Option<[f32; 3]> = None;
            let mut root_trans_w: f32 = 0.0;
            let mut root_scale: Option<[f32; 3]> = None;
            let mut full_body_root_w: f32 = 0.0;

            for ov in overrides {
                let eng_id = self.bone_map.to_engine(CanonicalBoneId(ov.bone_id)).0;
                // Dynamic discovery: resolve by unified live `m_Name` / canonical / `@role:aux.*`
                // index first, then fall back to mapped engine ID or raw engine ID.
                let live_bone = skel
                    .bones_by_resolved_id
                    .get(&ov.bone_id)
                    .or_else(|| skel.bones_by_engine_id.get(&eng_id))
                    .or_else(|| skel.bones_by_engine_id.get(&ov.bone_id));
                let Some(live_bone) = live_bone else {
                    continue;
                };
                // Prefer real live `crBoneData::m_Name` read from `crSkeletonData`, falling back
                // to registered names or canonical biped names.
                let bone_name = (!live_bone.name.is_empty())
                    .then_some(live_bone.name.as_str())
                    .or_else(|| self.known_bone_names.get(&ov.bone_id).map(String::as_str))
                    .or_else(|| bone_id_to_name(ov.bone_id));

                // Preserve native cloth/muscle/helper physics bones matching data-driven
                // `physics_bone_prefixes` unless explicitly driven in `explicitly_driven_physics_bones`
                // — EXCEPT canonical palm prop-attachment sockets (`PH_L_Hand` / `PH_R_Hand`) driven
                // by `PRE_EXPR_IK` to zero native cowboy/idle socket twist off IK-solved hands.
                let admit_pre_expr_prop_socket = is_pre_expr_ik
                    && backlot_bridge::bones::is_canonical_prop_socket(ov.bone_id);
                if !admit_pre_expr_prop_socket {
                    if let Some(name) = bone_name {
                        let preserve = should_preserve_physics_bone_with_prefixes(
                            name,
                            &self.physics_bone_prefixes,
                            &self.explicitly_driven_physics_bones,
                            ov.bone_id,
                        ) && should_preserve_physics_bone_with_prefixes(
                            name,
                            &self.physics_bone_prefixes,
                            &self.explicitly_driven_physics_bones,
                            live_bone.engine_bone_id,
                        );
                        if preserve {
                            continue;
                        }
                    }
                }

                // A matrix cannot express a scale-only write without replacing native pose channels.
                if !body_fit && !shared_origin {
                    // Push resolved `live_bone.bone_index` (not canonical bone tag e.g. `57005`) into
                    // the Mat34V fallback batch so `try_apply_for_actor` indexes valid skeleton slots.
                    let mat = CrBoneMatrix3x4::from_transform_pod(TransformPod {
                        position: ov.local_translation.unwrap_or([0.0, 0.0, 0.0]),
                        rotation: ov.local_rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
                    });
                    layer_batch.push_for_pass(
                        live_bone.bone_index,
                        bone_name,
                        non_facial_pass,
                        mat,
                    );
                }

                let mut adjusted_translation = ov
                    .local_translation
                    .filter(|t| t.iter().all(|v| v.is_finite()));
                if shared_origin {
                    // Imported child offsets include the whole bind length. Keep native lengths.
                    // Pair placement is already in metres. Both worker stages apply skel_scale
                    // after the usual canonical translation safety checks.
                    adjusted_translation = match ov.bone_id {
                        backlot_bridge::bones::SKEL_PELVIS | backlot_bridge::bones::SKEL_ROOT => {
                            adjusted_translation.map(|t| t.map(|v| v / skel.skel_scale))
                        }
                        _ => None,
                    };
                }
                let adjusted_scale = ov
                    .local_scale
                    .filter(|s| s.iter().all(|v| v.is_finite()));

                let is_root_bone = ov.bone_id == backlot_bridge::bones::SKEL_ROOT
                    || skel
                        .root_bone
                        .as_ref()
                        .is_some_and(|rb| live_bone.bone_index == rb.bone_index);
                if is_root_bone && skel.root_bone.is_some() {
                    // NEVER send `SKEL_ROOT` (`parent = -1`) into `pre_skin_writes`: `pre_skin_writes`
                    // uses `crSkeletonData` bind-pose alignment (`default_rot = R_z(π)` on RDR2),
                    // which would spin the entire skeleton 180° backward away from `SET_ENTITY_HEADING`
                    // and overwrite `SKEL_Pelvis`'s routed root translation! Route ALL `SKEL_ROOT`
                    // channels into `root_writes` (`DEFAULT_CANON_TO_REST_OBJ_ROT` Entity `+Y`-forward
                    // basis + `skel.live_root_rest_rot`).
                    full_body_root_w = full_body_root_w.max(ov.weight);
                    if let Some(q) = ov
                        .local_rotation
                        .filter(|q| q.iter().all(|v| v.is_finite()))
                    {
                        root_rot = Some(q);
                        root_rot_w = root_rot_w.max(ov.weight);
                    }
                    if let Some(t) = adjusted_translation {
                        root_trans = Some(match root_trans {
                            Some(prev) => [prev[0] + t[0], prev[1] + t[1], prev[2] + t[2]],
                            None => t,
                        });
                        root_trans_w = root_trans_w.max(ov.weight);
                    }
                    if let Some(s) = adjusted_scale {
                        root_scale = Some(s);
                    }
                    continue;
                }

                if ov.bone_id == backlot_bridge::bones::SKEL_PELVIS {
                    full_body_root_w = full_body_root_w.max(ov.weight);
                }

                // Route `SKEL_Pelvis` translation onto `SKEL_ROOT` so all composite sub-skeletons
                // (holsters, gunbelts, coats, head) move together without detachment.
                let route_pelvis_trans_to_root = ov.bone_id == backlot_bridge::bones::SKEL_PELVIS
                    && adjusted_translation.is_some()
                    && skel.root_bone.is_some();

                let entry = ResolvedBoneWrite {
                    bone_index: live_bone.bone_index,
                    engine_bone_id: live_bone.engine_bone_id,
                    local_rotation: ov.local_rotation,
                    local_translation: if route_pelvis_trans_to_root {
                        None
                    } else {
                        adjusted_translation
                    },
                    local_scale: adjusted_scale,
                    rest_local_rot: live_bone.retarget_rest_local_rot,
                    rest_local_pos: live_bone.default_pos,
                    parent_rest_obj_rot: live_bone.retarget_parent_rest_obj_rot,
                    weight: ov.weight,
                    apply_translation: !route_pelvis_trans_to_root
                        && adjusted_translation.is_some(),
                };
                // Strictly respect the command's `additive` flag and route facial/helper/aux bones
                // to Stage 2 `PostFacialAndHelper` using the live `crBoneData::m_Name`.
                if bone_name.is_some_and(is_post_facial_or_helper_bone) {
                    post_facial_writes.push(entry);
                } else {
                    pre_skin_writes.push(entry);
                }

                if route_pelvis_trans_to_root {
                    if let Some(t) = adjusted_translation {
                        root_trans = Some(match root_trans {
                            Some(prev) => [prev[0] + t[0], prev[1] + t[1], prev[2] + t[2]],
                            None => t,
                        });
                        root_trans_w = root_trans_w.max(ov.weight);
                    }
                }

                // RAGE 8 split-pelvis bridge: when `SKEL_Spine_Root` is a sibling of `SKEL_Pelvis`
                // under `SKEL_ROOT`, propagate `SKEL_Pelvis`'s rotation onto `SKEL_Spine_Root` with
                // the same `mode` so upper torso and waist stay aligned at every angle.
                if ov.bone_id == backlot_bridge::bones::SKEL_PELVIS {
                    if let Some(ref sr) = skel.spine_root_bone {
                        let already_driven = overrides
                            .iter()
                            .any(|o| o.bone_id == sr.engine_bone_id);
                        if !already_driven {
                            pre_skin_writes.push(ResolvedBoneWrite {
                                bone_index: sr.bone_index,
                                engine_bone_id: sr.engine_bone_id,
                                local_rotation: ov.local_rotation,
                                local_translation: None,
                                local_scale: None,
                                rest_local_rot: sr.retarget_rest_local_rot,
                                rest_local_pos: sr.default_pos,
                                parent_rest_obj_rot: sr.retarget_parent_rest_obj_rot,
                                weight: ov.weight,
                                apply_translation: false,
                            });
                        }
                    }
                }
            }

            if let Some(ref rb) = skel.root_bone {
                // For full-body Override clips (`owns_full_body_root`), also pin `SKEL_ROOT`
                // rotation to canonical identity (`skel.live_root_rest_rot`) when the clip has no
                // explicit `SKEL_ROOT` track so residual vanilla idle/turn yaw on `SKEL_ROOT`
                // never twists paired actors off `SET_ENTITY_HEADING`.
                if owns_full_body_root && root_rot.is_none() && full_body_root_w > 0.0 {
                    root_rot = Some([0.0, 0.0, 0.0, 1.0]);
                    root_rot_w = full_body_root_w;
                }
                if root_rot.is_some() || root_trans.is_some() || root_scale.is_some() {
                    let pelvis_h_m =
                        (f32::from(skel.rest_metrics.pelvis_height_mm) / 1000.0).max(0.1);
                    let root_rest_pos = {
                        let dp = glam::Vec3::from_array(rb.default_pos);
                        if dp.is_finite() && dp.length() < 0.5 * pelvis_h_m {
                            rb.default_pos
                        } else {
                            [0.0, 0.0, 0.0]
                        }
                    };
                    if root_rot.is_some()
                        && root_trans.is_some()
                        && (root_rot_w - root_trans_w).abs() > 1e-4
                    {
                        root_writes.push(ResolvedBoneWrite {
                            bone_index: rb.bone_index,
                            engine_bone_id: rb.engine_bone_id,
                            local_rotation: root_rot,
                            local_translation: None,
                            local_scale: root_scale,
                            rest_local_rot: skel.live_root_rest_rot,
                            rest_local_pos: root_rest_pos,
                            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            weight: root_rot_w,
                            apply_translation: false,
                        });
                        root_writes.push(ResolvedBoneWrite {
                            bone_index: rb.bone_index,
                            engine_bone_id: rb.engine_bone_id,
                            local_rotation: None,
                            local_translation: root_trans,
                            local_scale: None,
                            rest_local_rot: skel.live_root_rest_rot,
                            rest_local_pos: root_rest_pos,
                            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            weight: root_trans_w,
                            apply_translation: true,
                        });
                    } else {
                        let w = if root_trans.is_some() {
                            root_trans_w.max(root_rot_w)
                        } else if root_rot.is_some() {
                            root_rot_w
                        } else {
                            full_body_root_w.max(1.0)
                        };
                        root_writes.push(ResolvedBoneWrite {
                            bone_index: rb.bone_index,
                            engine_bone_id: rb.engine_bone_id,
                            local_rotation: root_rot,
                            local_translation: root_trans,
                            local_scale: root_scale,
                            rest_local_rot: skel.live_root_rest_rot,
                            rest_local_pos: root_rest_pos,
                            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            weight: w,
                            apply_translation: root_trans.is_some(),
                        });
                    }
                }
            }
        } else {
            for ov in overrides {
                let bone_name = self
                    .known_bone_names
                    .get(&ov.bone_id)
                    .map(String::as_str)
                    .or_else(|| bone_id_to_name(ov.bone_id));
                let admit_pre_expr_prop_socket = is_pre_expr_ik
                    && backlot_bridge::bones::is_canonical_prop_socket(ov.bone_id);
                if !admit_pre_expr_prop_socket {
                    if let Some(name) = bone_name {
                        if should_preserve_physics_bone_with_prefixes(
                            name,
                            &self.physics_bone_prefixes,
                            &self.explicitly_driven_physics_bones,
                            ov.bone_id,
                        ) {
                            continue;
                        }
                    }
                }
                let mat = CrBoneMatrix3x4::from_transform_pod(TransformPod {
                    position: ov.local_translation.unwrap_or([0.0, 0.0, 0.0]),
                    rotation: ov.local_rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
                });
                layer_batch.push_for_pass(ov.bone_id, bone_name, non_facial_pass, mat);
            }
        }

        let mode = if additive {
            PoseLayerMode::Additive
        } else {
            PoseLayerMode::Override
        };
        if body_fit {
            // Resolve atomically, rejecting missing, filtered, aliased or invalid indices.
            let count = cached_skel.as_ref().map_or(0, |s| s.total_bones);
            if pre_skin_writes.len() != overrides.len()
                || pre_skin_writes.iter().enumerate().any(|(i, w)| {
                    u32::from(w.bone_index) >= count
                        || pre_skin_writes[..i]
                            .iter()
                            .any(|other| other.bone_index == w.bone_index)
                })
            {
                return self.pose_outcome(false);
            }
        }
        let layer_id = Self::compute_pose_layer_id(clip_hash, bone_mask);
        let priority = if additive {
            20
        } else if backlot_bridge::is_pre_expr_ik_clip_hash(clip_hash) {
            // Epic #34 Phase 2: pre-expression XPBD/PBIK solver overrides base `.bclip` (`10`)
            // and partial masks (`15`) directly inside Stage-1 `crFrame` BEFORE `.yed` runs.
            18
        } else if owns_full_body_root {
            10
        } else {
            // Partial/procedural Override layers (e.g. synthesized finger grasp, hand/upper-body
            // masks) must always sort after full-body base clips rather than relying on hash order.
            15
        };
        let clamped_w = weight.clamp(0.0, 1.0);

        let canon_to_rest_obj_rot = cached_skel
            .as_ref()
            .map_or(DEFAULT_CANON_TO_REST_OBJ_ROT, |s| s.canon_to_rest_obj_rot);
        let mut layer_resolved = Vec::new();
        if !root_writes.is_empty() {
            // `SKEL_ROOT` (`parent = -1`) translation lives directly in RAGE entity object space
            // (`+X = Right, +Y = Forward, +Z = Up`) BEFORE `Local[0].rotation` is applied, so
            // canonical `z_up_rh` (`+X = Left, -Y = Forward`) maps into `SKEL_ROOT` translation
            // via entity-space `R_z(π)` (`DEFAULT_CANON_TO_REST_OBJ_ROT`), while all child bones
            // under `SKEL_ROOT` use the auto-detected `crSkeletonData` rest alignment.
            // Full-body `Override` clips emit `PoseLayerMode::Override` (100% idempotent, zero
            // vanilla idle hip-sway drift, exact 1.0x sway); additive clips keep `Additive`.
            layer_resolved.push(ResolvedPoseLayer {
                layer_id: layer_id ^ 0x524F_4F54_u64,
                priority: 5,
                mode,
                retarget: PoseRetargetMode::CanonicalDelta,
                pass: non_facial_pass,
                weight: clamped_w,
                canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                writes: root_writes,
            });
        }
        if !pre_skin_writes.is_empty() {
            layer_resolved.push(ResolvedPoseLayer {
                layer_id,
                priority,
                mode,
                retarget: PoseRetargetMode::CanonicalDelta,
                pass: non_facial_pass,
                weight: clamped_w,
                canon_to_rest_obj_rot,
                writes: pre_skin_writes,
            });
        }
        if !post_facial_writes.is_empty() {
            layer_resolved.push(ResolvedPoseLayer {
                layer_id,
                priority,
                mode,
                retarget: PoseRetargetMode::CanonicalDelta,
                pass: CrSkeletonPassOrder::PostFacialAndHelper,
                weight: clamped_w,
                canon_to_rest_obj_rot,
                writes: post_facial_writes,
            });
        }

        let (pelvis_bone_idx, pelvis_parent_idx) = cached_skel
            .as_ref()
            .and_then(|s| s.resolve_pelvis_offset_target(&self.bone_map))
            .unwrap_or((0, -1));
        let state = self
            .active_skeleton_actors
            .entry(actor)
            .or_insert_with(|| ActiveActorSkeletonState {
                actor,
                cr_skeleton_ptr: cached_skel.as_ref().map_or(0, |s| s.cr_skeleton_ptr),
                expected_bone_count: cached_skel.as_ref().map_or(0, |s| s.total_bones as u16),
                skel_scale: cached_skel.as_ref().map_or(1.0, |s| s.skel_scale),
                self_collision: cached_skel
                    .as_ref()
                    .map_or_else(SelfCollisionArmIndices::default, |s| s.self_collision),
                canonical_sample_bones: cached_skel.as_ref().map_or_else(Vec::new, |s| {
                    s.canonical_bone_indices
                        .iter()
                        .copied()
                        .take(MAX_PRE_IK_BONES)
                        .collect()
                }),
                layers: BTreeMap::new(),
                live_ik_pins: [None; 4],
                live_six_dof_effectors: [None; 4],
                live_axial_effectors: [None; 3],
                live_pelvis_offset_world: None,
                pelvis_bone_idx,
                pelvis_parent_idx,
            });

        if let Some(ref skel) = cached_skel {
            state.cr_skeleton_ptr = skel.cr_skeleton_ptr;
            state.expected_bone_count = skel.total_bones as u16;
            state.skel_scale = skel.skel_scale;
            state.self_collision = skel.self_collision;
            if state.canonical_sample_bones.is_empty() && !skel.canonical_bone_indices.is_empty() {
                state.canonical_sample_bones = skel
                    .canonical_bone_indices
                    .iter()
                    .copied()
                    .take(MAX_PRE_IK_BONES)
                    .collect();
            }
            state.pelvis_bone_idx = pelvis_bone_idx;
            state.pelvis_parent_idx = pelvis_parent_idx;
        }
        if body_fit {
            // Revoke this generation even in pinned frames, without disturbing other actors.
            if let Some(previous) = state.layers.get(&BODY_LAYER).and_then(|layer| layer.fit.as_ref()) {
                previous.retire();
            }
        }
        state.layers.insert(
            layer_key,
            ActiveSkeletonLayerEntry {
                fit: cached_skel
                    .as_ref()
                    .filter(|_| body_fit)
                    .map(|skel| Arc::new(cr_skeleton::FitReceipt::new(skel.identity(), layer_id))),
                bone_mask,
                weight: clamped_w,
                owns_full_body_root,
                resolved_layers: layer_resolved,
                batch: layer_batch,
            },
        );
        state.update_collision_weight();

        self.skeleton_state_dirty = true;
        if !self.in_command_batch {
            let tick = self.skeleton_tick.saturating_add(1);
            self.publish_active_skeleton_actors(tick);
        }
        self.pose_outcome(skeleton_resolved)
    }

    fn attach_prop(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
        bone_id: u16,
        offset_local: [f32; 3],
        rotation_local_euler_deg: [f32; 3],
    ) {
        self.inner.attach_prop(
            actor,
            scene,
            prop_model_hash,
            bone_id,
            offset_local,
            rotation_local_euler_deg,
        );
        if self.mode == LiveBackendMode::StubFallback {
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped == 0 {
            return;
        }
        // Idempotent live guard: if this `(actor, scene, prop)` is already spawned & alive,
        // keep the existing attached prop rather than spawning & leaking a duplicate object.
        if let Some(existing) = self
            .attached_live_props
            .get(&(actor, scene, prop_model_hash))
            .copied()
        {
            let still_exists = self
                .call_native_readonly(
                    crate::rdr2_natives::DOES_ENTITY_EXIST,
                    &[crate::scripthook_rdr2::arg_i32(existing.object_handle)],
                )
                .is_none_or(|r| (r[0] & 1) != 0);
            if still_exists {
                // Same prop, new pose: move the attachment instead of spawning a second object.
                let moved = existing
                    .offset_local
                    .iter()
                    .zip(&offset_local)
                    .chain(
                        existing
                            .rotation_local_euler_deg
                            .iter()
                            .zip(&rotation_local_euler_deg),
                    )
                    .any(|(a, b)| b.is_finite() && (a - b).abs() > 1e-5);
                if moved {
                    let pivot_offset_local = existing.bounds_min_max.map(|(min, max)| {
                        [
                            0.5 * (min[0] + max[0]),
                            0.5 * (min[1] + max[1]),
                            0.5 * (min[2] + max[2]),
                        ]
                    });
                    let applied = self.apply_live_prop_attachment(
                        ped,
                        existing.object_handle,
                        existing.bone_id,
                        offset_local,
                        rotation_local_euler_deg,
                        pivot_offset_local,
                    );
                    if let Some(live) = self
                        .attached_live_props
                        .get_mut(&(actor, scene, prop_model_hash))
                    {
                        live.offset_local = offset_local;
                        live.rotation_local_euler_deg = rotation_local_euler_deg;
                        live.attached_socket_bone_id = applied.attached_socket_bone_id;
                    }
                    self.record_native_trace(
                        "PROP_REATTACH",
                        format!(
                            "ped={ped} obj={} sock_bone={} bone_idx={} off=[{:.3},{:.3},{:.3}] rot=[{:.1},{:.1},{:.1}]",
                            existing.object_handle,
                            applied.attached_socket_bone_id,
                            applied.bone_index,
                            applied.engine_offset[0],
                            applied.engine_offset[1],
                            applied.engine_offset[2],
                            applied.engine_rot_deg[0],
                            applied.engine_rot_deg[1],
                            applied.engine_rot_deg[2]
                        ),
                        true,
                    );
                }
                return;
            }
            self.attached_live_props
                .remove(&(actor, scene, prop_model_hash));
        }
        if self.pending_prop_attaches.iter().any(|p| {
            p.actor == actor && p.scene == scene && p.prop_model_hash == prop_model_hash
        }) {
            return;
        }
        let Some((model_joaat, label)) = self.resolve_prop_model_joaat(prop_model_hash) else {
            self.record_native_trace(
                "PROP_ATTACH",
                format!("ped={ped} unregistered prop_hash=0x{prop_model_hash:016X}"),
                false,
            );
            return;
        };
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::arg_bool;

        // If `IS_MODEL_VALID` explicitly reports invalid (`0`), avoid spinning the streaming queue.
        if self
            .call_native_readonly(rdr2_natives::IS_MODEL_VALID, &[u64::from(model_joaat)])
            .is_some_and(|r| (r[0] & 1) == 0)
        {
            self.record_native_trace(
                "PROP_ATTACH",
                format!("ped={ped} invalid prop model `{label}` (0x{model_joaat:08X})"),
                false,
            );
            return;
        }
        let _ = self.call_native_readonly(
            rdr2_natives::REQUEST_MODEL,
            &[u64::from(model_joaat), arg_bool(false)],
        );
        if self
            .try_spawn_and_attach_live_prop(
                actor,
                scene,
                prop_model_hash,
                model_joaat,
                bone_id,
                offset_local,
                rotation_local_euler_deg,
            )
            .is_none()
        {
            self.pending_prop_attaches.retain(|p| {
                !(p.actor == actor && p.scene == scene && p.prop_model_hash == prop_model_hash)
            });
            if self.pending_prop_attaches.len() < 16 {
                self.pending_prop_attaches.push(PendingPropAttach {
                    actor,
                    scene,
                    prop_model_hash,
                    model_joaat,
                    bone_id,
                    offset_local,
                    rotation_local_euler_deg,
                    retries: 160,
                });
            }
        }
    }

    fn detach_prop(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
    ) {
        self.inner.detach_prop(actor, scene, prop_model_hash);
        self.pending_prop_attaches.retain(|p| {
            !(p.actor == actor && p.scene == scene && p.prop_model_hash == prop_model_hash)
        });
        if let Some(live) = self
            .attached_live_props
            .remove(&(actor, scene, prop_model_hash))
        {
            self.cleanup_live_prop_handle(live.object_handle);
            self.record_native_trace(
                "PROP_DETACH",
                format!(
                    "ped={} obj={} model=0x{:08X} sock_bone={}",
                    Self::resolve_entity_id(actor),
                    live.object_handle,
                    live.model_joaat,
                    live.attached_socket_bone_id
                ),
                true,
            );
        }
    }

    fn trigger_witness_alert(
        &mut self,
        witness: EntityHandle,
        subject: EntityHandle,
        tag: InternedId,
    ) {
        self.inner.trigger_witness_alert(witness, subject, tag);
    }

    fn trigger_audio_cue(&mut self, actor: EntityHandle, cue: InternedId, volume: f32) {
        self.inner.trigger_audio_cue(actor, cue, volume);
    }

    fn swap_variation(&mut self, actor: EntityHandle, slot: u16, drawable: i32, texture: i32) {
        self.inner.swap_variation(actor, slot, drawable, texture);
    }

    fn set_garment_state(
        &mut self,
        actor: EntityHandle,
        slot: u8,
        state: u8,
        drawable: i32,
        texture: i32,
        thickness_mm: f32,
    ) -> OpOutcome {
        // Recorded for offline inspection only. No RDR2 native takes a Backlot garment state,
        // so nothing reaches the game; clothing changes go through `apply_garment_action`.
        let _ = self
            .inner
            .set_garment_state(actor, slot, state, drawable, texture, thickness_mm);
        OpOutcome::Unsupported
    }

    fn apply_garment_action(
        &mut self,
        actor: EntityHandle,
        slot_id: u8,
        state_id: u8,
        action: GarmentActionKind,
        thickness_mm: f32,
    ) -> OpOutcome {
        let _ = self
            .inner
            .apply_garment_action(actor, slot_id, state_id, action, thickness_mm);
        let ped = Self::resolve_entity_id(actor);
        if ped != 0 {
            match action {
                GarmentActionKind::ExpressionSquash {
                    expression_id,
                    value,
                } => {
                    if value.is_finite() && value.abs() >= 1e-4 {
                        self.garment_expression_squashes
                            .insert((ped, expression_id), value.clamp(-2.0, 2.0));
                    } else {
                        self.garment_expression_squashes
                            .remove(&(ped, expression_id));
                    }
                }
                GarmentActionKind::SubMeshMask { hide_chunk_bits } => {
                    if hide_chunk_bits == 0 {
                        self.garment_submesh_masks.remove(&(ped, slot_id));
                    } else {
                        self.garment_submesh_masks.insert((ped, slot_id), hide_chunk_bits);
                    }
                }
                _ => {}
            }
        }
        if self.mode == LiveBackendMode::StubFallback {
            return OpOutcome::Unsupported;
        }
        if ped == 0 {
            return if self.natives_reach_game() {
                OpOutcome::Failed
            } else {
                OpOutcome::Unsupported
            };
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        // `slot_id` is a canonical `GarmentSlotId`. A slot RDR2 has no category for (or an id
        // outside the enum) owns nothing: the action is reported as unsupported and no native
        // is issued, so it can never land on another slot's garments.
        let slot_cats: &[u32] = backlot_bridge::GarmentSlotId::from_u8(slot_id)
            .map_or(&[], rdr2_natives::rdr2_garment_slot_categories);
        let mut unsupported_slot = false;
        let mut needs_flush = false;
        // A native the action needed did not go through (refused by the gate, unresolved, or
        // faulted): the action is reported as failed rather than applied.
        let mut native_refused = false;
        // Stored above but read by no hook or draw filter yet: nothing changes in the game.
        let mut stored_only = false;
        match action {
            GarmentActionKind::RemoveCategory { category_hash, .. } => {
                if category_hash != 0 {
                    let ok = self
                        .call_native_readonly(
                            rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
                            &[
                                arg_i32(ped),
                                u64::from(category_hash),
                                arg_i32(0),
                                arg_bool(true),
                            ],
                        )
                        .is_some();
                    needs_flush = ok;
                    native_refused |= !ok;
                } else if slot_cats.is_empty() {
                    unsupported_slot = true;
                } else {
                    for &cat in slot_cats {
                        if self
                            .call_native_readonly(
                                rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
                                &[arg_i32(ped), u64::from(cat), arg_i32(0), arg_bool(true)],
                            )
                            .is_some()
                        {
                            needs_flush = true;
                        } else {
                            native_refused = true;
                        }
                    }
                }
            }
            GarmentActionKind::WearableState { state_hash } => {
                if state_hash != 0 && slot_cats.is_empty() {
                    unsupported_slot = true;
                } else if state_hash != 0 {
                    let comps = self.snapshot_ped_shop_components(ped);
                    let mut matched_any = false;
                    for comp in &comps {
                        if !slot_cats.contains(&comp.category_hash) {
                            continue;
                        }
                        if self
                            .call_native_readonly(
                                rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE,
                                &[
                                    arg_i32(ped),
                                    u64::from(comp.component_hash),
                                    u64::from(state_hash),
                                    arg_bool(true),
                                    arg_bool(false),
                                    arg_bool(false),
                                ],
                            )
                            .is_some()
                        {
                            matched_any = true;
                        } else {
                            native_refused = true;
                        }
                    }
                    needs_flush = matched_any;
                }
            }
            GarmentActionKind::ComponentSwap { item_hash, .. } => {
                if item_hash != 0 {
                    let ok = self
                        .call_native_readonly(
                            rdr2_natives::APPLY_SHOP_ITEM_TO_PED,
                            &[
                                arg_i32(ped),
                                u64::from(item_hash),
                                arg_bool(true),
                                arg_bool(false),
                                arg_bool(true),
                            ],
                        )
                        .is_some();
                    needs_flush = ok;
                    native_refused |= !ok;
                }
            }
            GarmentActionKind::ExpressionSquash { .. } | GarmentActionKind::SubMeshMask { .. } => {
                // Meant for the pre-expression `crFrame` hook / VS2 `grmModel` draw filter.
                // Neither reads the stored value yet, so the action is reported unsupported.
                stored_only = true;
            }
        }

        if unsupported_slot {
            self.record_native_trace(
                "APPLY_GARMENT_ACTION",
                format!("ped={ped} slot={slot_id} state={state_id} unsupported_slot=true"),
                false,
            );
            return OpOutcome::Unsupported;
        }
        let flushed = if needs_flush {
            self.flush_ped_variation(ped)
        } else {
            true
        };
        self.record_native_trace(
            "APPLY_GARMENT_ACTION",
            format!("ped={ped} slot={slot_id} state={state_id} flushed={flushed}"),
            flushed,
        );
        if stored_only || !self.natives_reach_game() {
            OpOutcome::Unsupported
        } else if native_refused || !flushed {
            OpOutcome::Failed
        } else {
            OpOutcome::Applied
        }
    }

    fn reset_actor_cloth(&mut self, actor: EntityHandle) {
        self.inner.reset_actor_cloth(actor);
        if self.mode == LiveBackendMode::StubFallback {
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped == 0 {
            return;
        }
        // Flushing ped variation cleanly re-initializes RAGE character cloth / coat skirts
        // without stripping or disturbing equipped component layering.
        let ok = self.flush_ped_variation(ped);
        self.record_native_trace("RESET_ACTOR_CLOTH", format!("ped={ped} ok={ok}"), ok);
    }

    fn set_ped_ik_control(
        &mut self,
        actor: EntityHandle,
        disable_leg_ik: bool,
        disable_torso_ik: bool,
        disable_head_ik: bool,
    ) {
        self.inner
            .set_ped_ik_control(actor, disable_leg_ik, disable_torso_ik, disable_head_ik);
        if self.mode == LiveBackendMode::StubFallback {
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped == 0 {
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        // Call instruction-verified RDR2 `CBaseIkManager::SetDisabled` natives directly (Spike 0.1).
        let _ = self.call_native_readonly(
            rdr2_natives::SET_PED_CAN_LEG_IK,
            &[arg_i32(ped), arg_bool(!disable_leg_ik)],
        );
        let _ = self.call_native_readonly(
            rdr2_natives::SET_PED_CAN_TORSO_IK,
            &[arg_i32(ped), arg_bool(!disable_torso_ik)],
        );
        let _ = self.call_native_readonly(
            rdr2_natives::SET_PED_CAN_TORSO_REACT_IK,
            &[arg_i32(ped), arg_bool(!disable_torso_ik)],
        );
        let _ = self.call_native_readonly(
            rdr2_natives::SET_PED_CAN_HEAD_IK,
            &[arg_i32(ped), arg_bool(!disable_head_ik)],
        );

        // Strictly config-driven optional flag IDs: never guess an unverified reset flag index.
        let pairs = [
            (disable_leg_ik, self.ped_ik_reset_flags.disable_leg_ik_flag),
            (
                disable_torso_ik,
                self.ped_ik_reset_flags.disable_torso_ik_flag,
            ),
            (
                disable_head_ik,
                self.ped_ik_reset_flags.disable_head_ik_flag,
            ),
        ];
        for (enabled, flag_opt) in pairs {
            if enabled {
                if let Some(flag_id) = flag_opt {
                    let _ = self.call_native_readonly(
                        rdr2_natives::SET_PED_RESET_FLAG,
                        &[arg_i32(ped), arg_i32(flag_id), arg_bool(true)],
                    );
                }
            }
        }
    }

    fn inject_cloth_colliders(
        &mut self,
        target_actor: EntityHandle,
        source_actor: EntityHandle,
        capsules: &[ClothColliderCapsule],
    ) {
        self.inner
            .inject_cloth_colliders(target_actor, source_actor, capsules);
    }

    fn set_euphoria_velocity_handoff(
        &mut self,
        actor: EntityHandle,
        stiffness: f32,
        bone_velocities: &[(u16, [f32; 3], [f32; 3])],
    ) {
        self.inner
            .set_euphoria_velocity_handoff(actor, stiffness, bone_velocities);
    }

    fn set_wearable_prop(
        &mut self,
        actor: EntityHandle,
        wearable: WearableFlags,
        equipped: bool,
        prop_hash: InternedId,
    ) {
        self.inner
            .set_wearable_prop(actor, wearable, equipped, prop_hash);
    }

    fn set_lethal_interception(
        &mut self,
        actor: EntityHandle,
        enabled: bool,
        floor_health_norm: f32,
    ) {
        self.inner
            .set_lethal_interception(actor, enabled, floor_health_norm);
    }

    fn set_bidirectional_pacify(
        &mut self,
        a: EntityHandle,
        b: EntityHandle,
        pacified: bool,
        clear_combat: bool,
    ) {
        self.inner
            .set_bidirectional_pacify(a, b, pacified, clear_combat);
    }

    fn set_cinematic_camera(&mut self, params: CinematicCameraParams) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_cinematic_camera(params);
            return;
        }
        if self.freecam_handle != 0 {
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32};

        let eye = [
            params.focus_world[0] + params.desired_offset[0],
            params.focus_world[1] + params.desired_offset[1],
            params.focus_world[2] + params.desired_offset[2],
        ];
        let mut cam = self
            .active_cam_handles
            .get(&params.scene)
            .copied()
            .unwrap_or(0);
        if cam == 0 {
            let name_ptr = self.push_cstr_ptr("DEFAULT_SCRIPTED_CAMERA");
            if let Some(res) = self.call_native_readonly(
                rdr2_natives::CREATE_CAM_WITH_PARAMS,
                &[
                    name_ptr,
                    arg_f32(eye[0]),
                    arg_f32(eye[1]),
                    arg_f32(eye[2]),
                    0,
                    0,
                    0,
                    arg_f32(params.fov_deg.clamp(10.0, 140.0)),
                    arg_bool(true),
                    arg_i32(2),
                ],
            ) {
                cam = res[0] as i32;
                if cam != 0 {
                    self.active_cam_handles.insert(params.scene, cam);
                }
            }
        }
        if cam != 0 {
            let cam_arg = arg_i32(cam);
            let _ = self.call_native_readonly(
                rdr2_natives::SET_CAM_COORD,
                &[cam_arg, arg_f32(eye[0]), arg_f32(eye[1]), arg_f32(eye[2])],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::SET_CAM_FOV,
                &[cam_arg, arg_f32(params.fov_deg.clamp(10.0, 140.0))],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::POINT_CAM_AT_COORD,
                &[
                    cam_arg,
                    arg_f32(params.focus_world[0]),
                    arg_f32(params.focus_world[1]),
                    arg_f32(params.focus_world[2]),
                ],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::SET_CAM_ACTIVE,
                &[cam_arg, arg_bool(true)],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::RENDER_SCRIPT_CAMS,
                &[
                    arg_bool(true),
                    arg_bool(params.blend_sec > 0.0),
                    arg_i32((params.blend_sec.max(0.0) * 1000.0) as i32),
                    arg_bool(true),
                    arg_bool(false),
                    0,
                ],
            );
        }
    }

    fn clear_cinematic_camera(&mut self, scene: SceneInstanceId, blend_out_sec: f32) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.clear_cinematic_camera(scene, blend_out_sec);
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        if let Some(cam) = self.active_cam_handles.remove(&scene) {
            let _ = self.call_native_readonly(
                rdr2_natives::RENDER_SCRIPT_CAMS,
                &[
                    arg_bool(false),
                    arg_bool(blend_out_sec > 0.0),
                    arg_i32((blend_out_sec.max(0.0) * 1000.0) as i32),
                    arg_bool(true),
                    arg_bool(false),
                    0,
                ],
            );
            if cam != 0 {
                let _ = self.call_native_readonly(
                    rdr2_natives::SET_CAM_ACTIVE,
                    &[arg_i32(cam), arg_bool(false)],
                );
                let _ = self.call_native_readonly(
                    rdr2_natives::DESTROY_CAM,
                    &[arg_i32(cam), arg_bool(false)],
                );
            }
        }
    }

    fn set_first_person_head_visibility(
        &mut self,
        actor: EntityHandle,
        visible: bool,
        near_clip_m: f32,
    ) {
        self.inner
            .set_first_person_head_visibility(actor, visible, near_clip_m);
    }

    fn inject_game_event(
        &mut self,
        event_hash: u32,
        source_actor: Option<EntityHandle>,
        target_actor: Option<EntityHandle>,
        world_pos: [f32; 3],
        radius_m: f32,
    ) {
        self.inner
            .inject_game_event(event_hash, source_actor, target_actor, world_pos, radius_m);
    }

    fn set_actor_root_transform(
        &mut self,
        actor: EntityHandle,
        position: [f32; 3],
        rotation: [f32; 4],
        no_offset: bool,
    ) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner
                .set_actor_root_transform(actor, position, rotation, no_offset);
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped != 0 {
            use crate::rdr2_natives;
            use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32};
            self.scene_hold_note_scene_moved(ped);
            let tf = TransformPod { position, rotation };
            let (yaw_z, _, _) = tf.rotation_quat().to_euler(glam::EulerRot::ZXY);
            let heading_deg = backlot_heading_rad_to_rage_deg(yaw_z);
            let pelvis_m = self
                .live_skeleton_cache
                .get(&ped)
                .map(|c| (f32::from(c.rest_metrics.pelvis_height_mm) / 1000.0).clamp(0.40, 1.20))
                .unwrap_or(0.98);
            let ground_offset_m = self
                .last_ground_offset_m
                .get(&ped)
                .copied()
                .map(|h| h.clamp((pelvis_m - 0.12).max(0.40), (pelvis_m + 0.12).min(1.15)))
                .unwrap_or(pelvis_m);
            let rage_pos = ground_root_to_rage_entity_coords(position, ground_offset_m);
            let _ = self.call_native_readonly(
                rdr2_natives::SET_ENTITY_COORDS_NO_OFFSET,
                &[
                    arg_i32(ped),
                    arg_f32(rage_pos[0]),
                    arg_f32(rage_pos[1]),
                    arg_f32(rage_pos[2]),
                    arg_bool(false),
                    arg_bool(false),
                    arg_bool(false),
                ],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::SET_ENTITY_HEADING,
                &[arg_i32(ped), arg_f32(heading_deg)],
            );
        }
    }

    fn suppress_game_controls(&mut self, all: bool, action_hashes: &[u32]) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.suppress_game_controls(all, action_hashes);
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        if all {
            let _ = self.call_native_readonly(
                rdr2_natives::DISABLE_ALL_CONTROL_ACTIONS,
                &[arg_i32(0)],
            );
        } else {
            for &hash in action_hashes {
                let _ = self.call_native_readonly(
                    rdr2_natives::DISABLE_CONTROL_ACTION,
                    &[arg_i32(0), u64::from(hash), arg_bool(true)],
                );
            }
        }
    }

    fn sync_native_prompt(
        &mut self,
        prompt_id: u64,
        control_action_hash: u32,
        label: &str,
        mode: u8,
        hold_ms: u32,
        target_entity: Option<EntityHandle>,
        group_id: u64,
        tab_index: u8,
        visible: bool,
        enabled: bool,
    ) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.sync_native_prompt(
                prompt_id,
                control_action_hash,
                label,
                mode,
                hold_ms,
                target_entity,
                group_id,
                tab_index,
                visible,
                enabled,
            );
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        let mut handle = self.registered_prompts.get(&prompt_id).copied().unwrap_or(0);
        if handle == 0 {
            if let Some(res) = self.call_native_readonly(rdr2_natives::UI_PROMPT_REGISTER_BEGIN, &[])
            {
                handle = res[0] as i32;
            }
            if handle != 0 {
                let h = arg_i32(handle);
                let _ = self.call_native_readonly(
                    rdr2_natives::UI_PROMPT_SET_CONTROL_ACTION,
                    &[h, u64::from(control_action_hash)],
                );
                let fmt_ptr = self.push_cstr_ptr("%s");
                let text_ptr = self.push_cstr_ptr(label);
                let var_str = self
                    .call_native_readonly(rdr2_natives::VAR_STRING, &[10, fmt_ptr, text_ptr])
                    .map(|r| r[0])
                    .unwrap_or(text_ptr);
                let _ = self.call_native_readonly(rdr2_natives::UI_PROMPT_SET_TEXT, &[h, var_str]);
                if mode == 0 {
                    let _ = self.call_native_readonly(
                        rdr2_natives::UI_PROMPT_SET_STANDARD_MODE,
                        &[h, arg_bool(false)],
                    );
                } else {
                    let _ = self.call_native_readonly(
                        rdr2_natives::UI_PROMPT_SET_HOLD_MODE,
                        &[h, u64::from(hold_ms.max(250))],
                    );
                }
                if group_id != 0 {
                    let _ = self.call_native_readonly(
                        rdr2_natives::UI_PROMPT_SET_GROUP,
                        &[h, arg_i32(group_id as i32), arg_i32(i32::from(tab_index))],
                    );
                }
                let _ = self.call_native_readonly(rdr2_natives::UI_PROMPT_REGISTER_END, &[h]);
                self.registered_prompts.insert(prompt_id, handle);
            }
        }
        self.prompt_modes.insert(prompt_id, mode);
        if handle != 0 {
            let h = arg_i32(handle);
            let _ = self.call_native_readonly(
                rdr2_natives::UI_PROMPT_SET_VISIBLE,
                &[h, arg_bool(visible)],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::UI_PROMPT_SET_ENABLED,
                &[h, arg_bool(enabled)],
            );
        }
    }

    fn remove_native_prompt(&mut self, prompt_id: u64) {
        self.prompt_modes.remove(&prompt_id);
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.remove_native_prompt(prompt_id);
            return;
        }
        if let Some(handle) = self.registered_prompts.remove(&prompt_id) {
            if handle != 0 {
                let _ = self.call_native_readonly(
                    crate::rdr2_natives::UI_PROMPT_DELETE,
                    &[crate::scripthook_rdr2::arg_i32(handle)],
                );
            }
        }
    }

    fn raycast_surface(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        ignore: &[EntityHandle],
    ) -> Option<SurfaceHit> {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.raycast_surface(origin, dir, max_dist, ignore);
        }
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if !len.is_finite() || len <= 1e-6 {
            return None;
        }
        let d = [dir[0] / len, dir[1] / len, dir[2] / len];
        let dist = max_dist.max(0.01);
        let end = [
            origin[0] + d[0] * dist,
            origin[1] + d[1] * dist,
            origin[2] + d[2] * dist,
        ];
        let ignore_ent = ignore.first().copied().map(Self::resolve_entity_id).unwrap_or(0);
        let handle = self.start_surface_ray(origin, end, ignore_ent)?;
        if handle == 0 {
            return None;
        }
        self.finish_surface_ray(handle, origin, Some([0.0, 0.0, 1.0]))
    }

    fn observe_capture_pose(&self, query: &PoseQuery) -> Option<ObservedPose> {
        self.read_capture_pose(query)
    }

    fn observe_capture_rig(&self, query: &PoseQuery, bindings: &mut RigBindings) -> Option<RigSample> {
        self.read_capture_rig(query, bindings)
    }

    fn capture_fault_counters(&self) -> Option<ProbeCounters> {
        (self.mode != LiveBackendMode::StubFallback).then(|| ProbeCounters {
            native_failures: self.native_failures,
            hook_errors: cr_skeleton_hook_stats().seh_faults,
            caught_seh: seh::caught_fault_count(),
        })
    }

    fn observe_fixed_box(&self, raw: u32) -> Option<ObservedBox> {
        self.read_fixed_box(raw)
    }

    fn probe_world_batch(&self, requests: &[WorldProbeRequest]) -> Vec<Option<WorldProbeHit>> {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.probe_world_batch(requests);
        }
        let mut results = vec![None; requests.len()];
        self.probe_world_batch_into(requests, &mut results, &mut WorldProbeCounts::default());
        results
    }

    fn probe_world_batch_into(
        &self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
        counts: &mut WorldProbeCounts,
    ) {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.probe_world_batch_into(requests, results, counts);
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32, decode_vec3};

        // This existing budget resets for each batch, including follow-up top probes.
        const MAX_NATIVE_PROBES_PER_BATCH: usize = 16;

        let run_sync_los_ray = |start: [f32; 3], end: [f32; 3], flags: i32, ignore_ent: i32| -> i32 {
            self.call_native_readonly(
                rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
                &[
                    arg_f32(start[0]),
                    arg_f32(start[1]),
                    arg_f32(start[2]),
                    arg_f32(end[0]),
                    arg_f32(end[1]),
                    arg_f32(end[2]),
                    arg_i32(flags),
                    arg_i32(ignore_ent),
                    arg_i32(7),
                ],
            )
            .map(|r| r[0] as i32)
            .unwrap_or(0)
        };

        type ShapeTestSample = (i32, i32, [f32; 3], [f32; 3], i32);
        let poll_shape_test = |sh_handle: i32| -> Option<ShapeTestSample> {
            if sh_handle == 0 {
                return None;
            }
            let mut hit_slot: u64 = 0;
            let mut end_coords = ScrVector3::default();
            let mut surface_normal = ScrVector3::default();
            let mut entity_hit_slot: u64 = 0;
            let ret = self.call_native_readonly(
                rdr2_natives::GET_SHAPE_TEST_RESULT,
                &[
                    arg_i32(sh_handle),
                    (&raw mut hit_slot) as usize as u64,
                    (&raw mut end_coords) as usize as u64,
                    (&raw mut surface_normal) as usize as u64,
                    (&raw mut entity_hit_slot) as usize as u64,
                ],
            )?;
            Some((
                ret[0] as i32,
                hit_slot as i32,
                [end_coords.x, end_coords.y, end_coords.z],
                [surface_normal.x, surface_normal.y, surface_normal.z],
                entity_hit_slot as i32,
            ))
        };

        let mut executed_probes = 0usize;
        results.fill(None);
        counts.skipped += requests.len().saturating_sub(results.len());
        for (req, slot) in requests.iter().zip(results) {
            if executed_probes >= MAX_NATIVE_PROBES_PER_BATCH {
                counts.skipped += 1;
                continue;
            }
            if !req.start.iter().all(|v| v.is_finite()) || !req.end.iter().all(|v| v.is_finite()) {
                counts.failed += 1;
                continue;
            }
            let seg_dx = req.end[0] - req.start[0];
            let seg_dy = req.end[1] - req.start[1];
            let seg_dz = req.end[2] - req.start[2];
            let seg_len = (seg_dx * seg_dx + seg_dy * seg_dy + seg_dz * seg_dz).sqrt();
            if !seg_len.is_finite() || seg_len <= 1e-6 {
                counts.failed += 1;
                continue;
            }

            executed_probes += 1;
            let raw_mask = req.mask.bits() & 0x7FFF_FFFF;
            let flags = if raw_mask == 0 {
                WorldProbeMask::GROUND_DEFAULT.bits() as i32
            } else {
                raw_mask as i32
            };
            let ignore_ent = req
                .ignore
                .first()
                .copied()
                .map(Self::resolve_entity_id)
                .unwrap_or(0);

            let sh_handle = match req.shape {
                WorldProbeShape::Ray => run_sync_los_ray(req.start, req.end, flags, ignore_ent),
                WorldProbeShape::SweptSphere { radius_m } => {
                    if !radius_m.is_finite() || radius_m <= 0.0 {
                        counts.failed += 1;
                        continue;
                    }
                    self.call_native_readonly(
                        rdr2_natives::START_SHAPE_TEST_SWEPT_SPHERE,
                        &[
                            arg_f32(req.start[0]),
                            arg_f32(req.start[1]),
                            arg_f32(req.start[2]),
                            arg_f32(req.end[0]),
                            arg_f32(req.end[1]),
                            arg_f32(req.end[2]),
                            arg_f32(radius_m),
                            arg_i32(flags),
                            arg_i32(ignore_ent),
                            arg_i32(7),
                        ],
                    )
                    .map(|r| r[0] as i32)
                    .unwrap_or(0)
                }
            };

            let Some((mut status, mut hit, mut hit_pos, mut raw_n, mut entity_hit)) =
                poll_shape_test(sh_handle)
            else {
                // Only look up provider support on the failure path. A denied
                // or faulted call to an available handler is still a failure.
                let start = match req.shape {
                    WorldProbeShape::Ray => rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
                    WorldProbeShape::SweptSphere { .. } => rdr2_natives::START_SHAPE_TEST_SWEPT_SPHERE,
                };
                if self.native_resolvable(start) && self.native_resolvable(rdr2_natives::GET_SHAPE_TEST_RESULT) {
                    counts.failed += 1;
                } else {
                    counts.unsupported += 1;
                }
                continue;
            };

            let mut degraded = false;
            // RAGE's async `START_SHAPE_TEST_SWEPT_SPHERE` often returns `status == 1` (pending)
            // on the issuing tick; fall back to a synchronous LOS ray so world queries never
            // silently drop surface/terrain hits.
            if status == 1 && matches!(req.shape, WorldProbeShape::SweptSphere { .. }) {
                degraded = true;
                if let Some((s2, h2, p2, n2, e2)) =
                    poll_shape_test(run_sync_los_ray(req.start, req.end, flags, ignore_ent))
                {
                    status = s2;
                    hit = h2;
                    hit_pos = p2;
                    raw_n = n2;
                    entity_hit = e2;
                }
            }

            if status != 2 {
                counts.failed += 1;
                continue;
            }
            if hit == 0 {
                if degraded {
                    counts.degraded += 1;
                } else {
                    counts.misses += 1;
                }
                continue;
            }

            // Multi-actor ignore continuation: RAGE shape tests accept only 1 ignore entity ID,
            // so if a ray clips a secondary ignored partner, advance past them by 5 cm and re-cast.
            if entity_hit != 0
                && req
                    .ignore
                    .iter()
                    .any(|&h| Self::resolve_entity_id(h) == entity_hit)
            {
                // The continuation skips a segment and can narrow a sweep to a ray.
                degraded = true;
                let inv_len = 1.0 / seg_len;
                let dir = [seg_dx * inv_len, seg_dy * inv_len, seg_dz * inv_len];
                let adv = [
                    hit_pos[0] + dir[0] * 0.05,
                    hit_pos[1] + dir[1] * 0.05,
                    hit_pos[2] + dir[2] * 0.05,
                ];
                let rem_dot = (req.end[0] - adv[0]) * dir[0]
                    + (req.end[1] - adv[1]) * dir[1]
                    + (req.end[2] - adv[2]) * dir[2];
                if rem_dot > 0.02 {
                    if let Some((s2, h2, p2, n2, e2)) =
                        poll_shape_test(run_sync_los_ray(adv, req.end, flags, entity_hit))
                    {
                        status = s2;
                        hit = h2;
                        hit_pos = p2;
                        raw_n = n2;
                        entity_hit = e2;
                    }
                }
                if status == 2 && hit == 0 {
                    counts.degraded += 1;
                    continue;
                }
                if status != 2
                    || (entity_hit != 0
                        && req
                            .ignore
                            .iter()
                            .any(|&h| Self::resolve_entity_id(h) == entity_hit))
                {
                    counts.failed += 1;
                    continue;
                }
            }
            if !hit_pos.iter().all(|v| v.is_finite()) || !raw_n.iter().all(|v| v.is_finite()) {
                counts.failed += 1;
                continue;
            }
            let n_len = (raw_n[0] * raw_n[0] + raw_n[1] * raw_n[1] + raw_n[2] * raw_n[2]).sqrt();
            let normal = if n_len.is_finite() && n_len > 1e-5 {
                [raw_n[0] / n_len, raw_n[1] / n_len, raw_n[2] / n_len]
            } else {
                degraded = true;
                [0.0, 0.0, 1.0]
            };
            let dx = hit_pos[0] - req.start[0];
            let dy = hit_pos[1] - req.start[1];
            let dz = hit_pos[2] - req.start[2];
            let hit_dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if !hit_dist.is_finite() {
                counts.failed += 1;
                continue;
            }

            let (hit_entity, entity_kind, entity_transform) = if entity_hit == 0 {
                (None, ProbeEntityKind::StaticWorld, None)
            } else {
                let ent_arg = arg_i32(entity_hit);
                let kind = if self
                    .call_native_readonly(rdr2_natives::IS_ENTITY_A_PED, &[ent_arg])
                    .is_some_and(|r| (r[0] & 1) != 0)
                {
                    ProbeEntityKind::Ped
                } else if self
                    .call_native_readonly(rdr2_natives::IS_ENTITY_A_VEHICLE, &[ent_arg])
                    .is_some_and(|r| (r[0] & 1) != 0)
                {
                    ProbeEntityKind::Vehicle
                } else if self
                    .call_native_readonly(rdr2_natives::IS_ENTITY_AN_OBJECT, &[ent_arg])
                    .is_some_and(|r| (r[0] & 1) != 0)
                {
                    ProbeEntityKind::Object
                } else {
                    ProbeEntityKind::Unknown
                };

                let tf = self
                    .call_native_readonly(
                        rdr2_natives::GET_ENTITY_COORDS,
                        &[ent_arg, arg_bool(false), arg_bool(false)],
                    )
                    .map(decode_vec3)
                    .filter(|p| p.iter().all(|v| v.is_finite()))
                    .map(|pos| {
                        let rot_deg = self
                            .call_native_readonly(
                                rdr2_natives::GET_ENTITY_ROTATION,
                                &[ent_arg, arg_i32(2)],
                            )
                            .map(decode_vec3)
                            .filter(|r| r.iter().all(|v| v.is_finite()))
                            .unwrap_or([0.0, 0.0, 0.0]);
                        let pitch = rot_deg[0].to_radians();
                        let roll = rot_deg[1].to_radians();
                        let yaw = rot_deg[2].to_radians();
                        let q = (glam::Quat::from_rotation_z(yaw)
                            * glam::Quat::from_rotation_x(pitch)
                            * glam::Quat::from_rotation_y(roll))
                        .normalize();
                        TransformPod::from_glam(glam::Vec3::from_array(pos), q)
                    });
                (Some(EntityHandle::new(entity_hit as u32, 1)), kind, tf)
            };

            if degraded {
                counts.degraded += 1;
            } else {
                counts.hits += 1;
            }
            *slot = Some(WorldProbeHit {
                position: hit_pos,
                normal,
                distance: hit_dist,
                hit_entity,
                entity_kind,
                entity_transform,
                material_hash: 0,
            });
        }
    }

    fn stream_resource_status(
        &self,
        kind: StreamResourceKind,
        hash: u64,
    ) -> StreamResourceStatus {
        match kind {
            StreamResourceKind::AnimDict => self.anim_dict_status(hash),
            StreamResourceKind::Model => {
                if self.mode == LiveBackendMode::StubFallback {
                    return self.inner.stream_resource_status(kind, hash);
                }
                if self
                    .call_native_readonly(crate::rdr2_natives::HAS_MODEL_LOADED, &[hash])
                    .is_some_and(|r| (r[0] & 1) != 0)
                {
                    StreamResourceStatus::Loaded
                } else {
                    self.stream_ledger.status(kind, hash)
                }
            }
            StreamResourceKind::PtfxAsset => {
                if self.mode == LiveBackendMode::StubFallback {
                    return self.inner.stream_resource_status(kind, hash);
                }
                if let Some(name) = self.stream_ledger.name(kind, hash) {
                    if name.len() < 255 {
                        let mut buf = [0u8; 256];
                        buf[..name.len()].copy_from_slice(name.as_bytes());
                        buf[name.len()] = 0;
                        if self
                            .call_native_readonly(
                                crate::rdr2_natives::HAS_NAMED_PTFX_ASSET_LOADED,
                                &[buf.as_ptr() as usize as u64],
                            )
                            .is_some_and(|r| (r[0] & 1) != 0)
                        {
                            return StreamResourceStatus::Loaded;
                        }
                    }
                }
                self.stream_ledger.status(kind, hash)
            }
        }
    }

    fn actor_owner_matches(&self, actor: EntityHandle, owner: u64) -> Option<bool> {
        let ped = Self::resolve_entity_id(actor);
        if self.retired_peds.contains(&ped) {
            return Some(false);
        }
        if self.model_unavailable(ped) {
            return None;
        }
        let exists = self.call_native_readonly(rdr2_natives::DOES_ENTITY_EXIST,
            &[scripthook_rdr2::arg_i32(ped)])?;
        if exists[0] & 1 == 0 {
            return Some(false);
        }
        self.live_owner(ped).map(|now| now == owner)
    }

    fn resolve_actor_native_binding(&self, actor: EntityHandle) -> Option<(u64, u64)> {
        let ped_id = i32::try_from(actor.raw).ok()?;
        let cached = self.live_skeleton_cache.get(&ped_id)?;
        (cached.entity_ptr != 0).then_some((cached.entity_ptr, cached.skeleton_sig_hash))
    }

    fn register_anim_names(
        &mut self,
        dict_names: &[(AnimDictHash, String)],
        clip_names: &[(AnimClipHash, String)],
    ) {
        for (h, name) in dict_names {
            self.anim_dicts_by_hash.insert(*h, name.clone());
            self.stream_ledger
                .register_name(StreamResourceKind::AnimDict, *h, name.clone());
        }
        for (h, name) in clip_names {
            self.clip_names_by_hash.insert(*h, name.clone());
        }
        self.inner.register_anim_names(dict_names, clip_names);
    }

    fn register_prop_names(&mut self, prop_names: &[(InternedId, String)]) {
        for (h, name) in prop_names {
            self.register_prop_model(*h, name.clone());
        }
        self.inner.register_prop_names(prop_names);
    }

    fn request_stream_asset(&mut self, kind: StreamResourceKind, hash: u64, name: Option<&str>) {
        if kind == StreamResourceKind::AnimDict {
            if let Some(n) = name {
                self.anim_dicts_by_hash.insert(hash, n.to_string());
            }
            self.request_anim_dict(hash);
            return;
        }
        if !self.stream_ledger.request(kind, hash, name, 0) {
            return;
        }
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.request_stream_asset(kind, hash, name);
        } else {
            match kind {
                StreamResourceKind::Model => {
                    let _ = self.call_native_readonly(
                        crate::rdr2_natives::REQUEST_MODEL,
                        &[hash, crate::scripthook_rdr2::arg_bool(false)],
                    );
                }
                StreamResourceKind::PtfxAsset => {
                    if let Some(n) = self.stream_ledger.name(kind, hash) {
                        let ptr = self.string_arena.push_cstr(n) as usize as u64;
                        let _ = self.call_native_readonly(
                            crate::rdr2_natives::REQUEST_NAMED_PTFX_ASSET,
                            &[ptr],
                        );
                    }
                }
                StreamResourceKind::AnimDict => {}
            }
        }
    }

    fn release_stream_asset(&mut self, kind: StreamResourceKind, hash: u64) {
        if kind == StreamResourceKind::AnimDict {
            self.release_anim_dict(hash);
            return;
        }
        if !self.stream_ledger.release(kind, hash) {
            return;
        }
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.release_stream_asset(kind, hash);
        } else {
            match kind {
                StreamResourceKind::Model => {
                    let _ = self.call_native_readonly(
                        crate::rdr2_natives::SET_MODEL_AS_NO_LONGER_NEEDED,
                        &[hash],
                    );
                }
                StreamResourceKind::PtfxAsset => {
                    if let Some(n) = self.stream_ledger.name(kind, hash) {
                        let ptr = self.string_arena.push_cstr(n) as usize as u64;
                        let _ = self.call_native_readonly(
                            crate::rdr2_natives::REMOVE_NAMED_PTFX_ASSET,
                            &[ptr],
                        );
                    }
                }
                StreamResourceKind::AnimDict => {}
            }
        }
    }

    fn drain_completed_prompts(&mut self) -> Vec<u64> {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.drain_completed_prompts();
        }
        let mut completed = Vec::new();
        for (&prompt_id, &handle) in &self.registered_prompts {
            if handle == 0 {
                continue;
            }
            let mode = self.prompt_modes.get(&prompt_id).copied().unwrap_or(0);
            let native = if mode == 0 {
                crate::rdr2_natives::UI_PROMPT_HAS_STANDARD_MODE_COMPLETED
            } else {
                crate::rdr2_natives::UI_PROMPT_HAS_HOLD_MODE_COMPLETED
            };
            if self
                .call_native_readonly(native, &[crate::scripthook_rdr2::arg_i32(handle)])
                .is_some_and(|r| (r[0] & 1) != 0)
            {
                completed.push(prompt_id);
            }
        }
        completed
    }

    fn invoke_raw_native(&mut self, hash: u64, args: &[u64]) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.invoke_raw_native(hash, args);
            return;
        }
        let _ = self.call_native_readonly(hash, args);
    }

    fn set_entity_health(&mut self, entity: EntityHandle, health: f32) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_entity_health(entity, health);
            return;
        }
        let ent = Self::resolve_entity_id(entity);
        if ent != 0 {
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_ENTITY_HEALTH,
                &[
                    crate::scripthook_rdr2::arg_i32(ent),
                    crate::scripthook_rdr2::arg_i32(health.round() as i32),
                    0,
                ],
            );
        }
    }

    fn set_entity_invincible(&mut self, entity: EntityHandle, invincible: bool) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_entity_invincible(entity, invincible);
            return;
        }
        let ent = Self::resolve_entity_id(entity);
        if ent != 0 {
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_ENTITY_INVINCIBLE,
                &[
                    crate::scripthook_rdr2::arg_i32(ent),
                    crate::scripthook_rdr2::arg_bool(invincible),
                ],
            );
        }
    }

    fn set_entity_frozen(&mut self, entity: EntityHandle, frozen: bool) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_entity_frozen(entity, frozen);
            return;
        }
        let ent = Self::resolve_entity_id(entity);
        if ent != 0 {
            let _ = self.call_native_readonly(
                crate::rdr2_natives::FREEZE_ENTITY_POSITION,
                &[
                    crate::scripthook_rdr2::arg_i32(ent),
                    crate::scripthook_rdr2::arg_bool(frozen),
                ],
            );
        }
    }

    fn set_entity_visible(&mut self, entity: EntityHandle, visible: bool, _network_flag: bool) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner
                .set_entity_visible(entity, visible, _network_flag);
            return;
        }
        let ent = Self::resolve_entity_id(entity);
        if ent != 0 {
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_ENTITY_VISIBLE,
                &[
                    crate::scripthook_rdr2::arg_i32(ent),
                    crate::scripthook_rdr2::arg_bool(visible),
                ],
            );
        }
    }

    fn delete_entity(&mut self, entity: EntityHandle) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.delete_entity(entity);
            return;
        }
        let ent = Self::resolve_entity_id(entity);
        self.pending_prop_attaches.retain(|p| p.actor != entity);
        let orphan_props: Vec<((EntityHandle, SceneInstanceId, InternedId), AttachedLiveProp)> =
            self.attached_live_props
                .iter()
                .filter(|(&(actor, _, _), live)| actor == entity || (ent != 0 && live.object_handle == ent))
                .map(|(&k, &v)| (k, v))
                .collect();
        for (k, live) in orphan_props {
            self.attached_live_props.remove(&k);
            if live.object_handle != ent {
                self.cleanup_live_prop_handle(live.object_handle);
            }
        }
        if ent != 0 {
            let mut ent_slot: u64 = ent as u32 as u64;
            let ptr = (&raw mut ent_slot) as usize as u64;
            let _ = self.call_native_readonly(crate::rdr2_natives::DELETE_ENTITY, &[ptr]);
        }
    }

    fn give_weapon(
        &mut self,
        ped: EntityHandle,
        weapon_hash: u32,
        ammo: i32,
        equip_now: bool,
    ) -> bool {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.give_weapon(ped, weapon_hash, ammo, equip_now);
        }
        Self::give_weapon(self, ped, weapon_hash, ammo, equip_now)
    }

    fn remove_all_weapons(&mut self, ped: EntityHandle) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.remove_all_weapons(ped);
            return;
        }
        let ent = Self::resolve_entity_id(ped);
        if ent != 0 {
            let _ = self.call_native_readonly(
                crate::rdr2_natives::REMOVE_ALL_PED_WEAPONS,
                &[
                    crate::scripthook_rdr2::arg_i32(ent),
                    crate::scripthook_rdr2::arg_bool(true),
                    crate::scripthook_rdr2::arg_bool(true),
                ],
            );
        }
    }

    fn set_wanted_level(&mut self, level: u8) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_wanted_level(level);
            return;
        }
        if let Some(player_id) = self
            .call_native_readonly(crate::rdr2_natives::PLAYER_ID, &[])
            .map(|r| r[0] as i32)
        {
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_PLAYER_WANTED_LEVEL,
                &[
                    crate::scripthook_rdr2::arg_i32(player_id),
                    crate::scripthook_rdr2::arg_i32(i32::from(level)),
                    crate::scripthook_rdr2::arg_bool(false),
                ],
            );
        }
    }

    fn clear_ped_tasks_ex(&mut self, ped: EntityHandle, immediately: bool) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.clear_ped_tasks_ex(ped, immediately);
            return;
        }
        let ent = Self::resolve_entity_id(ped);
        if ent != 0 {
            if immediately {
                let _ = self.call_native_readonly(
                    crate::rdr2_natives::CLEAR_PED_TASKS_IMMEDIATELY,
                    &[
                        crate::scripthook_rdr2::arg_i32(ent),
                        crate::scripthook_rdr2::arg_bool(true),
                        crate::scripthook_rdr2::arg_bool(true),
                    ],
                );
            } else {
                let _ = self.call_native_readonly(
                    crate::rdr2_natives::CLEAR_PED_TASKS,
                    &[
                        crate::scripthook_rdr2::arg_i32(ent),
                        crate::scripthook_rdr2::arg_bool(true),
                        crate::scripthook_rdr2::arg_bool(false),
                    ],
                );
            }
        }
    }

    fn set_ped_ragdoll(&mut self, ped: EntityHandle, duration_ms: i32, ragdoll_type: i32) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_ped_ragdoll(ped, duration_ms, ragdoll_type);
            return;
        }
        let ent = Self::resolve_entity_id(ped);
        if ent != 0 {
            use crate::scripthook_rdr2::{arg_bool, arg_i32};
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_PED_TO_RAGDOLL,
                &[
                    arg_i32(ent),
                    arg_i32(duration_ms),
                    arg_i32(duration_ms),
                    arg_i32(ragdoll_type),
                    arg_bool(false),
                    arg_bool(false),
                    arg_bool(false),
                ],
            );
        }
    }

    fn set_core_meter(&mut self, ped: EntityHandle, core_index: u8, value: f32) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_core_meter(ped, core_index, value);
            return;
        }
        let ent = Self::resolve_entity_id(ped);
        if ent != 0 {
            let val_pct = (value.clamp(0.0, 1.0) * 100.0).round() as i32;
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_ATTRIBUTE_CORE_VALUE,
                &[
                    crate::scripthook_rdr2::arg_i32(ent),
                    crate::scripthook_rdr2::arg_i32(i32::from(core_index)),
                    crate::scripthook_rdr2::arg_i32(val_pct),
                ],
            );
        }
    }

    fn spawn_vehicle_at(
        &mut self,
        model_hash: u32,
        _model_name: Option<&str>,
        pos: [f32; 3],
        heading_deg: f32,
    ) -> Option<EntityHandle> {
        if self.mode == LiveBackendMode::StubFallback {
            return self
                .inner
                .spawn_vehicle_at(model_hash, _model_name, pos, heading_deg);
        }
        Self::spawn_vehicle_at(self, model_hash, pos, heading_deg)
    }

    fn repair_vehicle(&mut self, vehicle: EntityHandle) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.repair_vehicle(vehicle);
            return;
        }
        let veh = Self::resolve_entity_id(vehicle);
        if veh != 0 {
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_VEHICLE_FIXED,
                &[crate::scripthook_rdr2::arg_i32(veh)],
            );
        }
    }

    fn set_vehicle_engine_on(&mut self, vehicle: EntityHandle, on: bool, instant: bool) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_vehicle_engine_on(vehicle, on, instant);
            return;
        }
        let veh = Self::resolve_entity_id(vehicle);
        if veh != 0 {
            use crate::scripthook_rdr2::{arg_bool, arg_i32};
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_VEHICLE_ENGINE_ON,
                &[arg_i32(veh), arg_bool(on), arg_bool(instant), arg_bool(true)],
            );
        }
    }

    fn warp_ped_into_vehicle(
        &mut self,
        ped: EntityHandle,
        vehicle: EntityHandle,
        seat_index: i32,
    ) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.warp_ped_into_vehicle(ped, vehicle, seat_index);
            return;
        }
        let ped_id = Self::resolve_entity_id(ped);
        let veh_id = Self::resolve_entity_id(vehicle);
        if ped_id != 0 && veh_id != 0 {
            use crate::scripthook_rdr2::arg_i32;
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_PED_INTO_VEHICLE,
                &[arg_i32(ped_id), arg_i32(veh_id), arg_i32(seat_index)],
            );
        }
    }

    fn adjust_cash_cents(&mut self, delta_cents: i32) -> i32 {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.adjust_cash_cents(delta_cents);
        }
        Self::adjust_cash_cents(self, delta_cents)
    }

    fn set_freecam(
        &mut self,
        enabled: bool,
        position: [f32; 3],
        rotation_deg: [f32; 3],
        fov_deg: f32,
    ) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner
                .set_freecam(enabled, position, rotation_deg, fov_deg);
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32};

        if !enabled {
            let cam = self.freecam_handle;
            self.freecam_handle = 0;
            if cam != 0 {
                let _ = self.call_native_readonly(
                    rdr2_natives::SET_CAM_ACTIVE,
                    &[arg_i32(cam), arg_bool(false)],
                );
            }
            // Clear any lingering scene scripted cameras so gameplay camera regains exclusive control.
            let stale_cams: Vec<i32> = self.active_cam_handles.values().copied().collect();
            self.active_cam_handles.clear();
            for sc in &stale_cams {
                if *sc != 0 {
                    let _ = self.call_native_readonly(
                        rdr2_natives::SET_CAM_ACTIVE,
                        &[arg_i32(*sc), arg_bool(false)],
                    );
                }
            }
            let _ = self.call_native_readonly(
                rdr2_natives::RENDER_SCRIPT_CAMS,
                &[
                    arg_bool(false),
                    arg_bool(false),
                    arg_i32(0),
                    arg_bool(true),
                    arg_bool(false),
                    0,
                ],
            );
            if cam != 0 {
                let _ = self.call_native_readonly(
                    rdr2_natives::DESTROY_CAM,
                    &[arg_i32(cam), arg_bool(false)],
                );
            }
            for sc in stale_cams {
                if sc != 0 && sc != cam {
                    let _ = self.call_native_readonly(
                        rdr2_natives::DESTROY_CAM,
                        &[arg_i32(sc), arg_bool(false)],
                    );
                }
            }
            return;
        }

        let mut just_created = false;
        if self.freecam_handle == 0 {
            let name_ptr = self.push_cstr_ptr("DEFAULT_SCRIPTED_CAMERA");
            if let Some(res) = self.call_native_readonly(
                rdr2_natives::CREATE_CAM_WITH_PARAMS,
                &[
                    name_ptr,
                    arg_f32(position[0]),
                    arg_f32(position[1]),
                    arg_f32(position[2]),
                    arg_f32(rotation_deg[0]),
                    arg_f32(rotation_deg[1]),
                    arg_f32(rotation_deg[2]),
                    arg_f32(fov_deg.clamp(10.0, 140.0)),
                    arg_bool(true),
                    arg_i32(2),
                ],
            ) {
                self.freecam_handle = res[0] as i32;
                just_created = self.freecam_handle != 0;
            }
        }
        if self.freecam_handle != 0 {
            let c = arg_i32(self.freecam_handle);
            let _ = self.call_native_readonly(
                rdr2_natives::SET_CAM_COORD,
                &[
                    c,
                    arg_f32(position[0]),
                    arg_f32(position[1]),
                    arg_f32(position[2]),
                ],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::SET_CAM_ROT,
                &[
                    c,
                    arg_f32(rotation_deg[0]),
                    arg_f32(rotation_deg[1]),
                    arg_f32(rotation_deg[2]),
                    arg_i32(2),
                ],
            );
            let _ = self.call_native_readonly(
                rdr2_natives::SET_CAM_FOV,
                &[c, arg_f32(fov_deg.clamp(10.0, 140.0))],
            );
            if just_created {
                let _ = self
                    .call_native_readonly(rdr2_natives::SET_CAM_ACTIVE, &[c, arg_bool(true)]);
                let _ = self.call_native_readonly(
                    rdr2_natives::RENDER_SCRIPT_CAMS,
                    &[
                        arg_bool(true),
                        arg_bool(false),
                        arg_i32(0),
                        arg_bool(true),
                        arg_bool(false),
                        0,
                    ],
                );
            }
        }
    }

    fn set_time_scale(&mut self, scale: f32) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_time_scale(scale);
            return;
        }
        let _ = self.call_native_readonly(
            crate::rdr2_natives::SET_TIME_SCALE,
            &[crate::scripthook_rdr2::arg_f32(scale.clamp(0.0, 4.0))],
        );
    }

    fn set_weather(&mut self, weather_hash: u32) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_weather(weather_hash);
            return;
        }
        use crate::scripthook_rdr2::{arg_bool, arg_f32};
        let _ = self.call_native_readonly(
            crate::rdr2_natives::SET_WEATHER_TYPE,
            &[
                u64::from(weather_hash),
                arg_bool(true),
                arg_bool(true),
                arg_bool(true),
                arg_f32(2.0),
                arg_bool(false),
            ],
        );
    }

    fn set_clock_time(&mut self, hour: u8, minute: u8, second: u8) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.set_clock_time(hour, minute, second);
            return;
        }
        use crate::scripthook_rdr2::arg_i32;
        let _ = self.call_native_readonly(
            crate::rdr2_natives::SET_CLOCK_TIME,
            &[
                arg_i32(i32::from(hour % 24)),
                arg_i32(i32::from(minute % 60)),
                arg_i32(i32::from(second % 60)),
            ],
        );
    }

    fn trigger_screen_effect(&mut self, name: &str, duration_ms: i32, looped: bool) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.trigger_screen_effect(name, duration_ms, looped);
            return;
        }
        use crate::scripthook_rdr2::{arg_bool, arg_i32};
        let ptr = self.push_cstr_ptr(name);
        let _ = self.call_native_readonly(
            crate::rdr2_natives::ANIMPOSTFX_PLAY,
            &[ptr, arg_i32(duration_ms), arg_bool(looped)],
        );
    }

    fn stop_screen_effect(&mut self, name: &str) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.stop_screen_effect(name);
            return;
        }
        let ptr = self.push_cstr_ptr(name);
        let _ = self.call_native_readonly(crate::rdr2_natives::ANIMPOSTFX_STOP, &[ptr]);
    }

    fn play_direct_clip(
        &mut self,
        actor: EntityHandle,
        dict: AnimDictHash,
        clip: AnimClipHash,
        blend_in_sec: f32,
        blend_out_sec: f32,
        rate: f32,
        bone_mask: InternedId,
        _looping: bool,
    ) {
        self.play_layered_clip(LayeredClipParams {
            actor,
            dict,
            clip,
            bone_mask,
            blend_in_sec,
            blend_out_sec,
            rate,
            phase: 0.0,
            additive: false,
            locomotion_exit_hint: [0.0, 0.0, 0.0],
        });
    }

    fn stop_direct_clip(&mut self, actor: EntityHandle, blend_out_sec: f32) {
        self.stop_layered_clip(actor, 0, blend_out_sec);
    }

    fn apply_databinding_op(
        &mut self,
        op: &str,
        path: &str,
        value_str: &str,
        value_bool: bool,
        value_i32: i32,
    ) {
        if self.mode == LiveBackendMode::StubFallback {
            self.inner
                .apply_databinding_op(op, path, value_str, value_bool, value_i32);
            return;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};

        if op == "remove_entry" {
            let entry_handle = self
                .databinding_entries
                .remove(path)
                .or_else(|| self.databinding_containers.remove(path));
            if let Some(h) = entry_handle {
                if h != 0 {
                    self.databinding_containers.retain(|_, v| *v != h);
                    let _ = self.call_native_readonly(
                        rdr2_natives::DATABINDING_REMOVE_DATA_ENTRY,
                        &[h],
                    );
                }
            }
            return;
        }

        let (container_key, field_key) = path
            .rsplit_once('.')
            .unwrap_or(("backlot_mcm", path));
        let container_handle = if let Some(&h) = self
            .databinding_containers
            .get(container_key)
            .or_else(|| self.databinding_entries.get(container_key))
        {
            h
        } else {
            let c_ptr = self.push_cstr_ptr(container_key);
            let h = self
                .call_native_readonly(rdr2_natives::DATABINDING_ADD_DATA_CONTAINER, &[0, c_ptr])
                .map(|r| r[0])
                .unwrap_or(0);
            if h != 0 {
                self.databinding_containers
                    .insert(container_key.to_string(), h);
                self.databinding_entries
                    .insert(container_key.to_string(), h);
            }
            h
        };
        let key_ptr = self.push_cstr_ptr(field_key);
        match op {
            "add_container" => {
                if let Some(res) = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_CONTAINER,
                    &[container_handle, key_ptr],
                ) {
                    let h = res[0];
                    if h != 0 {
                        self.databinding_entries.insert(path.to_string(), h);
                        self.databinding_containers.insert(path.to_string(), h);
                        self.databinding_containers.insert(field_key.to_string(), h);
                    }
                }
            }
            "add_string" => {
                let v_ptr = self.push_cstr_ptr(value_str);
                if let Some(res) = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_STRING,
                    &[container_handle, key_ptr, v_ptr],
                ) {
                    let h = res[0];
                    if h != 0 {
                        self.databinding_entries.insert(path.to_string(), h);
                    }
                }
            }
            "write_string" => {
                if let Some(&entry_handle) = self.databinding_entries.get(path) {
                    if entry_handle != 0 {
                        let v_ptr = self.push_cstr_ptr(value_str);
                        let _ = self.call_native_readonly(
                            rdr2_natives::DATABINDING_WRITE_DATA_STRING,
                            &[entry_handle, v_ptr],
                        );
                    }
                }
            }
            "add_bool" => {
                if let Some(res) = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_BOOL,
                    &[container_handle, key_ptr, arg_bool(value_bool)],
                ) {
                    let h = res[0];
                    if h != 0 {
                        self.databinding_entries.insert(path.to_string(), h);
                    }
                }
            }
            "write_bool" => {
                if let Some(&entry_handle) = self.databinding_entries.get(path) {
                    if entry_handle != 0 {
                        let _ = self.call_native_readonly(
                            rdr2_natives::DATABINDING_WRITE_DATA_BOOL,
                            &[entry_handle, arg_bool(value_bool)],
                        );
                    }
                }
            }
            "add_int" => {
                if let Some(res) = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_INT,
                    &[container_handle, key_ptr, arg_i32(value_i32)],
                ) {
                    let h = res[0];
                    if h != 0 {
                        self.databinding_entries.insert(path.to_string(), h);
                    }
                }
            }
            "write_int" => {
                if let Some(&entry_handle) = self.databinding_entries.get(path) {
                    if entry_handle != 0 {
                        let _ = self.call_native_readonly(
                            rdr2_natives::DATABINDING_WRITE_DATA_INT,
                            &[entry_handle, arg_i32(value_i32)],
                        );
                    }
                }
            }
            "add_hash" => {
                if let Some(res) = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_HASH,
                    &[container_handle, key_ptr, arg_i32(value_i32)],
                ) {
                    let h = res[0];
                    if h != 0 {
                        self.databinding_entries.insert(path.to_string(), h);
                    }
                }
            }
            "add_ui_item_list" => {
                if let Some(res) = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_UI_ITEM_LIST,
                    &[container_handle, key_ptr],
                ) {
                    let h = res[0];
                    if h != 0 {
                        self.databinding_entries.insert(path.to_string(), h);
                        self.databinding_containers.insert(path.to_string(), h);
                    }
                }
            }
            "insert_ui_item" => {
                let alias_ptr = self.push_cstr_ptr(value_str);
                let item_h = self
                    .databinding_entries
                    .get(path)
                    .or_else(|| self.databinding_containers.get(field_key))
                    .copied()
                    .unwrap_or(0);
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_INSERT_UI_ITEM_TO_LIST_FROM_CONTEXT_STRING_ALIAS,
                    &[container_handle, arg_i32(value_i32), alias_ptr, item_h],
                );
            }
            _ => {}
        }
    }

    fn begin_command_batch(&mut self, tick: TickId) {
        self.in_command_batch = true;
        self.skeleton_tick = tick;
    }

    fn end_command_batch(&mut self, tick: TickId) {
        self.in_command_batch = false;
        if self.skeleton_state_dirty
            || (tick != self.last_published_skeleton_tick
                && self
                    .active_skeleton_actors
                    .values()
                    .any(ActiveActorSkeletonState::has_scene_work))
        {
            self.publish_active_skeleton_actors(tick);
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win32_fiber {
    #[link(name = "kernel32")]
    extern "system" {
        fn IsThreadAFiber() -> i32;
    }

    #[cfg(target_arch = "x86_64")]
    unsafe fn get_current_fiber_ptr() -> usize {
        let fiber: usize;
        core::arch::asm!(
            "mov {}, gs:[0x20]",
            out(reg) fiber,
            options(nostack, readonly, preserves_flags),
        );
        fiber
    }

    #[cfg(target_arch = "x86")]
    unsafe fn get_current_fiber_ptr() -> usize {
        let fiber: usize;
        core::arch::asm!(
            "mov {}, fs:[0x10]",
            out(reg) fiber,
            options(nostack, readonly, preserves_flags),
        );
        fiber
    }

    #[cfg(target_arch = "aarch64")]
    unsafe fn get_current_fiber_ptr() -> usize {
        let fiber: usize;
        core::arch::asm!(
            "ldr {}, [x18, #0x20]",
            out(reg) fiber,
            options(nostack, readonly, preserves_flags),
        );
        fiber
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64")))]
    unsafe fn get_current_fiber_ptr() -> usize {
        0
    }

    /// Returns the active Win32 `GetCurrentFiber()` pointer when `IsThreadAFiber() != 0`.
    pub fn current_fiber_id() -> Option<usize> {
        unsafe {
            if IsThreadAFiber() != 0 {
                let ptr = get_current_fiber_ptr();
                (ptr != 0).then_some(ptr)
            } else {
                None
            }
        }
    }
}

/// RAGE 9 script-fiber `GameBridge` implementation enforcing thread affinity,
/// generational entity validation, pooled outfit tracking, and multi-probe spatial clearance.
#[derive(Debug)]
pub struct Rage9Bridge<O: Rage9NativeOps = StubNativeOps> {
    ops: O,
    strict_fiber_guard: bool,
    fiber_thread: Option<ThreadId>,
    #[cfg(target_os = "windows")]
    fiber_ptr: Option<usize>,
    fiber_violations: u64,
    known_generations: BTreeMap<u32, u32>,
    // None is an explicit read-only scene lease, never a successful snapshot.
    outfit_pool: BTreeMap<(EntityHandle, SceneInstanceId), Option<OutfitPoolHandle>>,
    dict_states: BTreeMap<AnimDictHash, AnimDictStatus>,
    active_cameras: BTreeSet<SceneInstanceId>,
    cleared_camera_ticks: BTreeMap<SceneInstanceId, TickId>,
    freecam_enabled: bool,
    pairwise_no_collision: BTreeSet<(EntityHandle, EntityHandle)>,
    interception_pipeline: EventInterceptionPipeline,
    inbound_events: Vec<InterceptedGameEvent>,
    vfs_interceptor: VfsDeviceInterceptor,
    world_perception_scanner: crate::world_perception::Rage8WorldPerceptionScanner,
    /// Ops the backend could not carry out since the last `take_op_report`.
    op_report: OpReport,
    /// The command being executed is a garment state that only records the garment action
    /// after it (see [`BridgeOp::is_garment_action_record`]): its outcome is not reported.
    garment_state_is_record: bool,
}

impl Default for Rage9Bridge<StubNativeOps> {
    fn default() -> Self {
        Self::new(StubNativeOps::default())
    }
}

impl<O: Rage9NativeOps> Rage9Bridge<O> {
    pub fn new(ops: O) -> Self {
        Self {
            ops,
            strict_fiber_guard: false,
            fiber_thread: None,
            #[cfg(target_os = "windows")]
            fiber_ptr: None,
            fiber_violations: 0,
            known_generations: BTreeMap::new(),
            outfit_pool: BTreeMap::new(),
            dict_states: BTreeMap::new(),
            active_cameras: BTreeSet::new(),
            cleared_camera_ticks: BTreeMap::new(),
            freecam_enabled: false,
            pairwise_no_collision: BTreeSet::new(),
            interception_pipeline: EventInterceptionPipeline::default(),
            inbound_events: Vec::new(),
            vfs_interceptor: VfsDeviceInterceptor::new(),
            world_perception_scanner: crate::world_perception::Rage8WorldPerceptionScanner::new(),
            op_report: OpReport::EMPTY,
            garment_state_is_record: false,
        }
    }

    /// Records what the ops layer did with a command that asked for something. A command
    /// that only clears state is never reported. Two bit sets: no allocation.
    fn note_op_outcome(&mut self, cmd: &SceneCommand, outcome: OpOutcome) {
        if outcome.is_applied() {
            return;
        }
        let Some(mut op) = BridgeOp::of_command(cmd) else {
            return;
        };
        if op == BridgeOp::GarmentState && self.garment_state_is_record {
            return;
        }
        // The backend supports clothing categories but refused this action: the slot has no
        // category in this engine. Reported apart from "clothing is not available at all".
        if op == BridgeOp::GarmentCategoryAction
            && outcome == OpOutcome::Unsupported
            && self
                .ops
                .capabilities()
                .live
                .contains(Capability::GarmentCategory)
        {
            op = BridgeOp::GarmentUncategorizedSlot;
        }
        self.op_report.record(op, outcome);
    }

    /// Publish a new virtual mount snapshot into the bridge's read-only `fiDevice` interceptor.
    pub fn set_vfs_snapshot(&self, snapshot: Arc<backlot_vfs::VfsMountSnapshot>) {
        self.vfs_interceptor.swap_snapshot(snapshot);
    }

    /// Resolve virtual asset bytes from the active `fiDevice` snapshot at load/parse time.
    pub fn resolve_virtual_asset(
        &self,
        virtual_path: &str,
    ) -> Result<Option<Vec<u8>>, backlot_vfs::VfsError> {
        self.vfs_interceptor.resolve_virtual_asset(virtual_path)
    }

    pub fn interception_pipeline(&self) -> &EventInterceptionPipeline {
        &self.interception_pipeline
    }

    pub fn push_inbound_event(&mut self, ev: InterceptedGameEvent) {
        self.inbound_events.push(ev);
    }

    /// Construct a fail-closed `Rage9Bridge` that rejects all native bridge calls until
    /// `bind_current_thread_as_script_fiber` has been invoked on the active script fiber.
    pub fn new_strict(ops: O) -> Self {
        let mut bridge = Self::new(ops);
        bridge.strict_fiber_guard = true;
        bridge
    }

    pub fn ops(&self) -> &O {
        &self.ops
    }

    pub fn ops_mut(&mut self) -> &mut O {
        &mut self.ops
    }

    pub fn configure_runtime_tables(
        &mut self,
        address_lib: Option<AddressLib>,
        crossmap: Option<NativeCrossmap>,
        module_base: u64,
    ) {
        self.ops
            .configure_runtime_tables(address_lib, crossmap, module_base);
    }

    /// Pin the calling thread (and active Win32 fiber, when applicable) as the sole authorized
    /// RAGE script fiber.
    pub fn bind_current_thread_as_script_fiber(&mut self) {
        self.fiber_thread = Some(std::thread::current().id());
        #[cfg(target_os = "windows")]
        {
            self.fiber_ptr = win32_fiber::current_fiber_id();
        }
    }

    /// Number of times a script-fiber-guarded call was invoked unbound (in strict mode)
    /// or off the bound script fiber.
    pub fn fiber_violations(&self) -> u64 {
        self.fiber_violations
    }

    /// Number of live pooled outfit snapshots currently held by active scenes.
    pub fn active_outfit_count(&self) -> usize {
        self.outfit_pool.values().flatten().count()
    }

    /// Number of actor/scene leases where exact appearance recovery is unavailable.
    pub fn read_only_outfit_count(&self) -> usize {
        self.outfit_pool.len() - self.active_outfit_count()
    }

    /// Number of active cinematic cameras currently tracked.
    pub fn active_camera_count(&self) -> usize {
        self.active_cameras.len()
    }

    fn canonical_pair(a: EntityHandle, b: EntityHandle) -> (EntityHandle, EntityHandle) {
        if (a.raw, a.gen) <= (b.raw, b.gen) {
            (a, b)
        } else {
            (b, a)
        }
    }

    /// Detect a RAGE script-VM reload (same OS thread, changed Win32 script fiber pointer)
    /// and rebind the fiber pointer without logging a thread-affinity violation.
    pub fn detect_script_vm_reset(&mut self) -> bool {
        #[cfg(target_os = "windows")]
        {
            if let Some(expected_tid) = self.fiber_thread {
                if std::thread::current().id() == expected_tid {
                    let current = win32_fiber::current_fiber_id();
                    if current != self.fiber_ptr {
                        self.fiber_ptr = current;
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Re-apply per-frame RAGE invariants (such as `SET_ENTITY_NO_COLLISION_ENTITY(..., thisFrameOnly=true)`
    /// across N>2 active scene actor pairs) while pruning despawned pairs.
    pub fn reapply_frame_invariants(&mut self) {
        self.reapply_frame_invariants_excluding(&[]);
    }

    fn reapply_frame_invariants_excluding(
        &mut self,
        already_applied: &[(EntityHandle, EntityHandle)],
    ) {
        if !self.enforce_fiber_affinity() {
            return;
        }
        if self.pairwise_no_collision.is_empty() {
            return;
        }
        let pairs: Vec<(EntityHandle, EntityHandle)> =
            self.pairwise_no_collision.iter().copied().collect();
        for (a, b) in pairs {
            if already_applied.contains(&(a, b)) {
                continue;
            }
            if self.is_valid_entity(a) && self.is_valid_entity(b) {
                self.ops.set_pairwise_no_collision(a, b, true);
            } else {
                self.pairwise_no_collision.remove(&(a, b));
            }
        }
    }

    fn check_fiber_affinity(&self) -> bool {
        match self.fiber_thread {
            Some(expected_tid) => {
                let same_thread = std::thread::current().id() == expected_tid;
                #[cfg(target_os = "windows")]
                {
                    same_thread && win32_fiber::current_fiber_id() == self.fiber_ptr
                }
                #[cfg(not(target_os = "windows"))]
                {
                    same_thread
                }
            }
            None => !self.strict_fiber_guard,
        }
    }

    fn enforce_fiber_affinity(&mut self) -> bool {
        if self.check_fiber_affinity() {
            true
        } else {
            self.fiber_violations = self.fiber_violations.saturating_add(1);
            false
        }
    }

    fn is_valid_entity(&self, handle: EntityHandle) -> bool {
        handle.is_valid()
            && self.known_generations.get(&handle.raw) == Some(&handle.gen)
            && self.ops.is_entity_valid(handle)
    }

    fn defer_release_if_needed(&mut self, cmd: &SceneCommand) -> bool {
        use SceneCommand::*;
        let (actor, release) = match *cmd {
            SetKinematicSceneShell { actor, enabled: false, .. } => (actor, SceneRelease::Shell),
            SetAmbientAiLock { actor, locked: false } => (actor, SceneRelease::AmbientAi),
            RestoreActorAppearance { actor, scene } => {
                let Some(&Some(handle)) = self.outfit_pool.get(&(actor, scene)) else { return false };
                (actor, SceneRelease::Appearance(handle))
            }
            StopLayeredClip { actor, bone_mask, blend_out_sec } =>
                (actor, SceneRelease::StopClip(bone_mask, blend_out_sec)),
            DetachProp { actor, scene, prop_model_hash } =>
                (actor, SceneRelease::Detach(scene, prop_model_hash)),
            CancelNavigation { actor } => (actor, SceneRelease::CancelNavigation),
            SetPedIkControl {
                actor, disable_leg_ik: false, disable_torso_ik: false, disable_head_ik: false,
            } => (actor, SceneRelease::EnableIk),
            _ => return false,
        };
        if !actor.is_valid() || self.known_generations.get(&actor.raw).is_some_and(|&gen| gen != actor.gen)
            || !self.ops.defer_scene_release(actor, release)
        {
            return false;
        }
        if let RestoreActorAppearance { scene, .. } = *cmd {
            self.outfit_pool.remove(&(actor, scene));
        }
        true
    }

    /// Gate for a command that only releases or clears scene state on `actor` (zero-weight
    /// pose/IK/effector/pelvis, IK re-enabled, shell off, AI unlocked, clip stopped). Unlike
    /// [`Self::is_valid_entity`] it does not need the actor in the last snapshot: the runner
    /// sends exactly these when an actor drops out of it. An actor that still exists is
    /// released in the game; one that is gone has the backend's records for it dropped.
    /// Returns whether the ops call should go ahead; counts a drop otherwise.
    fn admit_release(&mut self, actor: EntityHandle, dropped: &mut u32) -> bool {
        if self.is_valid_entity(actor) {
            return true;
        }
        // A slot the snapshot shows holding another generation belongs to someone else now.
        let slot_reused = self
            .known_generations
            .get(&actor.raw)
            .is_some_and(|&gen| gen != actor.gen);
        if actor.is_valid() && !slot_reused {
            if self.ops.is_entity_valid(actor) {
                return true;
            }
            self.ops.forget_vanished_actor(actor);
        }
        *dropped += 1;
        false
    }

    /// [`Self::admit_release`] when `release`, else the snapshot gate.
    fn admit_actor(&mut self, actor: EntityHandle, release: bool, dropped: &mut u32) -> bool {
        if release {
            return self.admit_release(actor, dropped);
        }
        if self.is_valid_entity(actor) {
            return true;
        }
        *dropped += 1;
        false
    }

    /// The pose/IK clear threshold the ops use: a non-finite or ~zero weight clears.
    fn is_clearing_weight(weight: f32) -> bool {
        !(weight.is_finite() && weight > 1e-4)
    }

    fn slope_deg_from_normal(normal: [f32; 3]) -> f32 {
        let len = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if len <= 1e-5 {
            return 90.0;
        }
        (normal[2] / len).clamp(-1.0, 1.0).acos().to_degrees()
    }

    fn exec_anim_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::RequestAnimDict { dict } => {
                self.ops.request_anim_dict(*dict);
                let status = self.ops.anim_dict_status(*dict);
                self.dict_states.insert(*dict, status);
            }
            SceneCommand::ReleaseAnimDict { dict } => {
                self.ops.release_anim_dict(*dict);
                let status = self.ops.anim_dict_status(*dict);
                if status == AnimDictStatus::Unloaded {
                    self.dict_states.remove(dict);
                } else {
                    self.dict_states.insert(*dict, status);
                }
            }
            SceneCommand::PlayLayeredClip {
                actor,
                dict,
                clip,
                bone_mask,
                blend_in_sec,
                blend_out_sec,
                rate,
                phase,
                additive,
                locomotion_exit_hint,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.play_layered_clip(LayeredClipParams {
                    actor: *actor,
                    dict: *dict,
                    clip: *clip,
                    bone_mask: *bone_mask,
                    blend_in_sec: *blend_in_sec,
                    blend_out_sec: *blend_out_sec,
                    rate: *rate,
                    phase: *phase,
                    additive: *additive,
                    locomotion_exit_hint: *locomotion_exit_hint,
                });
            }
            SceneCommand::StopLayeredClip {
                actor,
                bone_mask,
                blend_out_sec,
            } => {
                if !self.admit_release(*actor, dropped) {
                    return;
                }
                self.ops.stop_layered_clip(*actor, *bone_mask, *blend_out_sec);
            }
            SceneCommand::SetTwoBoneIkPin {
                actor,
                limb,
                target_world,
                pole_world,
                weight,
            } => {
                if !self.admit_actor(*actor, Self::is_clearing_weight(*weight), dropped) {
                    return;
                }
                let outcome = self
                    .ops
                    .set_two_bone_ik_pin(*actor, *limb, *target_world, *pole_world, *weight);
                self.note_op_outcome(cmd, outcome);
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
                let release = Self::is_clearing_weight(*position_weight)
                    && Self::is_clearing_weight(*orientation_weight);
                if !self.admit_actor(*actor, release, dropped) {
                    return;
                }
                let outcome = self.ops.set_six_dof_effector(SixDofEffectorParams {
                    actor: *actor,
                    source_bone_id: *source_bone_id,
                    source_offset_local: *source_offset_local,
                    source_rot_local: *source_rot_local,
                    target_world: *target_world,
                    target_rot: *target_rot,
                    position_weight: *position_weight,
                    orientation_weight: *orientation_weight,
                    align_mode: *align_mode,
                });
                self.note_op_outcome(cmd, outcome);
            }
            SceneCommand::SetPelvisOffset {
                actor,
                delta_world,
                weight,
            } => {
                if !self.admit_actor(*actor, Self::is_clearing_weight(*weight), dropped) {
                    return;
                }
                let outcome = self.ops.set_pelvis_offset(*actor, *delta_world, *weight);
                self.note_op_outcome(cmd, outcome);
            }
            SceneCommand::SetEuphoriaStiffness {
                actor,
                body_part_mask,
                stiffness,
                damping,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_euphoria_stiffness(*actor, *body_part_mask, *stiffness, *damping);
            }
            SceneCommand::SetGazeTarget {
                actor,
                target_world,
                weight,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.set_gaze_target(*actor, *target_world, *weight);
            }
            SceneCommand::SetFacialExpression {
                actor,
                expression,
                weight,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_facial_expression(*actor, *expression, *weight);
            }
            SceneCommand::SetPlaybackRate {
                actor,
                bone_mask,
                rate,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.set_playback_rate(*actor, *bone_mask, *rate);
            }
            SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight,
                overrides,
            } => {
                let release = overrides.is_empty() || !weight.is_finite() || *weight <= 0.0;
                if !self.admit_actor(*actor, release, dropped) {
                    return;
                }
                let outcome = self.ops.apply_bone_pose_overrides(
                    *actor,
                    *clip_hash,
                    *bone_mask,
                    *additive,
                    *weight,
                    overrides,
                );
                self.note_op_outcome(cmd, outcome);
            }
            SceneCommand::SetEuphoriaVelocityHandoff {
                actor,
                stiffness,
                bone_velocities,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_euphoria_velocity_handoff(*actor, *stiffness, bone_velocities);
            }
            SceneCommand::SetPedIkControl {
                actor,
                disable_leg_ik,
                disable_torso_ik,
                disable_head_ik,
            } => {
                let release = !*disable_leg_ik && !*disable_torso_ik && !*disable_head_ik;
                if !self.admit_actor(*actor, release, dropped) {
                    return;
                }
                self.ops.set_ped_ik_control(
                    *actor,
                    *disable_leg_ik,
                    *disable_torso_ik,
                    *disable_head_ik,
                );
            }
            SceneCommand::Anim(anim_cmd) => match anim_cmd {
                AnimCommand::PlayDirectClip {
                    actor,
                    dict,
                    clip,
                    blend_in_sec,
                    blend_out_sec,
                    rate,
                    bone_mask,
                    looping,
                } => {
                    if !self.is_valid_entity(*actor) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.play_direct_clip(
                        *actor,
                        *dict,
                        *clip,
                        *blend_in_sec,
                        *blend_out_sec,
                        *rate,
                        *bone_mask,
                        *looping,
                    );
                }
                AnimCommand::StopDirectClip {
                    actor,
                    blend_out_sec,
                } => {
                    if !self.is_valid_entity(*actor) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.stop_direct_clip(*actor, *blend_out_sec);
                }
            },
            _ => {}
        }
    }

    fn exec_ped_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        // These commands have no scene or producer ID. Protect just the leased actor
        // (and both partners if either lacks a capture), leaving independent actors alone.
        if let SceneCommand::SwapVariation { actor, .. }
            | SceneCommand::SetGarmentState { actor, .. }
            | SceneCommand::ApplyGarmentAction { actor, .. } = cmd
        {
            let blocked = self.outfit_pool.iter().any(|(&(owner, scene), saved)| {
                owner == *actor && (saved.is_none() || self.outfit_pool.iter().any(
                    |(&(_, other), partner)| other == scene && partner.is_none()))
            });
            if blocked {
                self.op_report.record(BridgeOp::OutfitCaptureUnavailable, OpOutcome::Unsupported);
                *dropped += 1;
                return;
            }
        }
        match cmd {
            SceneCommand::SnapshotActorAppearance { actor, scene } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                let key = (*actor, *scene);
                self.outfit_pool.entry(key)
                    .or_insert_with(|| self.ops.alloc_outfit_snapshot(*actor, *scene));
            }
            SceneCommand::RestoreActorAppearance { actor, scene } => {
                // A read-only lease needs no restoration. Replaying a stop is harmless.
                let Some(Some(handle)) = self.outfit_pool.remove(&(*actor, *scene)) else { return };
                if !self.is_valid_entity(*actor) {
                    self.ops.free_outfit_snapshot(handle);
                    self.op_report.record(BridgeOp::OutfitRestore, OpOutcome::Failed);
                    *dropped += 1;
                } else if !self.ops.restore_outfit_snapshot(handle) {
                    self.op_report.record(BridgeOp::OutfitRestore, OpOutcome::Failed);
                    *dropped += 1;
                }
            }
            SceneCommand::SetPairwiseNoCollision { a, b, suppress } => {
                let pair = Self::canonical_pair(*a, *b);
                if !*suppress {
                    self.pairwise_no_collision.remove(&pair);
                }
                if !self.is_valid_entity(*a) || !self.is_valid_entity(*b) {
                    *dropped += 1;
                    return;
                }
                if *suppress {
                    self.pairwise_no_collision.insert(pair);
                }
                self.ops.set_pairwise_no_collision(*a, *b, *suppress);
            }
            SceneCommand::SetAmbientAiLock { actor, locked } => {
                if !self.admit_actor(*actor, !*locked, dropped) {
                    return;
                }
                self.ops.set_ambient_ai_lock(*actor, *locked);
            }
            SceneCommand::SetKinematicSceneShell {
                actor,
                enabled,
                disable_native_ik,
            } => {
                if !self.admit_actor(*actor, !*enabled, dropped) {
                    return;
                }
                self.ops
                    .set_kinematic_scene_shell(*actor, *enabled, *disable_native_ik);
            }
            SceneCommand::ExtractFromScenario {
                actor,
                step_out_pos,
                heading_rad,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .extract_from_scenario(*actor, *step_out_pos, *heading_rad);
            }
            SceneCommand::ReserveAnchor { anchor_id, scene } => {
                if !self.ops.reserve_anchor(*anchor_id, *scene) {
                    *dropped += 1;
                }
            }
            SceneCommand::NavigateToAnchor {
                actor,
                target_world,
                heading_rad,
                stop_radius_m,
                speed_mps,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.navigate_to_anchor(
                    *actor,
                    *target_world,
                    *heading_rad,
                    *stop_radius_m,
                    *speed_mps,
                );
            }
            SceneCommand::CancelNavigation { actor } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.cancel_navigation(*actor);
            }
            SceneCommand::SwapVariation {
                actor,
                slot,
                drawable,
                texture,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.swap_variation(*actor, *slot, *drawable, *texture);
            }
            SceneCommand::SetGarmentState {
                actor,
                slot,
                state,
                drawable,
                texture,
                thickness_mm,
            } => {
                if !self.is_valid_entity(*actor) {
                    self.note_op_outcome(cmd, OpOutcome::Failed);
                    *dropped += 1;
                    return;
                }
                let outcome = self.ops.set_garment_state(
                    *actor,
                    *slot,
                    *state,
                    *drawable,
                    *texture,
                    *thickness_mm,
                );
                self.note_op_outcome(cmd, outcome);
            }
            SceneCommand::ApplyGarmentAction {
                actor,
                slot_id,
                state_id,
                action,
                thickness_mm,
            } => {
                if !self.is_valid_entity(*actor) {
                    self.note_op_outcome(cmd, OpOutcome::Failed);
                    *dropped += 1;
                    return;
                }
                let outcome = self.ops.apply_garment_action(
                    *actor,
                    *slot_id,
                    *state_id,
                    *action,
                    *thickness_mm,
                );
                self.note_op_outcome(cmd, outcome);
            }
            SceneCommand::ResetActorCloth { actor } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.reset_actor_cloth(*actor);
            }
            SceneCommand::InjectClothColliders {
                target_actor,
                source_actor,
                capsules,
            } => {
                if !self.is_valid_entity(*target_actor) || !self.is_valid_entity(*source_actor) {
                    *dropped += 1;
                    return;
                }
                let converted: Vec<ClothColliderCapsule> = capsules
                    .iter()
                    .map(|&(start_world, end_world, radius_m)| ClothColliderCapsule {
                        start_world,
                        end_world,
                        radius_m,
                    })
                    .collect();
                self.ops
                    .inject_cloth_colliders(*target_actor, *source_actor, &converted);
            }
            SceneCommand::SetWearableProp {
                actor,
                wearable,
                equipped,
                prop_hash,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_wearable_prop(*actor, *wearable, *equipped, *prop_hash);
            }
            SceneCommand::SetLethalInterception {
                actor,
                enabled,
                floor_health_norm,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_lethal_interception(*actor, *enabled, *floor_health_norm);
            }
            SceneCommand::SetBidirectionalPacify {
                a,
                b,
                pacified,
                clear_combat,
            } => {
                if !self.is_valid_entity(*a) || !self.is_valid_entity(*b) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_bidirectional_pacify(*a, *b, *pacified, *clear_combat);
            }
            SceneCommand::Ped(ped_cmd) => match ped_cmd {
                PedCommand::GiveWeapon {
                    ped,
                    weapon_hash,
                    ammo,
                    equip_now,
                } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    let _ = self.ops.give_weapon(*ped, *weapon_hash, *ammo, *equip_now);
                }
                PedCommand::RemoveAllWeapons { ped } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.remove_all_weapons(*ped);
                }
                PedCommand::SetWantedLevel { level } => {
                    self.ops.set_wanted_level(*level);
                }
                PedCommand::ClearPedTasks { ped, immediately } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.clear_ped_tasks_ex(*ped, *immediately);
                }
                PedCommand::SetRagdoll {
                    ped,
                    duration_ms,
                    ragdoll_type,
                } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.set_ped_ragdoll(*ped, *duration_ms, *ragdoll_type);
                }
                PedCommand::SetCoreMeter {
                    ped,
                    core_index,
                    value,
                } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.set_core_meter(*ped, *core_index, *value);
                }
                PedCommand::FollowEntity {
                    ped,
                    target,
                    min_dist_m,
                    max_dist_m,
                } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ops
                        .follow_entity(*ped, *target, *min_dist_m, *max_dist_m);
                }
                PedCommand::GuardPosition {
                    ped,
                    anchor_pos,
                    radius_m,
                    engage_hostiles,
                } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ops
                        .guard_position(*ped, *anchor_pos, *radius_m, *engage_hostiles);
                }
                PedCommand::SandboxScenario {
                    ped,
                    anchor_pos,
                    radius_m,
                    scenario_hash,
                } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ops
                        .sandbox_scenario(*ped, *anchor_pos, *radius_m, *scenario_hash);
                }
                PedCommand::ExitVehicle {
                    ped,
                    vehicle,
                    immediate,
                } => {
                    if !self.is_valid_entity(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.exit_vehicle(*ped, *vehicle, *immediate);
                }
                PedCommand::ApplyImpulse {
                    actor,
                    impulse_ns,
                    bone_id,
                } => {
                    if !self.is_valid_entity(*actor) {
                        *dropped += 1;
                        return;
                    }
                    let vel = [impulse_ns[0] * 0.1, impulse_ns[1] * 0.1, impulse_ns[2] * 0.1];
                    self.ops.set_euphoria_velocity_handoff(
                        *actor,
                        0.45,
                        &[(bone_id.unwrap_or(0), [0.0; 3], vel)],
                    );
                }
                PedCommand::EmitShockingEvent {
                    event_type_hash,
                    world_pos,
                    radius_m,
                    source_actor,
                } => {
                    self.ops.inject_game_event(
                        (*event_type_hash & 0xFFFF_FFFF) as u32,
                        *source_actor,
                        None,
                        *world_pos,
                        *radius_m,
                    );
                }
                PedCommand::InstructReaction { actor, .. } => {
                    if !self.is_valid_entity(*actor) {
                        *dropped += 1;
                    }
                    // Observed by active AI/task layer on RAGE native ticks.
                }
            },
            _ => {}
        }
    }

    fn exec_entity_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::AttachProp {
                actor,
                scene,
                prop_model_hash,
                bone_id,
                offset_local,
                rotation_local_euler_deg,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.attach_prop(
                    *actor,
                    *scene,
                    *prop_model_hash,
                    *bone_id,
                    *offset_local,
                    *rotation_local_euler_deg,
                );
            }
            SceneCommand::DetachProp {
                actor,
                scene,
                prop_model_hash,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.detach_prop(*actor, *scene, *prop_model_hash);
            }
            SceneCommand::SetActorRootTransform {
                actor,
                position,
                rotation,
                no_offset,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_actor_root_transform(*actor, *position, *rotation, *no_offset);
            }
            SceneCommand::Entity(ent_cmd) => match ent_cmd {
                EntityCommand::SetHealth { entity, health } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.set_entity_health(*entity, *health);
                }
                EntityCommand::SetInvincible { entity, invincible } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.set_entity_invincible(*entity, *invincible);
                }
                EntityCommand::SetFrozen { entity, frozen } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.set_entity_frozen(*entity, *frozen);
                }
                EntityCommand::SetVisible {
                    entity,
                    visible,
                    network_flag,
                } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.set_entity_visible(*entity, *visible, *network_flag);
                }
                EntityCommand::DeleteEntity { entity } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.delete_entity(*entity);
                }
            },
            _ => {}
        }
    }

    fn exec_vehicle_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        if let SceneCommand::Vehicle(veh_cmd) = cmd {
            match veh_cmd {
                VehicleCommand::SpawnVehicle {
                    model_hash,
                    model_name,
                    position,
                    heading_deg,
                } => {
                    let _ = self.ops.spawn_vehicle_at(
                        *model_hash,
                        model_name.as_deref(),
                        *position,
                        *heading_deg,
                    );
                }
                VehicleCommand::RepairVehicle { vehicle } => {
                    if !self.is_valid_entity(*vehicle) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.repair_vehicle(*vehicle);
                }
                VehicleCommand::SetVehicleEngineOn {
                    vehicle,
                    on,
                    instant,
                } => {
                    if !self.is_valid_entity(*vehicle) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.set_vehicle_engine_on(*vehicle, *on, *instant);
                }
                VehicleCommand::WarpPedIntoVehicle {
                    ped,
                    vehicle,
                    seat_index,
                } => {
                    if !self.is_valid_entity(*ped) || !self.is_valid_entity(*vehicle) {
                        *dropped += 1;
                        return;
                    }
                    self.ops.warp_ped_into_vehicle(*ped, *vehicle, *seat_index);
                }
            }
        }
    }

    fn exec_economy_domain(&mut self, cmd: &SceneCommand) {
        if let SceneCommand::Economy(econ) = cmd {
            match econ {
                EconomyCommand::AdjustCashCents { delta_cents } => {
                    let _ = self.ops.adjust_cash_cents(*delta_cents);
                }
                EconomyCommand::AdjustWorldReputation { delta } => {
                    let _ = self.ops.adjust_world_reputation(*delta);
                }
            }
        }
    }

    fn exec_camera_input_domain(
        &mut self,
        issued_tick: TickId,
        cmd: &SceneCommand,
        dropped: &mut u32,
    ) {
        match cmd {
            SceneCommand::SetCinematicCamera {
                scene,
                preset,
                focus_world,
                desired_offset,
                fov_deg,
                blend_sec,
                spring_arm_collision,
            } => {
                if self
                    .cleared_camera_ticks
                    .get(scene)
                    .is_some_and(|&cleared_tick| issued_tick <= cleared_tick)
                {
                    *dropped += 1;
                    return;
                }
                self.active_cameras.insert(*scene);
                self.ops.set_cinematic_camera(CinematicCameraParams {
                    scene: *scene,
                    preset: *preset,
                    focus_world: *focus_world,
                    desired_offset: *desired_offset,
                    fov_deg: *fov_deg,
                    blend_sec: *blend_sec,
                    spring_arm_collision: *spring_arm_collision,
                });
            }
            SceneCommand::ClearCinematicCamera {
                scene,
                blend_out_sec,
            } => {
                self.active_cameras.remove(scene);
                self.cleared_camera_ticks
                    .entry(*scene)
                    .and_modify(|prev| *prev = (*prev).max(issued_tick))
                    .or_insert(issued_tick);
                self.ops.clear_cinematic_camera(*scene, *blend_out_sec);
            }
            SceneCommand::SetFirstPersonHeadVisibility {
                actor,
                visible,
                near_clip_m,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_first_person_head_visibility(*actor, *visible, *near_clip_m);
            }
            SceneCommand::SuppressGameControls { all, action_hashes } => {
                self.ops.suppress_game_controls(*all, action_hashes);
            }
            SceneCommand::CameraInput(cam_cmd) => match cam_cmd {
                CameraInputCommand::EnableFreeCam {
                    enabled,
                    position,
                    rotation_deg,
                    fov_deg,
                } => {
                    self.freecam_enabled = *enabled;
                    self.ops
                        .set_freecam(*enabled, *position, *rotation_deg, *fov_deg);
                }
                CameraInputCommand::UpdateFreeCamPose {
                    position,
                    rotation_deg,
                    fov_deg,
                } => {
                    if !self.freecam_enabled {
                        *dropped += 1;
                        return;
                    }
                    self.ops
                        .set_freecam(true, *position, *rotation_deg, *fov_deg);
                }
                CameraInputCommand::SetTimeScale { scale } => {
                    self.ops.set_time_scale(*scale);
                }
            },
            _ => {}
        }
    }

    fn exec_world_fx_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::TriggerAudioCue { actor, cue, volume } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.trigger_audio_cue(*actor, *cue, *volume);
            }
            SceneCommand::WorldFx(fx_cmd) => match fx_cmd {
                WorldFxCommand::SetWeather { weather_hash } => {
                    self.ops.set_weather(*weather_hash);
                }
                WorldFxCommand::SetClockTime {
                    hour,
                    minute,
                    second,
                } => {
                    self.ops.set_clock_time(*hour, *minute, *second);
                }
                WorldFxCommand::TriggerScreenEffect {
                    name,
                    duration_ms,
                    looped,
                } => {
                    self.ops.trigger_screen_effect(name, *duration_ms, *looped);
                }
                WorldFxCommand::StopScreenEffect { name } => {
                    self.ops.stop_screen_effect(name);
                }
                WorldFxCommand::SetBlip {
                    blip_id,
                    position,
                    target_entity,
                    sprite,
                    color,
                    label,
                } => {
                    self.ops.set_blip(
                        *blip_id,
                        *position,
                        *target_entity,
                        *sprite,
                        *color,
                        label,
                    );
                }
                WorldFxCommand::RemoveBlip { blip_id } => {
                    self.ops.remove_blip(*blip_id);
                }
                WorldFxCommand::SetDoorLocked { door_hash, locked } => {
                    self.ops.set_door_locked(*door_hash, *locked);
                }
            },
            _ => {}
        }
    }

    fn exec_events_domain(&mut self, tick: TickId, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::TriggerNativeWitnessAlert {
                witness,
                subject,
                tag,
            } => {
                if !self.is_valid_entity(*witness) || !self.is_valid_entity(*subject) {
                    *dropped += 1;
                    return;
                }
                self.ops.trigger_witness_alert(*witness, *subject, *tag);
            }
            SceneCommand::InjectGameEvent {
                event_hash,
                source_actor,
                target_actor,
                world_pos,
                radius_m,
            } => {
                if source_actor.is_some_and(|a| !self.is_valid_entity(a))
                    || target_actor.is_some_and(|a| !self.is_valid_entity(a))
                {
                    *dropped += 1;
                    return;
                }
                let ev = InterceptedGameEvent {
                    tick,
                    source: EventSource::CustomInjected,
                    event_type_hash: *event_hash,
                    source_actor: *source_actor,
                    target_actor: *target_actor,
                    world_pos: *world_pos,
                    radius_m: *radius_m,
                    payload_u64: 0,
                };
                self.interception_pipeline.record_injected();
                match self.interception_pipeline.evaluate(&ev) {
                    EventInterceptionDecision::Allow => {
                        self.ops.inject_game_event(
                            ev.event_type_hash,
                            ev.source_actor,
                            ev.target_actor,
                            ev.world_pos,
                            ev.radius_m,
                        );
                        self.inbound_events.push(ev);
                    }
                    EventInterceptionDecision::Rewrite(rw) => {
                        self.ops.inject_game_event(
                            rw.event_type_hash,
                            rw.source_actor,
                            rw.target_actor,
                            rw.world_pos,
                            rw.radius_m,
                        );
                        self.inbound_events.push(rw);
                    }
                    EventInterceptionDecision::Drop => {}
                }
            }
            SceneCommand::Events(ev_cmd) => match ev_cmd {
                EventsCommand::AddInterceptionRule { rule } => {
                    self.interception_pipeline.add_rule(rule.clone());
                }
                EventsCommand::RemoveInterceptionRule { rule_id } => {
                    self.interception_pipeline.remove_rule(rule_id);
                }
            },
            _ => {}
        }
    }

    fn exec_native_domain(&mut self, cmd: &SceneCommand) {
        if let SceneCommand::Native(nat_cmd) = cmd {
            match nat_cmd {
                NativeCommand::InvokeRaw { hash, args } => {
                    self.ops.invoke_raw_native(*hash, args);
                }
                NativeCommand::RegisterAnimNames {
                    dict_names,
                    clip_names,
                } => {
                    self.ops.register_anim_names(dict_names, clip_names);
                }
                NativeCommand::RegisterPropNames { prop_names } => {
                    self.ops.register_prop_names(prop_names);
                }
                NativeCommand::RequestStreamAsset { kind, hash, name } => {
                    self.ops.request_stream_asset(*kind, *hash, name.as_deref());
                    if *kind == StreamResourceKind::AnimDict {
                        let status = self.ops.anim_dict_status(*hash);
                        self.dict_states.insert(*hash, status);
                    }
                }
                NativeCommand::ReleaseStreamAsset { kind, hash } => {
                    self.ops.release_stream_asset(*kind, *hash);
                    if *kind == StreamResourceKind::AnimDict {
                        let status = self.ops.anim_dict_status(*hash);
                        if status == AnimDictStatus::Unloaded {
                            self.dict_states.remove(hash);
                        } else {
                            self.dict_states.insert(*hash, status);
                        }
                    }
                }
            }
        }
    }

    fn exec_menu_ui_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::SyncNativePrompt {
                prompt_id,
                control_action_hash,
                label,
                mode,
                hold_ms,
                target_entity,
                group_id,
                tab_index,
                visible,
                enabled,
            } => {
                if target_entity.is_some_and(|e| !self.is_valid_entity(e)) {
                    *dropped += 1;
                    return;
                }
                self.ops.sync_native_prompt(
                    *prompt_id,
                    *control_action_hash,
                    label,
                    *mode,
                    *hold_ms,
                    *target_entity,
                    *group_id,
                    *tab_index,
                    *visible,
                    *enabled,
                );
            }
            SceneCommand::RemoveNativePrompt { prompt_id } => {
                self.ops.remove_native_prompt(*prompt_id);
            }
            SceneCommand::MenuUi(MenuUiCommand::ApplyDatabindingOp {
                op,
                path,
                value_str,
                value_bool,
                value_i32,
            }) => {
                self.ops
                    .apply_databinding_op(op, path, value_str, *value_bool, *value_i32);
            }
            _ => {}
        }
    }
}

struct OpsProbeBackend<'a, O: Rage9NativeOps>(&'a O);

impl<'a, O: Rage9NativeOps> crate::world_perception::WorldProbeBackend for OpsProbeBackend<'a, O> {
    fn probe_batch(
        &mut self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
    ) {
        self.0.probe_world_batch_into(requests, results, &mut WorldProbeCounts::default());
    }

    fn probe_batch_with_counts(
        &mut self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
        counts: &mut WorldProbeCounts,
    ) {
        self.0.probe_world_batch_into(requests, results, counts);
    }
}

impl<O: Rage9NativeOps> GameBridge for Rage9Bridge<O> {
    fn test_actor(&mut self, command: TestActorCommand) -> Result<TestActorStatus, &'static str> {
        if !self.enforce_fiber_affinity() {
            return Err("Wrong fiber");
        }
        self.ops.test_actor(command)
    }

    fn reset_bench_stage(
        &mut self,
        anchor_pos: Option<[f32; 3]>,
        anchor_heading_deg: Option<f32>,
    ) -> Result<BenchStageAnchor, &'static str> {
        if !self.enforce_fiber_affinity() {
            return Err("Wrong fiber");
        }
        self.ops.reset_bench_stage(anchor_pos, anchor_heading_deg)
    }

    fn capabilities(&self) -> BridgeCapabilities {
        self.ops.capabilities()
    }

    fn take_op_report(&mut self) -> OpReport {
        if self.ops.take_deferred_outfit_failure() {
            self.op_report.record(BridgeOp::OutfitRestore, OpOutcome::Failed);
        }
        self.op_report.take()
    }

    fn can_restore_game_state(&self) -> bool {
        self.check_fiber_affinity()
    }

    fn has_pending_scene_releases(&self) -> bool {
        self.ops.has_pending_scene_releases()
    }

    fn fiber_violations(&self) -> u64 {
        self.fiber_violations
    }

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
        if !self.enforce_fiber_affinity() {
            out.clear_in_place();
            return;
        }
        self.ops.capture_snapshot(tick, out);
        self.world_perception_scanner.observe_world(out);
        let mut backend = OpsProbeBackend(&self.ops);
        self.world_perception_scanner.sample_with_backend(
            &mut backend,
            tick,
            &out.actors,
            &mut out.world_perception,
        );
        self.known_generations.clear();
        for actor in &out.actors {
            self.known_generations
                .insert(actor.handle.raw, actor.handle.gen);
        }
        for vehicle in &out.vehicles {
            self.known_generations
                .insert(vehicle.handle.raw, vehicle.handle.gen);
        }
        self.ops.retire_recycled_body_slots(&self.known_generations);
        for (&dict, status) in &mut self.dict_states {
            *status = self.ops.anim_dict_status(dict);
        }
    }

    fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32 {
        if !self.enforce_fiber_affinity() {
            return u32::try_from(cmds.len()).unwrap_or(u32::MAX);
        }

        self.ops.begin_command_batch(tick);

        let mut dropped = 0u32;
        let mut touched_no_collision_pairs: Vec<(EntityHandle, EntityHandle)> = Vec::new();

        for (index, stamped) in cmds.iter().enumerate() {
            if let SceneCommand::SetPairwiseNoCollision { a, b, .. } = &stamped.command {
                touched_no_collision_pairs.push(Self::canonical_pair(*a, *b));
            }
            if self.defer_release_if_needed(&stamped.command) {
                continue;
            }
            self.garment_state_is_record = BridgeOp::is_garment_action_record(cmds, index);
            match stamped.command.domain() {
                CommandDomain::Anim => self.exec_anim_domain(&stamped.command, &mut dropped),
                CommandDomain::Ped => self.exec_ped_domain(&stamped.command, &mut dropped),
                CommandDomain::Entity => self.exec_entity_domain(&stamped.command, &mut dropped),
                CommandDomain::Vehicle => self.exec_vehicle_domain(&stamped.command, &mut dropped),
                CommandDomain::Economy => self.exec_economy_domain(&stamped.command),
                CommandDomain::CameraInput => self.exec_camera_input_domain(
                    stamped.issued_tick,
                    &stamped.command,
                    &mut dropped,
                ),
                CommandDomain::WorldFx => self.exec_world_fx_domain(&stamped.command, &mut dropped),
                CommandDomain::Events => {
                    self.exec_events_domain(tick, &stamped.command, &mut dropped)
                }
                CommandDomain::Native => self.exec_native_domain(&stamped.command),
                CommandDomain::MenuUi => self.exec_menu_ui_domain(&stamped.command, &mut dropped),
            }
        }

        // Re-apply persistent per-frame RAGE invariants (e.g., pairwise `thisFrameOnly=true`
        // no-collision) for any active pairs not already issued in this tick's command batch.
        self.reapply_frame_invariants_excluding(&touched_no_collision_pairs);
        self.garment_state_is_record = false;
        // Publish accumulated skeleton overrides cleanly ONCE at the end of `execute_commands`.
        self.ops.end_command_batch(tick);

        dropped
    }

    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
        if !self.check_fiber_affinity() {
            return AnimDictStatus::Unloaded;
        }
        self.dict_states
            .get(&dict)
            .copied()
            .unwrap_or_else(|| self.ops.anim_dict_status(dict))
    }

    fn stream_resource_status(
        &self,
        kind: StreamResourceKind,
        hash: u64,
    ) -> StreamResourceStatus {
        if !self.check_fiber_affinity() {
            return AnimDictStatus::Unloaded;
        }
        match kind {
            StreamResourceKind::AnimDict => self.anim_dict_status(hash),
            StreamResourceKind::Model | StreamResourceKind::PtfxAsset => {
                self.ops.stream_resource_status(kind, hash)
            }
        }
    }

    fn resolve_actor_native_binding(&self, actor: EntityHandle) -> Option<(u64, u64)> {
        if !self.check_fiber_affinity() {
            return None;
        }
        self.ops.resolve_actor_native_binding(actor)
    }

    fn discard_appearance_snapshot(&mut self, actor: EntityHandle, scene: SceneInstanceId) {
        if !self.enforce_fiber_affinity() {
            return;
        }
        if let Some(Some(handle)) = self.outfit_pool.remove(&(actor, scene)) {
            let _ = self.ops.free_outfit_snapshot(handle);
        }
    }

    fn discard_actor_scene_state(&mut self, actor: EntityHandle) {
        if self.enforce_fiber_affinity()
            && self.known_generations.get(&actor.raw).is_none_or(|&gen| gen == actor.gen)
        {
            self.ops.forget_vanished_actor(actor);
        }
    }

    fn streamed_texture_status(&self, id: u32) -> Option<StreamedTextureStatus> {
        if !self.check_fiber_affinity() {
            return None;
        }
        self.ops.streamed_texture_status(id)
    }

    fn body_slot_transaction(&mut self, target: BodyBinding, command: BodySlotCommand)
        -> Result<BodySlotStatus, BodySlotError>
    {
        if !self.enforce_fiber_affinity() {
            return Err(BodySlotError::Unavailable);
        }
        self.ops.retire_recycled_body_slots(&self.known_generations);
        let actor = target.actor;
        if !actor.is_valid() || actor.gen == 0 {
            return Err(BodySlotError::StaleActor);
        }
        match self.known_generations.get(&actor.raw) {
            Some(&generation) if generation != actor.gen => return Err(BodySlotError::OwnerChanged),
            None if !matches!(command, BodySlotCommand::Restore | BodySlotCommand::Poll)
                || !self.ops.owns_body_transaction(target) => return Err(BodySlotError::StaleActor),
            _ => {}
        }
        let witness = match command {
            BodySlotCommand::Begin(src) | BodySlotCommand::Change(src) => Some(src.witness.actor),
            BodySlotCommand::BeginPrepared(_, w) | BodySlotCommand::ChangePrepared(_, w) => Some(w.actor),
            BodySlotCommand::Poll | BodySlotCommand::Restore => None,
        };
        if let Some(witness) = witness {
            if !witness.is_valid() || witness.gen == 0
                || self.known_generations.get(&witness.raw) != Some(&witness.gen)
            {
                return Err(BodySlotError::StaleActor);
            }
        }
        self.ops.body_slot_transaction(target, command)
    }

    fn rendered_body_slots(&self, actor: EntityHandle) -> Result<RenderedBodySlots, &'static str> {
        if !self.check_fiber_affinity() || !actor.is_valid() || actor.gen == 0
            || self.known_generations.get(&actor.raw) != Some(&actor.gen)
        {
            return Err("binding");
        }
        self.ops.rendered_body_slots(actor)
    }

    fn capture_exact_outfit(&self, actor: EntityHandle) -> Option<(u64, ExactOutfit)> {
        if !self.check_fiber_affinity() || !actor.is_valid()
            || self.known_generations.get(&actor.raw) != Some(&actor.gen)
        {
            return None;
        }
        self.ops.capture_exact_outfit(actor)
    }

    fn fitting_clothing_count(&self, actor: EntityHandle, owner: u64) -> Option<usize> {
        if !self.check_fiber_affinity() || !actor.is_valid()
            || self.known_generations.get(&actor.raw) != Some(&actor.gen)
        {
            return None;
        }
        self.ops.fitting_clothing_count(actor, owner)
    }

    fn remove_fitting_clothing(&mut self, actor: EntityHandle, owner: u64, original: &ExactOutfit) -> bool {
        self.enforce_fiber_affinity() && actor.is_valid()
            && self.known_generations.get(&actor.raw) == Some(&actor.gen)
            && self.ops.remove_fitting_clothing(actor, owner, original)
    }

    fn exact_coat_ready(&self, actor: EntityHandle, owner: u64) -> bool {
        self.check_fiber_affinity() && actor.is_valid()
            && self.known_generations.get(&actor.raw) == Some(&actor.gen)
            && self.ops.exact_coat_ready(actor, owner)
    }

    fn remove_exact_coat(&mut self, actor: EntityHandle, owner: u64) -> bool {
        self.enforce_fiber_affinity() && actor.is_valid()
            && self.known_generations.get(&actor.raw) == Some(&actor.gen)
            && self.ops.remove_exact_coat(actor, owner)
    }

    fn restore_exact_outfit(&mut self, actor: EntityHandle, owner: u64, outfit: &ExactOutfit) -> bool {
        self.enforce_fiber_affinity() && actor.is_valid()
            && self.known_generations.get(&actor.raw) == Some(&actor.gen)
            && self.ops.restore_exact_outfit(actor, owner, outfit)
    }

    fn probe_outfit_capture(&self, actor: EntityHandle, single_player_safe: bool) -> Result<usize, &'static str> {
        if !single_player_safe || !self.check_fiber_affinity() {
            return Err("gate");
        }
        if !actor.is_valid() || self.known_generations.get(&actor.raw) != Some(&actor.gen) {
            return Err("binding");
        }
        self.ops.probe_outfit_capture(actor, single_player_safe)
    }

    fn actor_owner_matches(&self, actor: EntityHandle, owner: u64) -> Option<bool> {
        if !self.check_fiber_affinity() {
            return None;
        }
        self.ops.actor_owner_matches(actor, owner)
    }

    fn drain_inbound_events(&mut self) -> Vec<InterceptedGameEvent> {
        if !self.enforce_fiber_affinity() {
            return Vec::new();
        }
        core::mem::take(&mut self.inbound_events)
    }

    fn drain_completed_prompts(&mut self) -> Vec<u64> {
        if !self.enforce_fiber_affinity() {
            return Vec::new();
        }
        self.ops.drain_completed_prompts()
    }

    fn raycast_surface(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        ignore: &[EntityHandle],
    ) -> Option<SurfaceHit> {
        if !self.check_fiber_affinity() {
            return None;
        }
        self.ops.raycast_surface(origin, dir, max_dist, ignore)
    }

    fn observe_capture_pose(&self, query: &PoseQuery) -> Option<ObservedPose> {
        if !self.check_fiber_affinity()
            || self.known_generations.get(&query.player.raw) != Some(&query.player.gen)
            || self.known_generations.get(&query.target.raw) != Some(&query.target.gen)
        {
            return None;
        }
        self.ops.observe_capture_pose(query)
    }

    fn observe_capture_rig(&self, query: &PoseQuery, bindings: &mut RigBindings) -> Option<RigSample> {
        if !self.check_fiber_affinity()
            || self.known_generations.get(&query.player.raw) != Some(&query.player.gen)
            || self.known_generations.get(&query.target.raw) != Some(&query.target.gen)
        {
            return None;
        }
        self.ops.observe_capture_rig(query, bindings)
    }

    fn capture_fault_counters(&self) -> Option<ProbeCounters> {
        self.ops.capture_fault_counters()
    }

    fn observe_fixed_box(&self, raw: u32) -> Option<ObservedBox> {
        if !self.check_fiber_affinity() {
            return None;
        }
        self.ops.observe_fixed_box(raw)
    }

    fn probe_world_batch(&self, requests: &[WorldProbeRequest]) -> Vec<Option<WorldProbeHit>> {
        if !self.check_fiber_affinity() {
            return vec![None; requests.len()];
        }
        self.ops.probe_world_batch(requests)
    }

    fn probe_world_batch_into(
        &self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
        counts: &mut WorldProbeCounts,
    ) {
        if !self.check_fiber_affinity() {
            results.fill(None);
            counts.failed += requests.len();
            return;
        }
        self.ops.probe_world_batch_into(requests, results, counts);
    }

    fn check_spatial_clearance(
        &self,
        origin: [f32; 3],
        radius_m: f32,
        max_slope_deg: f32,
        ignore: &[EntityHandle],
    ) -> SpatialClearance {
        if !self.check_fiber_affinity() {
            return SpatialClearance {
                clear: false,
                ground_slope_deg: 90.0,
                obstruction_dist_m: None,
            };
        }
        let r = radius_m.max(0.0);
        let ground_offsets = [[0.0, 0.0], [r, 0.0], [-r, 0.0], [0.0, r], [0.0, -r]];

        let mut any_missing_ground = false;
        let mut worst_slope_deg = 0.0f32;

        for [dx, dy] in ground_offsets {
            if let Some(hit) = self.ops.raycast_surface(
                [origin[0] + dx, origin[1] + dy, origin[2] + 1.0],
                [0.0, 0.0, -1.0],
                3.0,
                ignore,
            ) {
                let slope = Self::slope_deg_from_normal(hit.normal);
                if slope > worst_slope_deg {
                    worst_slope_deg = slope;
                }
            } else {
                any_missing_ground = true;
                worst_slope_deg = 90.0;
            }
        }

        let mut min_obstruction_dist: Option<f32> = None;
        if r > 0.0 {
            let lateral_dirs = [
                [1.0, 0.0, 0.0],
                [-1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0],
            ];
            let probe_origin = [origin[0], origin[1], origin[2] + 0.9];
            for dir in lateral_dirs {
                if let Some(hit) = self.ops.raycast_surface(probe_origin, dir, r, ignore) {
                    min_obstruction_dist = Some(match min_obstruction_dist {
                        Some(prev) => prev.min(hit.distance),
                        None => hit.distance,
                    });
                }
            }
        }

        let clear =
            !any_missing_ground && worst_slope_deg <= max_slope_deg && min_obstruction_dist.is_none();

        SpatialClearance {
            clear,
            ground_slope_deg: worst_slope_deg,
            obstruction_dist_m: min_obstruction_dist,
        }
    }

    fn is_online_session_active(&mut self) -> bool {
        if !self.check_fiber_affinity() {
            return false;
        }
        self.ops.is_online_session_active()
    }

    fn probe_session(&mut self) -> SessionProbe {
        if !self.check_fiber_affinity() {
            // Off the script fiber no native can be asked, so nothing is proved.
            return SessionProbe::Unknown;
        }
        self.ops.probe_session()
    }

    fn backend_mode_label(&self) -> &'static str {
        self.ops.backend_mode_label()
    }

    fn invoke_live_native(
        &mut self,
        name_or_hash: &str,
        args: &[LiveNativeArg],
    ) -> LiveNativeCallResult {
        if !self.check_fiber_affinity() {
            return LiveNativeCallResult {
                ok: false,
                native_name: name_or_hash.to_string(),
                error: Some("called off bound script fiber".into()),
                ..LiveNativeCallResult::default()
            };
        }
        self.ops.invoke_live_native(name_or_hash, args)
    }

    fn recent_native_traces(&self, limit: usize) -> Vec<LiveNativeTraceEntry> {
        self.ops.recent_native_traces(limit)
    }

    fn inspect_live_skeleton(
        &mut self,
        actor_raw: u32,
        set_write_enabled: Option<bool>,
    ) -> LiveSkeletonInspectResult {
        if !self.check_fiber_affinity() {
            return LiveSkeletonInspectResult {
                ok: false,
                error: Some("called off bound script fiber".into()),
                ..LiveSkeletonInspectResult::default()
            };
        }
        self.ops
            .inspect_live_skeleton(actor_raw, set_write_enabled)
    }

    fn export_rig_calibration(
        &mut self,
        actor_raw: u32,
        prop_models: &[String],
    ) -> Result<RigCalibration, String> {
        if !self.check_fiber_affinity() {
            return Err("called off bound script fiber".into());
        }
        self.ops.export_rig_calibration(actor_raw, prop_models)
    }

    fn capture_world_perception(
        &mut self,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &mut backlot_bridge::WorldPerceptionSnapshot,
    ) {
        if !self.check_fiber_affinity() {
            out.clear_in_place();
            return;
        }
        let mut backend = OpsProbeBackend(&self.ops);
        self.world_perception_scanner
            .sample_with_backend(&mut backend, tick, actors, out);
    }
}

#[cfg(test)]
mod tests {
    use backlot_bridge::{hash_canonical_str, LimbSlot, SkeletonMetrics, TransformPod};

    use super::*;

    fn stamp(command: SceneCommand) -> StampedCommand {
        StampedCommand {
            issued_tick: 1,
            command,
        }
    }

    #[test]
    fn streaming_release_forwards_only_first_request_and_last_release() {
        for kind in [
            StreamResourceKind::AnimDict,
            StreamResourceKind::Model,
            StreamResourceKind::PtfxAsset,
        ] {
            let mut ops = Win32Rage9Ops::new_stub_fallback();
            ops.release_stream_asset(kind, 1);
            assert!(ops.inner.recorded_calls().is_empty());
            ops.request_stream_asset(kind, 1, Some("test"));
            ops.request_stream_asset(kind, 1, None);
            assert_eq!(ops.stream_ledger.refs(kind, 1), 2);
            ops.release_stream_asset(kind, 1);
            assert_eq!(ops.stream_ledger.refs(kind, 1), 1);
            assert_eq!(ops.inner.recorded_calls().len(), 1);
            assert_eq!(ops.inner.stream_ledger.refs(kind, 1), 1);
            ops.release_stream_asset(kind, 1);
            ops.release_stream_asset(kind, 1);
            assert_eq!(ops.inner.recorded_calls().len(), 2);
            assert!(ops.inner.stream_ledger.is_empty());
            assert!(ops.stream_ledger.is_empty());
            assert_eq!(ops.stream_ledger.unmatched_releases(), 2);
            assert_eq!(ops.inner.stream_ledger.unmatched_releases(), 0);
        }
    }

    #[test]
    fn exhaustive_command_dispatch_including_cinematic_camera() {
        let mut bridge = Rage9Bridge::default();
        let a = bridge
            .ops_mut()
            .spawn_actor(101, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = bridge.ops_mut().spawn_actor(
            202,
            TransformPod {
                position: [0.0, 1.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut snap = WorldSnapshot::with_capacity(8, 0, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        let dict = hash_canonical_str("test_pack:dict");
        let clip = hash_canonical_str("test_pack:clip");
        let mask = hash_canonical_str("upper_body");
        let expr = hash_canonical_str("focused");
        let cue = hash_canonical_str("sfx_step");
        let tag = hash_canonical_str("alert");
        let cam_preset = hash_canonical_str("over_shoulder");
        let scene_id = 42;

        let cmds = vec![
            stamp(SceneCommand::RequestAnimDict { dict }),
            stamp(SceneCommand::SnapshotActorAppearance {
                actor: a,
                scene: scene_id,
            }),
            stamp(SceneCommand::SetPairwiseNoCollision {
                a,
                b,
                suppress: true,
            }),
            stamp(SceneCommand::SetAmbientAiLock {
                actor: a,
                locked: true,
            }),
            stamp(SceneCommand::ReserveAnchor {
                anchor_id: 7,
                scene: Some(scene_id),
            }),
            stamp(SceneCommand::NavigateToAnchor {
                actor: a,
                target_world: [1.0, 2.0, 0.0],
                heading_rad: 0.5,
                stop_radius_m: 0.2,
                speed_mps: 1.4,
            }),
            stamp(SceneCommand::CancelNavigation { actor: a }),
            stamp(SceneCommand::PlayLayeredClip {
                actor: a,
                dict,
                clip,
                bone_mask: mask,
                blend_in_sec: 0.2,
                blend_out_sec: 0.2,
                rate: 1.0,
                phase: 0.0,
                additive: true,
                locomotion_exit_hint: [0.0, 0.0, 0.0],
            }),
            stamp(SceneCommand::SetTwoBoneIkPin {
                actor: a,
                limb: LimbSlot::RightHand,
                target_world: [0.2, 0.4, 1.1],
                pole_world: [0.3, 0.1, 1.0],
                weight: 0.9,
            }),
            stamp(SceneCommand::SetSixDofEffector {
                actor: a,
                source_bone_id: 57005,
                source_offset_local: [0.0, 0.0, 0.0],
                source_rot_local: [0.0, 0.0, 0.0, 1.0],
                target_world: [0.2, 0.4, 1.1],
                target_rot: Some([0.0, 0.0, 0.0, 1.0]),
                position_weight: 0.9,
                orientation_weight: 0.8,
                align_mode: 1,
            }),
            stamp(SceneCommand::SetPelvisOffset {
                actor: a,
                delta_world: [0.0, 0.0, -0.05],
                weight: 1.0,
            }),
            stamp(SceneCommand::SetEuphoriaStiffness {
                actor: b,
                body_part_mask: 0x0F,
                stiffness: 0.75,
                damping: 0.4,
            }),
            stamp(SceneCommand::SetGazeTarget {
                actor: a,
                target_world: [0.0, 1.0, 1.6],
                weight: 1.0,
            }),
            stamp(SceneCommand::SetFacialExpression {
                actor: a,
                expression: expr,
                weight: 0.6,
            }),
            stamp(SceneCommand::SetPlaybackRate {
                actor: a,
                bone_mask: mask,
                rate: 1.15,
            }),
            stamp(SceneCommand::TriggerNativeWitnessAlert {
                witness: b,
                subject: a,
                tag,
            }),
            stamp(SceneCommand::TriggerAudioCue {
                actor: a,
                cue,
                volume: 0.8,
            }),
            stamp(SceneCommand::SwapVariation {
                actor: a,
                slot: 3,
                drawable: 4,
                texture: 1,
            }),
            stamp(SceneCommand::SetCinematicCamera {
                scene: scene_id,
                preset: cam_preset,
                focus_world: [0.0, 0.5, 1.4],
                desired_offset: [1.2, -1.8, 0.4],
                fov_deg: 42.0,
                blend_sec: 0.5,
                spring_arm_collision: true,
            }),
            stamp(SceneCommand::StopLayeredClip {
                actor: a,
                bone_mask: mask,
                blend_out_sec: 0.25,
            }),
            stamp(SceneCommand::ClearCinematicCamera {
                scene: scene_id,
                blend_out_sec: 0.3,
            }),
            stamp(SceneCommand::RestoreActorAppearance {
                actor: a,
                scene: scene_id,
            }),
            stamp(SceneCommand::ReleaseAnimDict { dict }),
        ];

        assert_eq!(bridge.execute_commands(1, &cmds), 0);
        assert_eq!(bridge.active_camera_count(), 0);
        assert_eq!(bridge.active_outfit_count(), 0);
        assert_eq!(bridge.anim_dict_status(dict), AnimDictStatus::Unloaded);
        assert_eq!(bridge.ops().recorded_calls().len(), cmds.len());
        assert!(bridge.ops().active_cameras().is_empty());

        // Verify SetCinematicCamera tracks active camera before ClearCinematicCamera removes it.
        let set_cam = [StampedCommand {
            issued_tick: 2,
            command: SceneCommand::SetCinematicCamera {
                scene: scene_id,
                preset: cam_preset,
                focus_world: [0.0, 0.0, 1.0],
                desired_offset: [1.0, -1.0, 0.5],
                fov_deg: 40.0,
                blend_sec: 0.2,
                spring_arm_collision: false,
            },
        }];
        assert_eq!(bridge.execute_commands(2, &set_cam), 0);
        assert_eq!(bridge.active_camera_count(), 1);
        assert!(bridge.ops().active_cameras().contains_key(&scene_id));
    }

    #[test]
    fn stale_and_despawned_entity_handles_are_rejected_and_counted() {
        let mut bridge = Rage9Bridge::default();
        let a = bridge
            .ops_mut()
            .spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = bridge
            .ops_mut()
            .spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);

        let mut snap = WorldSnapshot::with_capacity(4, 0, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        // Recycle slot `b.raw` to generation 2 so old `b` (gen 1) is stale.
        let b_recycled = bridge.ops_mut().recycle_actor_slot(
            b.raw,
            2,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
        );
        // Despawn `a` entirely.
        assert!(bridge.ops_mut().despawn_actor(a));
        bridge.capture_snapshot(2, &mut snap);

        let stale_cmds = [
            stamp(SceneCommand::SetAmbientAiLock {
                actor: a,
                locked: true,
            }),
            stamp(SceneCommand::SetGazeTarget {
                actor: b,
                target_world: [0.0, 0.0, 1.5],
                weight: 1.0,
            }),
            stamp(SceneCommand::SetPairwiseNoCollision {
                a: b_recycled,
                b,
                suppress: true,
            }),
            stamp(SceneCommand::SetAmbientAiLock {
                actor: EntityHandle::INVALID,
                locked: false,
            }),
            stamp(SceneCommand::SetAmbientAiLock {
                actor: b_recycled,
                locked: true,
            }),
        ];

        let dropped = bridge.execute_commands(2, &stale_cmds);
        assert_eq!(dropped, 4);
        assert_eq!(bridge.ops().recorded_calls().len(), 1);
    }

    #[test]
    fn outfit_pool_zero_leak_snapshot_and_restore() {
        let mut bridge = Rage9Bridge::default();
        let actor = bridge
            .ops_mut()
            .spawn_actor(10, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);

        let mut snap = WorldSnapshot::with_capacity(2, 0, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        // Duplicate SnapshotActorAppearance for the same (actor, scene) allocates only once.
        let alloc_cmds = [
            stamp(SceneCommand::SnapshotActorAppearance { actor, scene: 100 }),
            stamp(SceneCommand::SnapshotActorAppearance { actor, scene: 100 }),
            stamp(SceneCommand::SnapshotActorAppearance { actor, scene: 200 }),
        ];
        assert_eq!(bridge.execute_commands(1, &alloc_cmds), 0);
        assert_eq!(bridge.active_outfit_count(), 2);
        assert_eq!(bridge.ops().active_outfits().len(), 2);

        let restore_cmds = [
            stamp(SceneCommand::RestoreActorAppearance { actor, scene: 100 }),
            stamp(SceneCommand::RestoreActorAppearance { actor, scene: 200 }),
        ];
        assert_eq!(bridge.execute_commands(2, &restore_cmds), 0);
        assert_eq!(bridge.active_outfit_count(), 0);
        assert!(bridge.ops().active_outfits().is_empty());

        // Lost backend state drops the first restore. Duplicate stops are idempotent.
        assert_eq!(bridge.execute_commands(3, &alloc_cmds[..1]), 0);
        let handle = bridge.outfit_pool[&(actor, 100)].unwrap();
        assert!(bridge.ops_mut().free_outfit_snapshot(handle));
        assert_eq!(bridge.execute_commands(4, &restore_cmds[..1]), 1);
        assert!(bridge.take_op_report().is_failed(BridgeOp::OutfitRestore));
        assert_eq!(bridge.execute_commands(5, &restore_cmds[..1]), 0);
        assert_eq!(bridge.active_outfit_count(), 0);
        assert!(bridge.ops().active_outfits().is_empty());
    }

    #[test]
    fn multi_probe_slope_and_obstruction_clearance_checks() {
        let mut bridge = Rage9Bridge::default();

        // Flat, unobstructed ground -> clear.
        let ok = bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.8, 25.0, &[]);
        assert!(ok.clear);
        assert!(ok.ground_slope_deg < 0.1);
        assert_eq!(ok.obstruction_dist_m, None);

        // Steep 45-degree ground slope -> fails slope threshold.
        bridge.ops_mut().set_ground_normal([0.0, 0.70710677, 0.70710677]);
        let steep = bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.8, 25.0, &[]);
        assert!(!steep.clear);
        assert!((steep.ground_slope_deg - 45.0).abs() < 0.1);

        // Reset to flat ground and place a lateral wall at +X = 0.45m.
        bridge.ops_mut().set_ground_normal([0.0, 0.0, 1.0]);
        bridge
            .ops_mut()
            .add_obstruction([0.45, -1.0, 0.0], [1.0, 1.0, 2.5], None);

        let blocked = bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.8, 25.0, &[]);
        assert!(!blocked.clear);
        assert!((blocked.obstruction_dist_m.unwrap() - 0.45).abs() < 1e-4);

        // Smaller radius (0.3m) fits inside the corridor without hitting the wall at 0.45m.
        let fits = bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.3, 25.0, &[]);
        assert!(fits.clear);
        assert_eq!(fits.obstruction_dist_m, None);

        // Missing ground voids fail clearance cleanly.
        bridge.ops_mut().clear_obstructions();
        bridge.ops_mut().set_ground_missing(true);
        let void_check = bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.8, 25.0, &[]);
        assert!(!void_check.clear);
        assert!((void_check.ground_slope_deg - 90.0).abs() < 1e-4);
    }

    #[test]
    fn script_fiber_thread_affinity_guard_drops_off_fiber_calls() {
        let mut bridge = Rage9Bridge::default();
        let actor = bridge
            .ops_mut()
            .spawn_actor(55, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut snap = WorldSnapshot::with_capacity(2, 0, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        bridge.bind_current_thread_as_script_fiber();
        assert_eq!(bridge.fiber_violations(), 0);

        let cmds = vec![
            stamp(SceneCommand::SetAmbientAiLock {
                actor,
                locked: true,
            }),
            stamp(SceneCommand::SetGazeTarget {
                actor,
                target_world: [0.0, 1.0, 1.5],
                weight: 1.0,
            }),
        ];

        // On-fiber execution succeeds.
        assert_eq!(bridge.execute_commands(1, &cmds), 0);
        assert_eq!(bridge.fiber_violations(), 0);
        assert_eq!(bridge.ops().recorded_calls().len(), 2);

        // Off-fiber execution drops all commands safely without panicking.
        let bridge = std::thread::spawn(move || {
            let mut b = bridge;
            let dropped = b.execute_commands(2, &cmds);
            assert_eq!(dropped, 2);
            assert_eq!(b.fiber_violations(), 1);
            assert_eq!(b.ops().recorded_calls().len(), 2);
            b
        })
        .join()
        .unwrap();

        assert_eq!(bridge.fiber_violations(), 1);
    }

    #[test]
    fn discarded_appearance_frees_only_the_exact_actor_scene_without_restore() {
        let mut bridge = Rage9Bridge::default();
        let mut spawn = |seed| bridge.ops_mut().spawn_actor(
            seed, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false,
        );
        let a = spawn(77);
        let b = spawn(88);
        bridge.capture_snapshot(1, &mut WorldSnapshot::default());
        for (actor, scene) in [(a, 11), (a, 12), (b, 11)] {
            assert_eq!(bridge.execute_commands(1, &[stamp(
                SceneCommand::SnapshotActorAppearance { actor, scene },
            )]), 0);
        }
        bridge.discard_appearance_snapshot(a, 11);
        bridge.discard_appearance_snapshot(a, 11);
        assert_eq!(bridge.active_outfit_count(), 2);
        let active = bridge.ops().active_outfits();
        assert_eq!(active.len(), 2);
        assert!(active.values().any(|v| *v == (a, 12)));
        assert!(active.values().any(|v| *v == (b, 11)));
        assert!(!bridge.ops().recorded_calls().iter().any(|call|
            matches!(call, RecordedNativeCall::RestoreOutfitSnapshot(_))));
    }

    #[test]
    fn despawned_actor_restore_frees_outfit_pool_handle_without_restoring() {
        let mut bridge = Rage9Bridge::default();
        let actor = bridge.ops_mut().spawn_actor(
            77,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut snap = WorldSnapshot::with_capacity(2, 0, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        let scene = 303;
        assert_eq!(
            bridge.execute_commands(
                1,
                &[stamp(SceneCommand::SnapshotActorAppearance { actor, scene })],
            ),
            0
        );
        assert_eq!(bridge.active_outfit_count(), 1);
        assert_eq!(bridge.ops().active_outfits().len(), 1);
        let expected_handle = OutfitPoolHandle(*bridge.ops().active_outfits().keys().next().unwrap());

        // Mid-scene despawn invalidates the ped before RestoreActorAppearance runs.
        assert!(bridge.ops_mut().despawn_actor(actor));
        bridge.capture_snapshot(2, &mut snap);

        let dropped = bridge.execute_commands(
            2,
            &[StampedCommand {
                issued_tick: 2,
                command: SceneCommand::RestoreActorAppearance { actor, scene },
            }],
        );
        assert_eq!(dropped, 1);
        assert_eq!(bridge.active_outfit_count(), 0);
        assert!(bridge.ops().active_outfits().is_empty());

        // Must invoke FreeOutfitSnapshot (releasing pooled memory) rather than RestoreOutfitSnapshot.
        assert!(bridge
            .ops()
            .recorded_calls()
            .contains(&RecordedNativeCall::FreeOutfitSnapshot(expected_handle)));
        assert!(!bridge
            .ops()
            .recorded_calls()
            .iter()
            .any(|call| matches!(call, RecordedNativeCall::RestoreOutfitSnapshot(_))));
    }

    #[test]
    fn strict_fiber_guard_blocks_unbound_and_off_fiber_bridge_calls() {
        let mut ops = StubNativeOps::default();
        let actor = ops.spawn_actor(
            88,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let dict = hash_canonical_str("strict:dict");
        ops.request_anim_dict(dict);
        let initial_calls = ops.recorded_calls().len();

        let mut bridge = Rage9Bridge::new_strict(ops);
        let mut snap = WorldSnapshot::with_capacity(4, 0, 0, 0);
        snap.tick = 99;
        snap.wanted_level = 3;

        // Unbound strict bridge fails closed across all GameBridge methods.
        bridge.capture_snapshot(1, &mut snap);
        assert_eq!(snap.tick, 0);
        assert_eq!(snap.wanted_level, 0);
        assert!(snap.actors.is_empty());
        assert_eq!(bridge.fiber_violations(), 1);

        let cmds = vec![stamp(SceneCommand::SetAmbientAiLock {
            actor,
            locked: true,
        })];
        assert_eq!(bridge.execute_commands(1, &cmds), 1);
        assert_eq!(bridge.fiber_violations(), 2);
        assert_eq!(bridge.ops().recorded_calls().len(), initial_calls);
        assert_eq!(bridge.anim_dict_status(dict), AnimDictStatus::Unloaded);
        assert_eq!(
            bridge.raycast_surface([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], 3.0, &[]),
            None
        );
        assert_eq!(
            bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.5, 25.0, &[]),
            SpatialClearance {
                clear: false,
                ground_slope_deg: 90.0,
                obstruction_dist_m: None,
            }
        );

        // Once bound, on-fiber calls succeed.
        bridge.bind_current_thread_as_script_fiber();
        bridge.capture_snapshot(2, &mut snap);
        assert_eq!(snap.tick, 2);
        assert_eq!(snap.actors.len(), 1);
        assert_eq!(bridge.execute_commands(2, &cmds), 0);
        assert_eq!(bridge.anim_dict_status(dict), AnimDictStatus::Loaded);
        assert!(bridge
            .raycast_surface([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], 3.0, &[])
            .is_some());
        assert!(bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.5, 25.0, &[]).clear);
        assert_eq!(bridge.fiber_violations(), 2);

        // Off-fiber thread is rejected across all guarded methods.
        let bridge = std::thread::spawn(move || {
            let mut b = bridge;
            let mut off_snap = WorldSnapshot::with_capacity(4, 0, 0, 0);
            off_snap.tick = 77;
            b.capture_snapshot(3, &mut off_snap);
            assert_eq!(off_snap.tick, 0);
            assert!(off_snap.actors.is_empty());
            assert_eq!(b.execute_commands(3, &cmds), 1);
            assert_eq!(b.anim_dict_status(dict), AnimDictStatus::Unloaded);
            assert_eq!(
                b.raycast_surface([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], 3.0, &[]),
                None
            );
            assert_eq!(
                b.check_spatial_clearance([0.0, 0.0, 0.0], 0.5, 25.0, &[]),
                SpatialClearance {
                    clear: false,
                    ground_slope_deg: 90.0,
                    obstruction_dist_m: None,
                }
            );
            assert_eq!(b.fiber_violations(), 4);
            b
        })
        .join()
        .unwrap();

        assert_eq!(bridge.fiber_violations(), 4);
    }

    #[test]
    fn stale_set_cinematic_camera_does_not_reenable_cleared_camera() {
        let mut bridge = Rage9Bridge::default();
        let preset = hash_canonical_str("camera_preset_close");
        let scene_id = 515;

        let make_set = |issued_tick| StampedCommand {
            issued_tick,
            command: SceneCommand::SetCinematicCamera {
                scene: scene_id,
                preset,
                focus_world: [0.0, 0.0, 1.2],
                desired_offset: [1.0, -1.5, 0.3],
                fov_deg: 45.0,
                blend_sec: 0.25,
                spring_arm_collision: true,
            },
        };

        // Lifecycle ClearCinematicCamera drains before PerFrame SetCinematicCamera on the same tick.
        let dropped = bridge.execute_commands(
            10,
            &[
                StampedCommand {
                    issued_tick: 10,
                    command: SceneCommand::ClearCinematicCamera {
                        scene: scene_id,
                        blend_out_sec: 0.3,
                    },
                },
                make_set(9),
                make_set(10),
            ],
        );
        assert_eq!(dropped, 2);
        assert_eq!(bridge.active_camera_count(), 0);
        assert!(bridge.ops().active_cameras().is_empty());

        // A strictly newer tick (> clear_tick) is allowed to activate a camera again.
        assert_eq!(bridge.execute_commands(11, &[make_set(11)]), 0);
        assert_eq!(bridge.active_camera_count(), 1);
        assert!(bridge.ops().active_cameras().contains_key(&scene_id));
    }

    #[test]
    fn stub_native_ops_populates_default_biped_bones_and_dispatches_pose_and_prop_commands() {
        let mut bridge = Rage9Bridge::default();
        let a = bridge.ops_mut().spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );

        let mut snap = WorldSnapshot::with_capacity(4, 32, 0, 0);
        bridge.capture_snapshot(1, &mut snap);
        assert_eq!(snap.actors.len(), 1);
        assert_eq!(snap.actors[0].bone_slice, (0, 22));
        assert_eq!(snap.bones_for(&snap.actors[0]).len(), 22);

        let overrides = vec![backlot_bridge::BonePoseOverride {
            bone_id: 57005,
            local_translation: Some([0.01, 0.02, 0.03]),
            local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
            local_scale: None,
            weight: 1.0,
        }];
        let cmds = [
            stamp(SceneCommand::ApplyBonePoseOverrides {
                actor: a,
                clip_hash: 101,
                bone_mask: 202,
                additive: true,
                weight: 1.0,
                overrides: overrides.clone(),
            }),
            stamp(SceneCommand::AttachProp {
                actor: a,
                scene: 55,
                prop_model_hash: 777,
                bone_id: 57005,
                offset_local: [0.05, 0.0, 0.0],
                rotation_local_euler_deg: [0.0, 90.0, 0.0],
            }),
            stamp(SceneCommand::DetachProp {
                actor: a,
                scene: 55,
                prop_model_hash: 777,
            }),
        ];

        assert_eq!(bridge.execute_commands(2, &cmds), 0);
        assert_eq!(bridge.ops().recorded_calls().len(), 3);
        assert!(matches!(
            &bridge.ops().recorded_calls()[0],
            RecordedNativeCall::ApplyBonePoseOverrides { actor, additive: true, .. } if *actor == a
        ));
        assert!(matches!(
            &bridge.ops().recorded_calls()[1],
            RecordedNativeCall::AttachProp { actor, bone_id: 57005, .. } if *actor == a
        ));
        assert!(matches!(
            &bridge.ops().recorded_calls()[2],
            RecordedNativeCall::DetachProp { actor, prop_model_hash: 777, .. } if *actor == a
        ));
    }

    #[test]
    fn x64_detour_relocates_rip_calls_and_restores_cleanly() {
        let code: [u8; 17] = [
            0x53,
            0x48, 0x83, 0xEC, 0x20,
            0x48, 0x8D, 0x05, 0x00, 0x01, 0x00, 0x00,
            0xE8, 0x40, 0x00, 0x00, 0x00,
        ];
        let target_addr = 0x7FF7_0010_0000u64;
        let hook_addr = 0x7FF8_0020_0000u64;
        let trampoline_addr = 0x7FF7_0012_0000u64;

        let patch = build_abs_jmp_detour(target_addr, hook_addr, &code, trampoline_addr).unwrap();
        assert_eq!(patch.stolen_len, 17);
        assert_eq!(patch.original_bytes, code);
        assert_eq!(&patch.patch_bytes[0..2], &[0xFF, 0x25]);
        assert_eq!(&patch.patch_bytes[14..17], &[0x90, 0x90, 0x90]);

        let relocated_lea_disp =
            i32::from_le_bytes(patch.trampoline_bytes[8..12].try_into().unwrap());
        let expected_lea_abs = target_addr + 12 + 0x100;
        let actual_lea_abs = (trampoline_addr + 12).wrapping_add_signed(relocated_lea_disp as i64);
        assert_eq!(actual_lea_abs, expected_lea_abs);
    }

    #[test]
    fn scr_native_call_context_and_day1_dumpers_work_offline() {
        let mut table = NativeHandlerTable::default();
        table.register(0xDEAD_BEEF, |ctx| {
            let a = ctx.arg_f32(0).unwrap_or(0.0);
            let b = ctx.arg_f32(1).unwrap_or(0.0);
            ctx.set_result_f32(a + b);
        });

        let mut ctx = ScrNativeCallContext::new();
        assert!(ctx.push_f32(1.5));
        assert!(ctx.push_f32(2.25));
        assert!(table.invoke(0xDEAD_BEEF, &mut ctx));
        assert!((ctx.result_f32() - 3.75).abs() < 1e-5);
        assert!(!table.invoke(0xBAD_C0DE, &mut ctx));

        let full_bones: Vec<SkeletonBoneDump> = backlot_bridge::RAGE9_BIPED_V1_BONES
            .iter()
            .enumerate()
            .map(|(idx, &(name, bone_id))| SkeletonBoneDump {
                bone_id,
                index: idx as u16,
                parent_index: if idx == 0 { -1 } else { 0 },
                name: name.into(),
            })
            .collect();
        let rig = SkeletonRigDump {
            schema_version: 1,
            rig_name: "rage9_biped_v1".into(),
            bones: full_bones,
        };
        assert!(validate_rig_dump_against_biped_v1(&rig).is_empty());

        let dir = std::env::temp_dir().join(format!(
            "backlot_native_dumper_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rig_path = dir.join("rig.json");
        write_skeleton_rig_dump(&rig_path, &rig).unwrap();
        assert!(rig_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_handler_table_resolves_via_crossmap_and_game_profiles() {
        let gta6 = GameTargetProfile::gta6_default();
        assert_eq!(gta6.game_id, "gta6");
        assert_eq!(gta6.engine_gen, "rage9");

        let mut rdr2 = GameTargetProfile::rdr2_testbed();
        assert_eq!(rdr2.game_id, "rdr2_testbed");
        assert_eq!(rdr2.engine_gen, "rage8");

        let mut cm = NativeCrossmap::new("rdr2_testbed", "1491.50");
        cm.insert(0x1111_2222_3333_4444, 0x9999_8888_7777_6666);
        rdr2.crossmap = Some(cm.clone());

        let mut table = NativeHandlerTable::default();
        table.register(0x9999_8888_7777_6666, |ctx| {
            let a = ctx.arg_u64(0).unwrap_or(0);
            ctx.set_result_u64(a + 42);
        });

        let mut ctx = ScrNativeCallContext::new();
        assert!(ctx.push_u64(8));
        assert!(table.invoke_canonical(&cm, 0x1111_2222_3333_4444, &mut ctx));
        assert_eq!(ctx.result_u64(), 50);
        assert!(!table.invoke_canonical(&cm, 0xDEAD, &mut ctx));
    }

    #[test]
    fn cr_skeleton_local_to_object_propagation_and_pod_roundtrip() {
        // Root at (1, 0, 0) rotated +90 deg around Z; child local at (1, 0, 0) -> world (1, 1, 0)
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let root_pod = TransformPod {
            position: [1.0, 0.0, 0.0],
            rotation: [0.0, 0.0, s, s],
        };
        let child_pod = TransformPod {
            position: [1.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        let grandchild_pod = TransformPod {
            position: [0.0, 2.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };

        let locals = vec![
            CrBoneMatrix3x4::from_transform_pod(root_pod),
            CrBoneMatrix3x4::from_transform_pod(child_pod),
            CrBoneMatrix3x4::from_transform_pod(grandchild_pod),
        ];
        let parents = [-1, 0, 1];
        let object = rebuild_object_matrices(&parents, &locals);
        assert_eq!(object.len(), 3);

        let root_out = object[0].to_transform_pod();
        assert!((root_out.position[0] - 1.0).abs() < 1e-5);
        assert!(root_out.position[1].abs() < 1e-5);
        assert!((root_out.rotation[2] - s).abs() < 1e-5);
        assert!((root_out.rotation[3] - s).abs() < 1e-5);

        let child_out = object[1].to_transform_pod();
        assert!((child_out.position[0] - 1.0).abs() < 1e-5);
        assert!((child_out.position[1] - 1.0).abs() < 1e-5);

        // Grandchild local +2Y rotated +90 deg around Z becomes -2X -> (1 - 2, 1, 0) = (-1, 1, 0)
        let grandchild_out = object[2].to_transform_pod();
        assert!((grandchild_out.position[0] - (-1.0)).abs() < 1e-5);
        assert!((grandchild_out.position[1] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn cr_skeleton_preserves_unmasked_physics_and_cloth_bones() {
        let driven = [9001u16];
        assert!(should_preserve_physics_bone("PH_L_Hand", &driven, 100));
        assert!(should_preserve_physics_bone("MH_Skirt_01", &driven, 101));
        assert!(should_preserve_physics_bone("CLOTH_Coat_L", &driven, 102));
        assert!(should_preserve_physics_bone("HAIR_Tail_01", &driven, 103));
        // Explicitly driven physics bone is NOT preserved
        assert!(!should_preserve_physics_bone("PH_R_Hand", &driven, 9001));
        // Standard skeletal bone is NOT preserved
        assert!(!should_preserve_physics_bone("SKEL_Spine3", &driven, 24818));
    }

    #[test]
    fn native_bridge_forwards_garment_cloth_colliders_and_euphoria_handoff() {
        let mut ops = StubNativeOps::default();
        let target = ops.spawn_actor(
            10,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );
        let source = ops.spawn_actor(
            11,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );
        let stale = EntityHandle::new(99, 1);

        let mut bridge = Rage9Bridge::new(ops);
        bridge.capture_snapshot(0, &mut WorldSnapshot::default());
        let capsules = vec![([0.0, 0.0, 1.0], [0.0, 0.2, 1.5], 0.14)];
        let bone_vels = vec![(24818u16, [1.2, 0.0, -0.3], [0.0, 0.5, 0.0])];

        let cmds = [
            stamp(SceneCommand::SetGarmentState {
                actor: target,
                slot: 2,
                state: 1,
                drawable: 44,
                texture: 3,
                thickness_mm: 1.8,
            }),
            stamp(SceneCommand::InjectClothColliders {
                target_actor: target,
                source_actor: source,
                capsules: capsules.clone(),
            }),
            stamp(SceneCommand::InjectClothColliders {
                target_actor: target,
                source_actor: stale,
                capsules,
            }),
            stamp(SceneCommand::SetEuphoriaVelocityHandoff {
                actor: target,
                stiffness: 0.85,
                bone_velocities: bone_vels.clone(),
            }),
        ];

        let dropped = bridge.execute_commands(1, &cmds);
        assert_eq!(dropped, 1);

        let calls = bridge.ops().recorded_calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[0],
            RecordedNativeCall::SetGarmentState {
                actor: target,
                slot: 2,
                state: 1,
                drawable: 44,
                texture: 3,
                thickness_mm: 1.8,
            }
        );
        assert_eq!(
            calls[1],
            RecordedNativeCall::InjectClothColliders {
                target_actor: target,
                source_actor: source,
                capsules: vec![ClothColliderCapsule {
                    start_world: [0.0, 0.0, 1.0],
                    end_world: [0.0, 0.2, 1.5],
                    radius_m: 0.14,
                }],
            }
        );
        assert_eq!(
            calls[2],
            RecordedNativeCall::SetEuphoriaVelocityHandoff {
                actor: target,
                stiffness: 0.85,
                bone_velocities: bone_vels,
            }
        );

        assert_eq!(RDR2_TESTBED_SIGNATURE_CHAINS.len(), 17);
        assert_eq!(RAGE9_SIGNATURE_CHAINS.len(), 19);
    }

    #[test]
    fn cr_skeleton_write_batch_splits_body_from_facial_and_helper_passes() {
        let mut batch = CrSkeletonWriteBatch::new();
        assert!(batch.is_empty());

        let m_body = CrBoneMatrix3x4::from_transform_pod(TransformPod {
            position: [0.0, 0.0, 0.95],
            rotation: [0.0, 0.0, 0.0, 1.0],
        });
        let m_facial = CrBoneMatrix3x4::from_transform_pod(TransformPod {
            position: [0.0, -0.05, 0.02],
            rotation: [0.0, 0.0, 0.0, 1.0],
        });
        let m_mh = CrBoneMatrix3x4::from_transform_pod(TransformPod {
            position: [0.02, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        });

        batch.push(11816, Some("SKEL_Pelvis"), m_body);
        batch.push(50001, Some("FACIAL_jaw"), m_facial);
        batch.push(50002, Some("MH_L_Elbow"), m_mh);
        batch.push(24818, None, m_body);

        assert!(!batch.is_empty());
        assert_eq!(
            batch.writes_for_pass(CrSkeletonPassOrder::PostAnimPreSkinning),
            &[(11816, m_body), (24818, m_body)]
        );
        assert_eq!(
            batch.writes_for_pass(CrSkeletonPassOrder::PostFacialAndHelper),
            &[(50001, m_facial), (50002, m_mh)]
        );
    }

    #[test]
    fn derive_skeleton_metrics_from_cr_skeleton_handles_085_and_115_scales() {
        let root = TransformPod {
            position: [5.0, -3.0, 1.0],
            rotation: [0.0, 0.0, 0.3826834, 0.9238795], // 45 deg yaw
        };
        let avg = SkeletonMetrics::preset_average();
        let rest_local = default_biped_bones(TransformPod::IDENTITY, avg);

        let build_view = |scale: f32| -> CrSkeletonPoseView {
            let mut bone_ids = Vec::with_capacity(rest_local.len());
            let mut object_matrices = Vec::with_capacity(rest_local.len());
            for &(id, tf) in &rest_local {
                bone_ids.push(id);
                let scaled = TransformPod {
                    position: [
                        tf.position[0] * scale,
                        tf.position[1] * scale,
                        tf.position[2] * scale,
                    ],
                    rotation: tf.rotation,
                };
                object_matrices.push(CrBoneMatrix3x4::from_transform_pod(scaled));
            }
            CrSkeletonPoseView {
                bone_count: bone_ids.len(),
                parent_indices: vec![-1; bone_ids.len()],
                local_matrices: Vec::new(),
                object_matrices,
                bone_ids,
            }
        };

        let m_085 = derive_skeleton_metrics_from_cr_skeleton(&build_view(0.85), root);
        let m_100 = derive_skeleton_metrics_from_cr_skeleton(&build_view(1.00), root);
        let m_115 = derive_skeleton_metrics_from_cr_skeleton(&build_view(1.15), root);

        assert!(m_085.pelvis_height_mm < m_100.pelvis_height_mm);
        assert!(m_100.pelvis_height_mm < m_115.pelvis_height_mm);
        assert!(m_085.shoulder_height_mm < m_100.shoulder_height_mm);
        assert!(m_100.shoulder_height_mm < m_115.shoulder_height_mm);
        assert_ne!(m_085.hash, m_100.hash);
        assert_ne!(m_100.hash, m_115.hash);
    }

    #[test]
    fn reconcile_root_motion_clamps_capsule_offset_and_conserves_world_position() {
        let entity = TransformPod {
            position: [10.0, 20.0, 1.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };

        // Within capsule offset limit: entity unchanged, delta preserved.
        let (e1, r1) = reconcile_root_motion_with_entity_matrix(entity, [0.05, 0.05, 0.0], 0.20);
        assert_eq!(e1.position, entity.position);
        assert_eq!(r1, [0.05, 0.05, 0.0]);

        // Exceeding capsule offset limit: excess transferred to entity_world, residual <= max.
        let delta = [0.60, 0.0, 0.80]; // len = 1.0 m
        let max_off = 0.25;
        let (e2, r2) = reconcile_root_motion_with_entity_matrix(entity, delta, max_off);
        let r2_len = (r2[0] * r2[0] + r2[1] * r2[1] + r2[2] * r2[2]).sqrt();
        assert!((r2_len - max_off).abs() < 1e-5);
        for i in 0..3 {
            assert!(((e2.position[i] + r2[i]) - (entity.position[i] + delta[i])).abs() < 1e-5);
        }
    }

    #[test]
    fn set_first_person_head_visibility_dispatches_through_rage9_bridge() {
        let mut ops = StubNativeOps::default();
        let actor = ops.spawn_actor(
            77,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut bridge = Rage9Bridge::new(ops);
        bridge.bind_current_thread_as_script_fiber();
        bridge.capture_snapshot(0, &mut WorldSnapshot::default());
        let stale = EntityHandle::new(999, 1);

        let dropped = bridge.execute_commands(
            1,
            &[
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SetFirstPersonHeadVisibility {
                        actor,
                        visible: false,
                        near_clip_m: 0.025,
                    },
                },
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SetFirstPersonHeadVisibility {
                        actor: stale,
                        visible: true,
                        near_clip_m: 0.05,
                    },
                },
            ],
        );

        assert_eq!(dropped, 1);
        assert_eq!(
            bridge.ops().recorded_calls(),
            &[RecordedNativeCall::SetFirstPersonHeadVisibility {
                actor,
                visible: false,
                near_clip_m: 0.025,
            }]
        );
    }

    #[test]
    fn iced_detour_relocates_short_branches_multibyte_nop_and_avx() {
        // 0F 1F 44 00 00        nop dword ptr [rax+rax+0] (5 B)
        // EB 04                 jmp +4 -> target+11         (2 B)
        // 74 02                 je  +2 -> target+11         (2 B)
        // C5 F8 28 05 00 01 00 00 vmovaps xmm0, [rip+0x100] (8 B)
        let code: [u8; 17] = [
            0x0F, 0x1F, 0x44, 0x00, 0x00,
            0xEB, 0x04,
            0x74, 0x02,
            0xC5, 0xF8, 0x28, 0x05, 0x00, 0x01, 0x00, 0x00,
        ];
        let target_addr = 0x7FF7_0010_0000u64;
        let hook_addr = 0x7FF8_0020_0000u64;
        let trampoline_addr = 0x7FF7_0012_0000u64;

        let patch = build_abs_jmp_detour(target_addr, hook_addr, &code, trampoline_addr).unwrap();
        assert_eq!(patch.stolen_len, 17);
        assert!(patch.trampoline_bytes.len() > 17);

        // Decode relocated trampoline with iced-x86 and verify widened JMP/JCC targets & VMOVAPS target.
        let mut decoder = iced_x86::Decoder::with_ip(
            64,
            &patch.trampoline_bytes,
            trampoline_addr,
            iced_x86::DecoderOptions::NONE,
        );
        let mut decoded = Vec::new();
        while decoder.can_decode() {
            decoded.push(decoder.decode());
        }
        // Check widened JMP & JCC still target original target_addr + 11.
        assert_eq!(decoded[1].near_branch_target(), target_addr + 11);
        assert_eq!(decoded[2].near_branch_target(), target_addr + 11);
        // Check VMOVAPS RIP-rel operand still points to target_addr + 17 + 0x100.
        assert_eq!(decoded[3].ip_rel_memory_address(), target_addr + 17 + 0x100);
        // Trailing abs jump returns to target_addr + 17.
        assert!(patch.trampoline_bytes.ends_with(&encode_abs_jmp(target_addr + 17)));
    }

    #[test]
    #[allow(unsafe_code)]
    fn scr_context_abi_vector_writeback_and_string_arena_work() {
        assert_eq!(core::mem::size_of::<ScrVector3>(), 24);
        assert_eq!(core::mem::offset_of!(ScrNativeCallContext, orig_vectors), 0x20);
        assert_eq!(core::mem::offset_of!(ScrNativeCallContext, copy_vectors), 0x40);
        assert_eq!(core::mem::offset_of!(ScrNativeCallContext, arg_storage), 0x80);

        let mut ctx = ScrNativeCallContext::new();
        assert!(ctx.push_i32(-1));
        assert_eq!(ctx.arg_u64(0), Some(0xFFFF_FFFF));
        ctx.bind_storage_ptrs();
        assert_eq!(ctx.args, ctx.arg_storage.as_mut_ptr());
        assert_eq!(ctx.return_value, ctx.result_storage.as_mut_ptr());

        let mut out_vec = ScrVector3::default();
        ctx.orig_vectors[0] = &mut out_vec;
        ctx.copy_vectors[0] = [1.25, -2.5, 3.75, 0.0];
        ctx.data_count = 1;
        unsafe { ctx.copy_referenced_vectors_out() };
        assert_eq!(out_vec.to_array(), [1.25, -2.5, 3.75]);
        assert_eq!(ctx.data_count, 0);

        let mut arena = NativeStringArena::new(256);
        let p1 = arena.push_cstr("LITERAL_STRING");
        let big = "x".repeat(300);
        let p2 = arena.push_cstr(&big);
        assert_eq!(arena.chunk_count(), 2);
        // p1 remains valid even after forcing a second chunk allocation.
        let s1 = unsafe { core::ffi::CStr::from_ptr(p1).to_str().unwrap() };
        let s2 = unsafe { core::ffi::CStr::from_ptr(p2).to_str().unwrap() };
        assert_eq!(s1, "LITERAL_STRING");
        assert_eq!(s2.len(), 300);
        arena.reset();
        let p3 = arena.push_cstr("ok");
        assert_eq!(unsafe { core::ffi::CStr::from_ptr(p3).to_str().unwrap() }, "ok");
    }

    #[test]
    fn bone_map_mat34v_out_of_order_skeleton_and_basis_conversions_roundtrip() {
        // 1. RDR2 bone mapping + from_rig_dump name normalization
        let rdr2 = BoneIdMap::rdr2_rage8();
        assert_eq!(
            rdr2.to_engine(CanonicalBoneId(backlot_bridge::bones::SKEL_HEAD)),
            EngineBoneId(21030)
        );
        assert_eq!(
            rdr2.to_canonical(EngineBoneId(22798)),
            CanonicalBoneId(backlot_bridge::bones::SKEL_R_HAND)
        );
        let rdr2_dump = SkeletonRigDump {
            schema_version: 1,
            rig_name: "rdr2_biped".into(),
            bones: backlot_bridge::RAGE9_BIPED_V1_BONES
                .iter()
                .enumerate()
                .map(|(i, &(name, canon))| {
                    let eng = rdr2.to_engine(CanonicalBoneId(canon)).0;
                    let rdr2_name = if name == "SKEL_Neck_1" {
                        "SKEL_Neck1".to_string()
                    } else {
                        name.to_string()
                    };
                    SkeletonBoneDump {
                        bone_id: eng,
                        index: i as u16,
                        parent_index: if i == 0 { -1 } else { 0 },
                        name: rdr2_name,
                    }
                })
                .collect(),
        };
        assert!(validate_rig_dump_against_biped_v1(&rdr2_dump).len() > 15);
        assert!(validate_rig_dump_with_map(&rdr2_dump, &rdr2).is_empty());
        let auto_map = BoneIdMap::from_rig_dump(&rdr2_dump);
        assert_eq!(auto_map.mapped_count(), 22);

        // 2. RageMat34V (64B) <-> CrBoneMatrix3x4 (48B) exact roundtrip
        let tf = TransformPod::from_glam(
            glam::Vec3::new(1.5, -2.25, 0.75),
            glam::Quat::from_euler(glam::EulerRot::XYZ, 0.2, -0.4, 0.8),
        );
        let m3x4 = CrBoneMatrix3x4::from_transform_pod(tf);
        let mat34v = RageMat34V::from_bone_matrix_3x4(&m3x4);
        assert_eq!(core::mem::size_of::<RageMat34V>(), 64);
        let round = mat34v.to_bone_matrix_3x4().to_transform_pod();
        for i in 0..3 {
            assert!((round.position[i] - tf.position[i]).abs() < 1e-5);
        }
        assert!(round.rotation_quat().dot(tf.rotation_quat()).abs() > 0.9999);

        // 3. Out-of-order parent_indices in rebuild_object_matrices
        let locals = vec![
            CrBoneMatrix3x4::from_transform_pod(TransformPod {
                position: [0.0, 2.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            }),
            CrBoneMatrix3x4::from_transform_pod(TransformPod {
                position: [1.0, 0.0, 0.0],
                rotation: [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2],
            }),
        ];
        // Child at index 0 references parent at index 1!
        let objs = rebuild_object_matrices(&[1, -1], &locals);
        let child_world = objs[0].to_transform_pod();
        // +2Y rotated +90Z around (1,0,0) -> (-1, 0, 0)
        assert!((child_world.position[0] - (-1.0)).abs() < 1e-5);
        assert!(child_world.position[1].abs() < 1e-5);

        // 4. RDR2 FB_ / RB_ / SH_ / GC_ / CP_ prefixes
        assert!(is_post_facial_or_helper_bone("FB_Jaw"));
        assert!(is_post_facial_or_helper_bone("RB_L_ForearmRoll"));
        assert!(should_preserve_physics_bone("SH_Satchel", &[], 123));
        assert!(should_preserve_physics_bone("GC_HeelHeight", &[], 124));
        assert!(should_preserve_physics_bone("CP_Belly", &[], 125));

        // 5. Basis conversions
        assert!((backlot_heading_rad_to_rage_deg(0.0) - 180.0).abs() < 1e-4);
        assert!(rage_heading_deg_to_backlot_rad(180.0).abs() < 1e-4);
        assert!((backlot_heading_rad_to_rage_deg(core::f32::consts::FRAC_PI_2) - 270.0).abs() < 1e-4);
        let back_tf = rage_to_backlot_transform(tf);
        let restored = backlot_to_rage_transform(back_tf);
        assert!(restored.rotation_quat().dot(tf.rotation_quat()).abs() > 0.9999);
        let xyz = [15.0, -25.0, 40.0];
        let yxz = euler_xyz_deg_to_rage_yxz_deg(xyz);
        let xyz_back = rage_yxz_deg_to_euler_xyz_deg(yxz);
        for i in 0..3 {
            assert!((xyz[i] - xyz_back[i]).abs() < 1e-3);
        }
        let ground = rage_entity_coords_to_ground_root([1.0, 2.0, 3.0], 0.98);
        assert_eq!(ground_root_to_rage_entity_coords(ground, 0.98), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn event_pipeline_sniffer_anim_strings_and_new_bridge_commands_work() {
        let mut pipe = EventInterceptionPipeline::default();
        pipe.add_rule(EventInterceptionRule {
            rule_id: "drop_shocking".into(),
            priority: 10,
            source_filter: Some(EventSource::ShockingEventsAddEvent),
            event_type_hash: Some(0xAAAA_0001),
            target_actor: None,
            drop: true,
            rewrite_event_type: None,
        });
        pipe.add_rule(EventInterceptionRule {
            rule_id: "rewrite_dmg".into(),
            priority: 5,
            source_filter: Some(EventSource::PedIntelligenceAddEvent),
            event_type_hash: Some(0xBBBB_0002),
            target_actor: None,
            drop: false,
            rewrite_event_type: Some(0xCCCC_0003),
        });

        let ev_drop = InterceptedGameEvent {
            tick: 1,
            source: EventSource::ShockingEventsAddEvent,
            event_type_hash: 0xAAAA_0001,
            source_actor: None,
            target_actor: None,
            world_pos: [0.0; 3],
            radius_m: 10.0,
            payload_u64: 0,
        };
        assert_eq!(pipe.evaluate(&ev_drop), EventInterceptionDecision::Drop);

        let ev_rw = InterceptedGameEvent {
            source: EventSource::PedIntelligenceAddEvent,
            event_type_hash: 0xBBBB_0002,
            ..ev_drop.clone()
        };
        match pipe.evaluate(&ev_rw) {
            EventInterceptionDecision::Rewrite(r) => assert_eq!(r.event_type_hash, 0xCCCC_0003),
            other => panic!("expected Rewrite, got {other:?}"),
        }
        assert_eq!(pipe.stats().dropped, 1);
        assert_eq!(pipe.stats().rewritten, 1);

        let mut anims = AnimStringRegistry::default();
        let d_hash = anims.register_dict("script_amb@greet");
        let c_hash = anims.register_clip("wave_hello");
        assert_eq!(anims.dict_name(d_hash), Some("script_amb@greet"));
        assert_eq!(anims.clip_name(c_hash), Some("wave_hello"));

        let mut ops = StubNativeOps::default();
        let a = ops.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = ops.spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        let mut bridge = Rage9Bridge::new(ops);
        bridge.bind_current_thread_as_script_fiber();
        bridge.capture_snapshot(0, &mut WorldSnapshot::default());

        let dropped = bridge.execute_commands(
            1,
            &[
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SetPairwiseNoCollision {
                        a,
                        b,
                        suppress: true,
                    },
                },
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::InjectGameEvent {
                        event_hash: 0x1234_5678,
                        source_actor: Some(a),
                        target_actor: Some(b),
                        world_pos: [1.0, 2.0, 0.0],
                        radius_m: 12.0,
                    },
                },
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SyncNativePrompt {
                        prompt_id: 99,
                        control_action_hash: 0xDEADBEEF,
                        label: "Say Hello".into(),
                        mode: 2,
                        hold_ms: 400,
                        target_entity: Some(b),
                        group_id: 77,
                        tab_index: 1,
                        visible: true,
                        enabled: true,
                    },
                },
            ],
        );
        assert_eq!(dropped, 0);
        bridge.reapply_frame_invariants();
        let pairwise_calls = bridge
            .ops()
            .recorded_calls()
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    RecordedNativeCall::SetPairwiseNoCollision { suppress: true, .. }
                )
            })
            .count();
        assert_eq!(pairwise_calls, 2);
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_drives_live_scripthook_and_direct_rage_native_paths() {
        use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use std::sync::Mutex;

        static LAST_HASH: AtomicU64 = AtomicU64::new(0);
        static ONLINE_MOCK: AtomicBool = AtomicBool::new(false);
        static PROBE_MODE: AtomicU64 = AtomicU64::new(0);
        static SECOND_SLOT: AtomicU64 = AtomicU64::new(0);
        static ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static RET: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

        unsafe extern "C" fn sh_reg(_h: *mut core::ffi::c_void, _f: crate::scripthook_rdr2::ScriptMainFn) {}
        unsafe extern "C" fn sh_unreg(_h: *mut core::ffi::c_void) {}
        unsafe extern "C" fn sh_wait(_ms: u32) {}
        unsafe extern "C" fn sh_init(hash: u64) {
            LAST_HASH.store(hash, Ordering::SeqCst);
            if PROBE_MODE.load(Ordering::SeqCst) == 4 {
                RET[0].store(0, Ordering::SeqCst);
            }
            if let Ok(mut g) = ARGS.lock() {
                g.clear();
            }
        }
        unsafe extern "C" fn sh_push(arg: u64) {
            if let Ok(mut g) = ARGS.lock() {
                g.push(arg);
            }
        }
        unsafe extern "C" fn sh_call() -> *mut u64 {
            let h = LAST_HASH.load(Ordering::SeqCst);
            if SESSION_PROBE_NATIVES.contains(&h) {
                match PROBE_MODE.load(Ordering::SeqCst) {
                    1 => return core::ptr::null_mut(),
                    2 | 4 => return RET[0].as_ptr(),
                    3 => return SECOND_SLOT.as_ptr(),
                    5 => {
                        RET[0].store(7, Ordering::SeqCst);
                        return RET[0].as_ptr();
                    }
                    6 if h != rdr2_natives::NETWORK_IS_SESSION_STARTED => {
                        return core::ptr::null_mut();
                    }
                    _ => {}
                }
            }
            match h {
                rdr2_natives::GET_FRAME_COUNT => RET[0].store(42, Ordering::SeqCst),
                crate::rdr2_natives::PLAYER_PED_ID => {
                    RET[0].store(77, Ordering::SeqCst);
                }
                crate::rdr2_natives::DOES_ENTITY_EXIST => {
                    let exists = ARGS.lock().ok().and_then(|g| g.first().copied()) == Some(77);
                    RET[0].store(u64::from(exists), Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_FRAME_TIME => {
                    RET[0].store((1.0f32 / 60.0).to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_ENTITY_COORDS => {
                    RET[0].store(10.0f32.to_bits() as u64, Ordering::SeqCst);
                    RET[1].store(20.0f32.to_bits() as u64, Ordering::SeqCst);
                    RET[2].store(3.0f32.to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_ENTITY_HEADING => {
                    RET[0].store(90.0f32.to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_ENTITY_HEALTH | crate::rdr2_natives::GET_ENTITY_MAX_HEALTH => {
                    RET[0].store(100, Ordering::SeqCst);
                }
                crate::rdr2_natives::CREATE_CAM_WITH_PARAMS => {
                    RET[0].store(555, Ordering::SeqCst);
                }
                crate::rdr2_natives::NETWORK_IS_SESSION_STARTED => {
                    RET[0].store(u64::from(ONLINE_MOCK.load(Ordering::SeqCst)), Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_ENTITY_HEIGHT_ABOVE_GROUND => {
                    RET[0].store(u64::from(0.98f32.to_bits()), Ordering::SeqCst);
                }
                crate::rdr2_natives::MONEY_GET_CASH_BALANCE => {
                    RET[0].store(12_500, Ordering::SeqCst);
                }
                _ => {
                    RET[0].store(0, Ordering::SeqCst);
                }
            }
            RET[0].as_ptr()
        }

        let sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
        );
        let mut ops = Win32Rage9Ops::from_scripthook(sh);
        assert_eq!(ops.mode(), LiveBackendMode::ScriptHookRdr2);

        let mut snap = WorldSnapshot::with_capacity(8, 256, 4, 4);
        ops.capture_snapshot(1, &mut snap);
        assert_eq!(snap.player_handle, EntityHandle::new(77, 1));
        assert_eq!(snap.actors.len(), 1);
        assert!((snap.actors[0].root.position[0] - 10.0).abs() < 1e-3);
        assert!((snap.actors[0].root.position[2] - 2.02).abs() < 1e-3);
        assert_eq!(ops.adjust_cash_cents(500), 12_500);

        ONLINE_MOCK.store(false, Ordering::SeqCst);
        assert!(!ops.is_online_session_active());
        assert_eq!(ops.probe_session(), SessionProbe::SinglePlayer);
        let proof = SafetyGate::new(SafetyGate::LIVE_CONFIRM_PROBES);
        for _ in 0..SafetyGate::LIVE_CONFIRM_PROBES {
            proof.observe(ops.probe_session(), false);
        }
        assert!(proof.is_confirmed());
        // Null, retained canary, switched buffer, init-cleared slot, invalid BOOL.
        for mode in 1..=5 {
            PROBE_MODE.store(mode, Ordering::SeqCst);
            assert_eq!(ops.probe_session(), SessionProbe::Unknown, "mode {mode}");
            assert!(ops.is_online_session_active());
        }
        PROBE_MODE.store(6, Ordering::SeqCst);
        ONLINE_MOCK.store(true, Ordering::SeqCst);
        assert!(ops.is_online_session_active());
        assert_eq!(ops.probe_session(), SessionProbe::Online);
        PROBE_MODE.store(0, Ordering::SeqCst);
        ONLINE_MOCK.store(false, Ordering::SeqCst);

        ops.set_cinematic_camera(CinematicCameraParams {
            scene: 9,
            preset: 0,
            focus_world: [0.0, 0.0, 2.0],
            desired_offset: [0.0, -3.0, 1.0],
            fov_deg: 55.0,
            blend_sec: 0.2,
            spring_arm_collision: true,
        });
        assert_eq!(ops.active_cam_handles.get(&9), Some(&555));
        ops.clear_cinematic_camera(9, 0.2);
        assert!(!ops.active_cam_handles.contains_key(&9));

        // Verify DirectRage mode dispatch via LiveNativeHandlerTable + NativeCrossmap.
        unsafe extern "C" fn direct_online_handler(ctx: *mut ScrNativeCallContext) {
            let ctx = unsafe { &mut *ctx };
            ctx.set_result_u64(1);
        }
        let mut table = LiveNativeHandlerTable::new();
        table.register(0x1111_2222_3333_4444, direct_online_handler);
        let mut cm = NativeCrossmap::new("rdr2_testbed", "1491");
        cm.insert(
            crate::rdr2_natives::NETWORK_IS_SESSION_STARTED,
            0x1111_2222_3333_4444,
        );
        let mut direct_ops = Win32Rage9Ops::from_direct_natives(table, Some(cm), None, 0);
        assert_eq!(direct_ops.mode(), LiveBackendMode::DirectRage);
        assert!(direct_ops.is_online_session_active());
    }

    #[test]
    #[allow(unsafe_code)]
    fn session_probe_never_reads_unanswered_natives_as_single_player() {
        unsafe extern "C" fn unwritten(_: *mut ScrNativeCallContext) {}
        unsafe extern "C" fn invalid(ctx: *mut ScrNativeCallContext) {
            unsafe { &mut *ctx }.set_result_u64(17);
        }
        unsafe extern "C" fn writes_bool_zero(ctx: *mut ScrNativeCallContext) {
            unsafe { (*ctx).return_value.cast::<u32>().write(0) };
        }
        unsafe extern "C" fn answers_zero(ctx: *mut ScrNativeCallContext) {
            unsafe { &mut *ctx }.set_result_u64(0);
        }
        unsafe extern "C" fn answers_one(ctx: *mut ScrNativeCallContext) {
            unsafe { &mut *ctx }.set_result_u64(1);
        }

        // An empty table selects StubFallback. Keep DirectRage active without session handlers.
        let mut table = LiveNativeHandlerTable::new();
        table.register(rdr2_natives::GET_FRAME_COUNT, answers_zero);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        assert_eq!(ops.mode(), LiveBackendMode::DirectRage);
        assert!(ops.is_online_session_active());
        assert_eq!(ops.probe_session(), SessionProbe::Unknown);

        // A resolved handler must actually write a canonical BOOL.
        for handler in [unwritten as unsafe extern "C" fn(*mut ScrNativeCallContext), invalid] {
            let mut table = LiveNativeHandlerTable::new();
            for hash in SESSION_PROBE_NATIVES {
                table.register(hash, handler);
            }
            let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
            assert_eq!(ops.probe_session(), SessionProbe::Unknown);
        }

        // One of three answering is still not proof.
        let mut table = LiveNativeHandlerTable::new();
        table.register(crate::rdr2_natives::NETWORK_IS_SESSION_STARTED, answers_zero);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        assert_eq!(ops.probe_session(), SessionProbe::Unknown);

        // All three answering "no" is.
        let mut table = LiveNativeHandlerTable::new();
        for hash in SESSION_PROBE_NATIVES {
            table.register(hash, writes_bool_zero);
        }
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        assert_eq!(ops.probe_session(), SessionProbe::SinglePlayer);

        // Any "yes" wins, even when the others do not answer.
        let mut table = LiveNativeHandlerTable::new();
        table.register(crate::rdr2_natives::NETWORK_IS_IN_SESSION, answers_one);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        assert_eq!(ops.probe_session(), SessionProbe::Online);

        // Loaded but not attached proves nothing, and off the script fiber nothing can be asked.
        let mut stub = Win32Rage9Ops::new_stub_fallback();
        assert_eq!(stub.probe_session(), SessionProbe::Unknown);
        let mut strict = Rage9Bridge::new_strict(StubNativeOps::default());
        assert_eq!(GameBridge::probe_session(&mut strict), SessionProbe::Unknown);
        strict.bind_current_thread_as_script_fiber();
        assert_eq!(GameBridge::probe_session(&mut strict), SessionProbe::SinglePlayer);
    }

    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    #[test]
    #[allow(unsafe_code)]
    fn caught_session_probe_exception_invalidates_even_a_written_zero() {
        unsafe extern "C" fn fault(ctx: *mut ScrNativeCallContext) {
            #[link(name = "kernel32")]
            extern "system" {
                fn RaiseException(code: u32, flags: u32, count: u32, args: *const usize);
            }
            unsafe {
                (*ctx).set_result_u64(0);
                RaiseException(0xC000_0005, 0, 0, core::ptr::null());
            }
        }
        let mut table = LiveNativeHandlerTable::new();
        for hash in SESSION_PROBE_NATIVES {
            table.register(hash, fault);
        }
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        assert_eq!(ops.probe_session(), SessionProbe::Unknown);
    }

    #[test]
    #[allow(unsafe_code)]
    fn bound_safety_gate_refuses_natives_until_confirmed_and_after_a_trip() {
        use std::sync::atomic::{AtomicU32, Ordering};

        static OTHER_CALLS: AtomicU32 = AtomicU32::new(0);
        static GATE: SafetyGate = SafetyGate::new(2);

        unsafe extern "C" fn answers_zero(ctx: *mut ScrNativeCallContext) {
            unsafe { &mut *ctx }.set_result_u64(0);
        }
        unsafe extern "C" fn other_native(ctx: *mut ScrNativeCallContext) {
            OTHER_CALLS.fetch_add(1, Ordering::SeqCst);
            unsafe { &mut *ctx }.set_result_u64(7);
        }

        let mut table = LiveNativeHandlerTable::new();
        for hash in SESSION_PROBE_NATIVES {
            table.register(hash, answers_zero);
        }
        table.register(crate::rdr2_natives::GET_ENTITY_HEALTH, other_native);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        ops.bind_safety_gate(&GATE);

        // Unknown: the probe natives pass, nothing else does.
        assert_eq!(GATE.state(), GateState::Unknown);
        assert_eq!(ops.probe_session(), SessionProbe::SinglePlayer);
        assert!(ops
            .call_native_readonly(crate::rdr2_natives::GET_ENTITY_HEALTH, &[])
            .is_none());
        assert_eq!(OTHER_CALLS.load(Ordering::SeqCst), 0);

        // Confirmed: everything passes.
        GATE.observe(SessionProbe::SinglePlayer, false);
        GATE.observe(SessionProbe::SinglePlayer, false);
        assert!(GATE.is_confirmed());
        assert_eq!(
            ops.call_native_readonly(crate::rdr2_natives::GET_ENTITY_HEALTH, &[])
                .map(|r| r[0]),
            Some(7)
        );
        assert_eq!(OTHER_CALLS.load(Ordering::SeqCst), 1);

        // Tripped: nothing reaches the game, not even the probe.
        GATE.trip();
        assert!(ops
            .call_native_readonly(crate::rdr2_natives::GET_ENTITY_HEALTH, &[])
            .is_none());
        assert_eq!(ops.probe_session(), SessionProbe::Unknown);
        assert_eq!(OTHER_CALLS.load(Ordering::SeqCst), 1);
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_ops_hardening_refcounts_stop_anim_task_facial_pass_and_prompt_polling() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use std::sync::Mutex;

        static CALL_LOG: Mutex<Vec<(u64, Vec<u64>)>> = Mutex::new(Vec::new());
        static HOLD_DONE: AtomicBool = AtomicBool::new(false);
        static RET_WORDS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
        static CUR_HASH: AtomicU64 = AtomicU64::new(0);
        static CUR_ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());

        unsafe extern "C" fn sh_reg(_h: *mut core::ffi::c_void, _f: crate::scripthook_rdr2::ScriptMainFn) {}
        unsafe extern "C" fn sh_unreg(_h: *mut core::ffi::c_void) {}
        unsafe extern "C" fn sh_wait(_ms: u32) {}
        unsafe extern "C" fn sh_init(hash: u64) {
            CUR_HASH.store(hash, Ordering::SeqCst);
            if let Ok(mut g) = CUR_ARGS.lock() {
                g.clear();
            }
        }
        unsafe extern "C" fn sh_push(arg: u64) {
            if let Ok(mut g) = CUR_ARGS.lock() {
                g.push(arg);
            }
        }
        unsafe extern "C" fn sh_call() -> *mut u64 {
            let h = CUR_HASH.load(Ordering::SeqCst);
            let args = CUR_ARGS.lock().map(|g| g.clone()).unwrap_or_default();
            if let Ok(mut log) = CALL_LOG.lock() {
                log.push((h, args));
            }
            let r0 = match h {
                crate::rdr2_natives::UI_PROMPT_REGISTER_BEGIN => 901,
                crate::rdr2_natives::UI_PROMPT_HAS_HOLD_MODE_COMPLETED => {
                    u64::from(HOLD_DONE.load(Ordering::SeqCst))
                }
                crate::rdr2_natives::HAS_MODEL_LOADED => 1,
                crate::rdr2_natives::CREATE_VEHICLE => 333,
                _ => 0,
            };
            RET_WORDS[0].store(r0, Ordering::SeqCst);
            RET_WORDS[0].as_ptr()
        }

        CALL_LOG.lock().unwrap().clear();
        HOLD_DONE.store(false, Ordering::SeqCst);

        let sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
        );
        let mut ops = Win32Rage9Ops::from_scripthook(sh);
        let dict = hash_canonical_str("test_dict");
        let clip = hash_canonical_str("test_clip");
        ops.register_anim_names(
            &[(dict, "amb@test_dict".into())],
            &[(clip, "idle_a".into())],
        );

        Rage9NativeOps::release_anim_dict(&mut ops, dict);
        // 1. AnimDict refcounts: 2 requests -> 1 REQUEST_ANIM_DICT; 1st release -> 0 REMOVE_ANIM_DICT; 2nd release -> REMOVE_ANIM_DICT
        Rage9NativeOps::request_anim_dict(&mut ops, dict);
        Rage9NativeOps::request_anim_dict(&mut ops, dict);
        Rage9NativeOps::release_anim_dict(&mut ops, dict);
        {
            let log = CALL_LOG.lock().unwrap();
            assert_eq!(
                log.iter()
                    .filter(|(h, _)| *h == crate::rdr2_natives::REQUEST_ANIM_DICT)
                    .count(),
                1
            );
            assert_eq!(
                log.iter()
                    .filter(|(h, _)| *h == crate::rdr2_natives::REMOVE_ANIM_DICT)
                    .count(),
                0
            );
        }
        Rage9NativeOps::release_anim_dict(&mut ops, dict);
        Rage9NativeOps::release_anim_dict(&mut ops, dict);
        assert_eq!(ops.stream_ledger.unmatched_releases(), 2);
        assert_eq!(
            CALL_LOG
                .lock()
                .unwrap()
                .iter()
                .filter(|(h, _)| *h == crate::rdr2_natives::REMOVE_ANIM_DICT)
                .count(),
            1
        );

        for (kind, request, unload) in [
            (
                StreamResourceKind::AnimDict,
                crate::rdr2_natives::REQUEST_ANIM_DICT,
                crate::rdr2_natives::REMOVE_ANIM_DICT,
            ),
            (
                StreamResourceKind::Model,
                crate::rdr2_natives::REQUEST_MODEL,
                crate::rdr2_natives::SET_MODEL_AS_NO_LONGER_NEEDED,
            ),
            (
                StreamResourceKind::PtfxAsset,
                crate::rdr2_natives::REQUEST_NAMED_PTFX_ASSET,
                crate::rdr2_natives::REMOVE_NAMED_PTFX_ASSET,
            ),
        ] {
            let count = |native: u64| {
                CALL_LOG.lock().unwrap().iter().filter(|(h, _)| *h == native).count()
            };
            let requests = count(request);
            let unloads = count(unload);
            ops.request_stream_asset(kind, dict, Some("amb@test_dict"));
            ops.request_stream_asset(kind, dict, None);
            assert_eq!(count(request), requests + 1);
            ops.release_stream_asset(kind, dict);
            assert_eq!(count(unload), unloads);
            ops.release_stream_asset(kind, dict);
            ops.release_stream_asset(kind, dict);
            assert_eq!(count(unload), unloads + 1);

            ops.request_stream_asset(kind, dict, None);
            assert_eq!(count(request), requests + 2);
            ops.stream_ledger.clear();
            let unmatched = ops.stream_ledger.unmatched_releases();
            ops.release_stream_asset(kind, dict);
            assert_eq!(ops.stream_ledger.unmatched_releases(), unmatched + 1);
            assert_eq!(count(unload), unloads + 1);
        }

        // 2. Layered clip stop uses STOP_ANIM_TASK instead of CLEAR_PED_TASKS when tracked.
        let ped = EntityHandle::new(42, 1);
        Rage9NativeOps::play_layered_clip(
            &mut ops,
            LayeredClipParams {
                actor: ped,
                dict,
                clip,
                bone_mask: 1,
                blend_in_sec: 0.2,
                blend_out_sec: 0.2,
                rate: 1.0,
                phase: 0.0,
                additive: false,
                locomotion_exit_hint: [0.0, 0.0, 0.0],
            },
        );
        Rage9NativeOps::stop_layered_clip(&mut ops, ped, 1, 0.2);
        {
            let log = CALL_LOG.lock().unwrap();
            assert!(log
                .iter()
                .any(|(h, _)| *h == crate::rdr2_natives::STOP_ANIM_TASK));
            assert!(!log
                .iter()
                .any(|(h, _)| *h == crate::rdr2_natives::CLEAR_PED_TASKS));
        }

        // 3. FACIAL_jaw routes into PostFacialAndHelper automatically.
        let facial_jaw = backlot_bridge::resolve_bone_id("FACIAL_jaw");
        Rage9NativeOps::apply_bone_pose_overrides(
            &mut ops,
            ped,
            clip,
            2,
            true,
            1.0,
            &[BonePoseOverride {
                bone_id: facial_jaw,
                local_translation: Some([0.0, 0.0, -0.02]),
                local_rotation: None,
                local_scale: None,
                weight: 1.0,
            }],
        );
        let facial_count = ops
            .skeleton_queue()
            .consume_latest(|frame, _| {
                assert_eq!(frame.actors.len(), 1);
                assert_eq!(frame.actors[0].batch.post_facial_and_helper.len(), 1);
                assert_eq!(
                    frame.actors[0].batch.post_facial_and_helper[0].0,
                    facial_jaw
                );
                frame.actors[0].batch.post_facial_and_helper.len()
            })
            .expect("skeleton override frame must be published");
        assert_eq!(facial_count, 1);

        // 4. Native prompt polling (hold mode).
        Rage9NativeOps::sync_native_prompt(
            &mut ops, 700, 0x1234, "Interact", 1, 500, None, 0, 0, true, true,
        );
        assert!(Rage9NativeOps::drain_completed_prompts(&mut ops).is_empty());
        HOLD_DONE.store(true, Ordering::SeqCst);
        assert_eq!(Rage9NativeOps::drain_completed_prompts(&mut ops), vec![700]);

        // 5. Vehicle spawn calls SET_MODEL_AS_NO_LONGER_NEEDED when model refcount is 0.
        let veh = Rage9NativeOps::spawn_vehicle_at(&mut ops, 0xCAFE, None, [1.0, 2.0, 0.0], 45.0);
        assert_eq!(veh, Some(EntityHandle::new(333, 1)));
        assert!(CALL_LOG
            .lock()
            .unwrap()
            .iter()
            .any(|(h, _)| *h == crate::rdr2_natives::SET_MODEL_AS_NO_LONGER_NEEDED));
    }

    #[test]
    fn multi_layer_weight_zero_preserves_sibling_layers_and_stop_actor_a_preserves_actor_b() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let actor_a = ops.stub_inner_mut().spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let actor_b = ops.stub_inner_mut().spawn_actor(
            2,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut bridge = Rage9Bridge::new(ops);
        bridge.bind_current_thread_as_script_fiber();
        let mut snap = WorldSnapshot::with_capacity(4, 0, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        let body_clip = hash_canonical_str("clip_body");
        let body_mask = hash_canonical_str("mask_full");
        // Intentionally use `clip_hash == bone_mask` (just like lipsync & spring bones) to verify
        // zero hash collisions between distinct additive layers!
        let lipsync_id = hash_canonical_str("backlot.audio.lipsync");
        let spring_id = hash_canonical_str("__backlot_spring_bones");
        let jaw_bone = backlot_bridge::resolve_bone_id("FACIAL_jaw");

        // Tick 1: Publish 3 layers on Actor A + 1 layer on Actor B in a single batch.
        let cmds_t1 = [
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor: actor_a,
                    clip_hash: body_clip,
                    bone_mask: body_mask,
                    additive: false,
                    weight: 1.0,
                    overrides: vec![BonePoseOverride {
                        bone_id: backlot_bridge::bones::SKEL_SPINE0,
                        local_rotation: Some([0.0, 0.0, 0.1, 0.995]),
                        local_translation: None,
                        local_scale: None,
                        weight: 1.0,
                    }],
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor: actor_a,
                    clip_hash: lipsync_id,
                    bone_mask: lipsync_id,
                    additive: true,
                    weight: 0.8,
                    overrides: vec![BonePoseOverride {
                        bone_id: jaw_bone,
                        local_rotation: None,
                        local_translation: Some([0.0, 0.0, -0.02]),
                        local_scale: None,
                        weight: 1.0,
                    }],
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor: actor_a,
                    clip_hash: spring_id,
                    bone_mask: spring_id,
                    additive: true,
                    weight: 0.6,
                    overrides: vec![BonePoseOverride {
                        bone_id: backlot_bridge::bones::SKEL_HEAD,
                        local_rotation: Some([0.05, 0.0, 0.0, 0.9987]),
                        local_translation: None,
                        local_scale: None,
                        weight: 1.0,
                    }],
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor: actor_b,
                    clip_hash: body_clip,
                    bone_mask: body_mask,
                    additive: false,
                    weight: 1.0,
                    overrides: vec![BonePoseOverride {
                        bone_id: backlot_bridge::bones::SKEL_SPINE0,
                        local_rotation: Some([0.0, 0.0, -0.1, 0.995]),
                        local_translation: None,
                        local_scale: None,
                        weight: 1.0,
                    }],
                },
            },
        ];
        assert_eq!(bridge.execute_commands(1, &cmds_t1), 0);

        // Published ONCE at tick 1 with both actors and all 3 layers on Actor A.
        bridge
            .ops()
            .skeleton_queue()
            .consume_latest(|frame, fresh| {
                assert!(fresh);
                assert_eq!(frame.tick, 1);
                assert_eq!(frame.actors.len(), 2);
                let a = frame.actors.iter().find(|e| e.actor == actor_a).unwrap();
                assert_eq!(a.batch.post_anim_pre_skinning.len(), 2);
                assert_eq!(a.batch.post_facial_and_helper.len(), 1);
            })
            .expect("frame published");

        // Tick 2: capture_snapshot must NOT wipe persistent active actors!
        bridge.capture_snapshot(2, &mut snap);
        assert!(bridge.ops().active_skeleton_actors.contains_key(&actor_a));
        assert!(bridge.ops().active_skeleton_actors.contains_key(&actor_b));

        // Fade lipsync layer to weight 0.0 on Actor A: MUST preserve body + spring layers on Actor A!
        let cmds_t2 = [StampedCommand {
            issued_tick: 2,
            command: SceneCommand::ApplyBonePoseOverrides {
                actor: actor_a,
                clip_hash: lipsync_id,
                bone_mask: lipsync_id,
                additive: true,
                weight: 0.0,
                overrides: Vec::new(),
            },
        }];
        assert_eq!(bridge.execute_commands(2, &cmds_t2), 0);
        bridge
            .ops()
            .skeleton_queue()
            .consume_latest(|frame, fresh| {
                assert!(fresh);
                assert_eq!(frame.tick, 2);
                assert_eq!(frame.actors.len(), 2);
                let a = frame.actors.iter().find(|e| e.actor == actor_a).unwrap();
                // Lipsync (FACIAL_jaw) removed, body + spring preserved!
                assert_eq!(a.batch.post_facial_and_helper.len(), 0);
                assert_eq!(a.batch.post_anim_pre_skinning.len(), 2);
            })
            .expect("frame published");

        // Tick 3: StopLayeredClip on Actor A (bone_mask=0) must NOT clear Actor B!
        bridge.capture_snapshot(3, &mut snap);
        let cmds_t3 = [StampedCommand {
            issued_tick: 3,
            command: SceneCommand::StopLayeredClip {
                actor: actor_a,
                bone_mask: 0,
                blend_out_sec: 0.2,
            },
        }];
        assert_eq!(bridge.execute_commands(3, &cmds_t3), 0);
        bridge
            .ops()
            .skeleton_queue()
            .consume_latest(|frame, _| {
                assert_eq!(frame.tick, 3);
                assert_eq!(frame.actors.len(), 1);
                assert_eq!(frame.actors[0].actor, actor_b);
            })
            .expect("frame published");
        assert!(bridge.ops().skeleton_queue().has_active_overrides());

        // Tick 4: Removing the last layer on Actor B clears the queue cleanly.
        let cmds_t4 = [StampedCommand {
            issued_tick: 4,
            command: SceneCommand::ApplyBonePoseOverrides {
                actor: actor_b,
                clip_hash: body_clip,
                bone_mask: body_mask,
                additive: false,
                weight: 0.0,
                overrides: Vec::new(),
            },
        }];
        assert_eq!(bridge.execute_commands(4, &cmds_t4), 0);
        assert!(!bridge.ops().skeleton_queue().has_active_overrides());
    }

    #[test]
    fn reapply_frame_invariants_runs_automatically_every_tick_and_prunes_despawned() {
        let mut ops = StubNativeOps::default();
        let a = ops.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = ops.spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        let mut bridge = Rage9Bridge::new(ops);
        bridge.bind_current_thread_as_script_fiber();
        let mut snap = WorldSnapshot::with_capacity(4, 0, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        let count_suppress_true = |bridge: &Rage9Bridge<StubNativeOps>| {
            bridge
                .ops()
                .recorded_calls()
                .iter()
                .filter(|c| {
                    matches!(
                        c,
                        RecordedNativeCall::SetPairwiseNoCollision { suppress: true, .. }
                    )
                })
                .count()
        };

        // Tick 1: Register pairwise no-collision once (not duplicated on tick 1).
        let dropped = bridge.execute_commands(
            1,
            &[StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SetPairwiseNoCollision {
                    a,
                    b,
                    suppress: true,
                },
            }],
        );
        assert_eq!(dropped, 0);
        assert_eq!(count_suppress_true(&bridge), 1);

        // Tick 2 & Tick 3: Empty command batches MUST automatically re-issue pairwise no-collision!
        bridge.capture_snapshot(2, &mut snap);
        assert_eq!(bridge.execute_commands(2, &[]), 0);
        assert_eq!(count_suppress_true(&bridge), 2);

        bridge.capture_snapshot(3, &mut snap);
        assert_eq!(bridge.execute_commands(3, &[]), 0);
        assert_eq!(count_suppress_true(&bridge), 3);

        // Tick 4: Despawning Actor B automatically prunes the pair on next tick!
        assert!(bridge.ops_mut().despawn_actor(b));
        bridge.capture_snapshot(4, &mut snap);
        assert_eq!(bridge.execute_commands(4, &[]), 0);
        assert_eq!(count_suppress_true(&bridge), 3);
    }

    #[test]
    fn pelvis_smoothness_and_resolved_live_bone_indices_in_batch() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        // Put ops into DirectRage mode with a synthetic cached live skeleton to verify live
        // bone-index resolution, smooth pelvis translation, and additive-flag fidelity.
        ops.mode = LiveBackendMode::DirectRage;
        let actor = EntityHandle::new(42, 1);
        let bone_map = BoneIdMap::rdr2_rage8();
        let pelvis_eng = bone_map
            .to_engine(CanonicalBoneId(backlot_bridge::bones::SKEL_PELVIS))
            .0;
        let r_hand_eng = bone_map
            .to_engine(CanonicalBoneId(backlot_bridge::bones::SKEL_R_HAND))
            .0;

        let root_bone = LiveRestBone {
            bone_index: 0,
            engine_bone_id: 0,
            parent_index: -1,
            name: "SKEL_ROOT".into(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: [0.0; 3],
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let pelvis_bone = LiveRestBone {
            bone_index: 1,
            engine_bone_id: pelvis_eng,
            parent_index: 0,
            name: "SKEL_Pelvis".into(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: [0.0, 0.0, 0.95],
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let r_hand_bone = LiveRestBone {
            bone_index: 47,
            engine_bone_id: r_hand_eng,
            parent_index: 46,
            name: "SKEL_R_Hand".into(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: [0.0; 3],
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let mut bones_by_engine_id = BTreeMap::new();
        bones_by_engine_id.insert(0, root_bone.clone());
        bones_by_engine_id.insert(pelvis_eng, pelvis_bone.clone());
        bones_by_engine_id.insert(r_hand_eng, r_hand_bone.clone());

        ops.last_trace_tick = 10;
        ops.live_skeleton_cache.insert(
            42,
            CachedLiveSkeleton {
                entity_ptr: 0x0000_0123_4567_0000,
                cr_skeleton_ptr: 0x0000_0123_4567_8900,
                transforms_ptr: 0x0000_0123_4567_9900,
                total_bones: 120,
                skel_scale: 1.0,
                bones_by_engine_id,
                bones_by_resolved_id: BTreeMap::new(),
                root_bone: Some(root_bone),
                spine_root_bone: None,
                self_collision: SelfCollisionArmIndices::default(),
                canonical_bone_indices: Vec::new(),
                composite_parents: Vec::new(),
                rest_metrics: SkeletonMetrics::preset_average(),
                calibrated_heel_mm: None,
                canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                live_root_rest_rot: [0.0, 0.0, 0.0, 1.0],
                canon_to_rest_yaw_deg: 180.0,
                skeleton_sig_hash: 1,
                base_body_upper_hash: 0,
                base_body_lower_hash: 0,
                calibrated_hands: [None, None],
                cached_at_tick: 10,
            },
        );

        // Apply Override with upright pelvis rotation (`|q.w| > 0.866`) and pelvis z = 0.45m (> 0.4):
        // - MUST stay PoseLayerMode::Override (NOT flipped to Additive!)
        // - Pelvis z MUST remain 0.45m (NOT jumped by -0.95m to -0.50m!)
        // - `batch` MUST receive resolved `live_bone_index` (1 and 47), NOT canonical 57005!
        let upright_q = glam::Quat::from_rotation_x(0.2); // |w| ≈ 0.995 > 0.866
        Rage9NativeOps::apply_bone_pose_overrides(
            &mut ops,
            actor,
            100,
            200,
            false,
            1.0,
            &[
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_PELVIS,
                    local_rotation: Some([upright_q.x, upright_q.y, upright_q.z, upright_q.w]),
                    local_translation: Some([0.0, 0.0, 0.45]),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_R_HAND,
                    local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
            ],
        );

        ops.skeleton_queue()
            .consume_latest(|frame, _| {
                assert_eq!(frame.actors.len(), 1);
                let a = &frame.actors[0];
                // Batch must hold resolved live bone indices `1` and `47`, NEVER canonical `57005`.
                let batch_indices: Vec<u16> = a
                    .batch
                    .post_anim_pre_skinning
                    .iter()
                    .map(|(idx, _)| *idx)
                    .collect();
                assert_eq!(batch_indices, vec![1, 47]);
                assert!(!batch_indices.contains(&backlot_bridge::bones::SKEL_R_HAND));

                // Pelvis rotation layer must strictly honor `additive == false` -> Override!
                let pelvis_rot_layer = a
                    .resolved_layers
                    .iter()
                    .find(|l| l.writes.iter().any(|w| w.bone_index == 1))
                    .expect("pelvis rotation layer present");
                assert_eq!(pelvis_rot_layer.mode, PoseLayerMode::Override);

                // Root translation must preserve smooth z = 0.45 (no -0.95m jump!).
                let root_layer = a
                    .resolved_layers
                    .iter()
                    .find(|l| l.writes.iter().any(|w| w.bone_index == 0))
                    .expect("root translation layer present");
                let root_t = root_layer.writes[0].local_translation.expect("translation");
                assert!((root_t[2] - 0.45).abs() < 1e-5, "got z={}", root_t[2]);
            })
            .expect("published");
    }

    #[test]
    #[allow(unsafe_code)]
    fn raycast_validates_status_normal_and_64bit_out_params_and_databinding_uses_entry_handles() {
        use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
        use std::sync::Mutex;

        static DB_CALLS: Mutex<Vec<(u64, Vec<u64>)>> = Mutex::new(Vec::new());
        static RAY_STATUS: AtomicI32 = AtomicI32::new(2);
        static RAY_BAD_NORMAL: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        static NEXT_DB_HANDLE: AtomicU64 = AtomicU64::new(0x1000);
        static CUR_HASH: AtomicU64 = AtomicU64::new(0);
        static CUR_ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static RET_WORDS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

        unsafe extern "C" fn sh_reg(_h: *mut core::ffi::c_void, _f: crate::scripthook_rdr2::ScriptMainFn) {}
        unsafe extern "C" fn sh_unreg(_h: *mut core::ffi::c_void) {}
        unsafe extern "C" fn sh_wait(_ms: u32) {}
        unsafe extern "C" fn sh_init(hash: u64) {
            CUR_HASH.store(hash, Ordering::SeqCst);
            if let Ok(mut g) = CUR_ARGS.lock() {
                g.clear();
            }
        }
        unsafe extern "C" fn sh_push(arg: u64) {
            if let Ok(mut g) = CUR_ARGS.lock() {
                g.push(arg);
            }
        }
        unsafe extern "C" fn sh_call() -> *mut u64 {
            let h = CUR_HASH.load(Ordering::SeqCst);
            let args = CUR_ARGS.lock().map(|g| g.clone()).unwrap_or_default();
            if let Ok(mut log) = DB_CALLS.lock() {
                log.push((h, args.clone()));
            }
            let r0 = match h {
                crate::rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE => 77,
                crate::rdr2_natives::GET_SHAPE_TEST_RESULT => {
                    // Deliberately write full 64-bit values with high-dword sentinel `0xDEAD_BEEF`
                    // into out-param pointers to verify 64-bit aligned slots never smash stack!
                    let hit_ptr = args[1] as *mut u64;
                    let end_ptr = args[2] as *mut ScrVector3;
                    let norm_ptr = args[3] as *mut ScrVector3;
                    let ent_ptr = args[4] as *mut u64;
                    unsafe {
                        *hit_ptr = 0xDEAD_BEEF_0000_0001u64;
                        (*end_ptr).x = 1.0;
                        (*end_ptr).y = 2.0;
                        (*end_ptr).z = 3.0;
                        if RAY_BAD_NORMAL.load(Ordering::SeqCst) {
                            (*norm_ptr).x = f32::NAN;
                            (*norm_ptr).y = 0.0;
                            (*norm_ptr).z = 1.0;
                        } else {
                            // Unnormalized vector `(0, 3, 4)` -> length 5 -> normalized `(0, 0.6, 0.8)`.
                            (*norm_ptr).x = 0.0;
                            (*norm_ptr).y = 3.0;
                            (*norm_ptr).z = 4.0;
                        }
                        *ent_ptr = 0xCAFE_BABE_0000_002Au64;
                    }
                    RAY_STATUS.load(Ordering::SeqCst) as u32 as u64
                }
                crate::rdr2_natives::DATABINDING_ADD_DATA_CONTAINER
                | crate::rdr2_natives::DATABINDING_ADD_DATA_STRING
                | crate::rdr2_natives::DATABINDING_ADD_DATA_BOOL
                | crate::rdr2_natives::DATABINDING_ADD_DATA_INT => {
                    NEXT_DB_HANDLE.fetch_add(1, Ordering::SeqCst)
                }
                _ => 0,
            };
            RET_WORDS[0].store(r0, Ordering::SeqCst);
            RET_WORDS[0].as_ptr()
        }

        DB_CALLS.lock().unwrap().clear();
        NEXT_DB_HANDLE.store(0x1000, Ordering::SeqCst);
        let sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
        );
        let mut ops = Win32Rage9Ops::from_scripthook(sh);

        // 1. Raycast status != 2 must be rejected.
        RAY_STATUS.store(1, Ordering::SeqCst);
        RAY_BAD_NORMAL.store(false, Ordering::SeqCst);
        assert!(ops.raycast_surface([1.0, 2.0, 6.0], [0.0, 0.0, -1.0], 10.0, &[]).is_none());

        // 2. Raycast status == 2 with NaN normal must be rejected.
        RAY_STATUS.store(2, Ordering::SeqCst);
        RAY_BAD_NORMAL.store(true, Ordering::SeqCst);
        assert!(ops.raycast_surface([1.0, 2.0, 6.0], [0.0, 0.0, -1.0], 10.0, &[]).is_none());

        // 3. Raycast status == 2 with valid hit normalizes surface_normal and reads low 32-bit entity id.
        RAY_BAD_NORMAL.store(false, Ordering::SeqCst);
        let hit = ops
            .raycast_surface([1.0, 2.0, 6.0], [0.0, 0.0, -1.0], 10.0, &[])
            .expect("valid raycast hit");
        assert_eq!(hit.position, [1.0, 2.0, 3.0]);
        assert!((hit.normal[0]).abs() < 1e-5);
        assert!((hit.normal[1] - 0.6).abs() < 1e-5);
        assert!((hit.normal[2] - 0.8).abs() < 1e-5);
        assert!((hit.distance - 3.0).abs() < 1e-5);
        assert_eq!(hit.hit_entity, Some(EntityHandle::new(0x2A, 1)));

        // 3b. The per-actor ground normal is that same probe cast straight down from the entity
        // origin, ignoring the actor, and falls back to flat whenever the probe has no answer.
        let ped = EntityHandle::new(0x33, 1);
        DB_CALLS.lock().unwrap().clear();
        let n = ops.probe_actor_ground_normal(ped, [1.0, 2.0, 6.0], 0.9);
        assert!(n[0].abs() < 1e-5 && (n[1] - 0.6).abs() < 1e-5 && (n[2] - 0.8).abs() < 1e-5);
        {
            let calls = DB_CALLS.lock().unwrap();
            let (_, start) = calls
                .iter()
                .find(|(h, _)| {
                    *h == crate::rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE
                })
                .expect("ground probe uses the existing LOS shape test");
            let f = |i: usize| f32::from_bits(start[i] as u32);
            assert_eq!([f(0), f(1), f(2)], [1.0, 2.0, 6.0]);
            assert_eq!([f(3), f(4)], [1.0, 2.0]);
            assert!((f(5) - (6.0 - 0.9 - GROUND_NORMAL_PROBE_MARGIN_M)).abs() < 1e-5);
            assert_eq!(start[7] as i32, 0x33, "the actor itself is ignored");
        }
        RAY_STATUS.store(1, Ordering::SeqCst);
        assert_eq!(
            ops.probe_actor_ground_normal(ped, [1.0, 2.0, 6.0], 0.9),
            FLAT_GROUND_NORMAL
        );
        RAY_STATUS.store(2, Ordering::SeqCst);
        RAY_BAD_NORMAL.store(true, Ordering::SeqCst);
        assert_eq!(
            ops.probe_actor_ground_normal(ped, [1.0, 2.0, 6.0], 0.9),
            FLAT_GROUND_NORMAL
        );
        RAY_BAD_NORMAL.store(false, Ordering::SeqCst);
        DB_CALLS.lock().unwrap().clear();
        assert_eq!(
            ops.probe_actor_ground_normal(ped, [f32::NAN, 2.0, 6.0], 0.9),
            FLAT_GROUND_NORMAL
        );
        assert!(DB_CALLS.lock().unwrap().is_empty(), "a bad origin issues no native");

        // A surface steeper than 60 degrees is a wall or a ledge edge, not ground.
        let hit_with = |normal: [f32; 3]| {
            Some(SurfaceHit {
                position: [0.0; 3],
                normal,
                distance: 1.0,
                hit_entity: None,
            })
        };
        assert_eq!(ground_normal_from_surface_hit(None), FLAT_GROUND_NORMAL);
        assert_eq!(
            ground_normal_from_surface_hit(hit_with([0.9, 0.0, 0.43589])),
            FLAT_GROUND_NORMAL
        );
        assert_eq!(
            ground_normal_from_surface_hit(hit_with([0.0, 0.0, -1.0])),
            FLAT_GROUND_NORMAL
        );
        assert_eq!(
            ground_normal_from_surface_hit(hit_with([0.6, 0.0, 0.8])),
            [0.6, 0.0, 0.8]
        );

        // 4. Databinding stores entry handles keyed by full path and passes integer handles (not C-str ptrs!).
        DB_CALLS.lock().unwrap().clear();
        ops.apply_databinding_op("add_string", "mcm.title", "Hello", false, 0);
        ops.apply_databinding_op("write_string", "mcm.title", "Updated", false, 0);
        ops.apply_databinding_op("add_bool", "mcm.enabled", "", true, 0);
        ops.apply_databinding_op("write_bool", "mcm.enabled", "", false, 0);
        ops.apply_databinding_op("add_int", "mcm.count", "", false, 7);
        ops.apply_databinding_op("write_int", "mcm.count", "", false, 9);
        ops.apply_databinding_op("remove_entry", "mcm.title", "", false, 0);

        let calls = DB_CALLS.lock().unwrap();
        // Container "mcm" -> 0x1000, "mcm.title" -> 0x1001, "mcm.enabled" -> 0x1002, "mcm.count" -> 0x1003.
        let write_str = calls
            .iter()
            .find(|(h, _)| *h == crate::rdr2_natives::DATABINDING_WRITE_DATA_STRING)
            .expect("write_string called");
        assert_eq!(write_str.1[0], 0x1001);

        let write_bool = calls
            .iter()
            .find(|(h, _)| *h == crate::rdr2_natives::DATABINDING_WRITE_DATA_BOOL)
            .expect("write_bool called");
        assert_eq!(write_bool.1[0], 0x1002);

        let write_int = calls
            .iter()
            .find(|(h, _)| *h == crate::rdr2_natives::DATABINDING_WRITE_DATA_INT)
            .expect("write_int called");
        assert_eq!(write_int.1[0], 0x1003);

        let remove = calls
            .iter()
            .find(|(h, _)| *h == crate::rdr2_natives::DATABINDING_REMOVE_DATA_ENTRY)
            .expect("remove_entry called");
        // Must remove the specific entry handle `0x1001`, NOT parent container `0x1000`!
        assert_eq!(remove.1[0], 0x1001);
    }

    #[test]
    fn rage9_bridge_dispatches_garment_action_cloth_reset_and_ik_control_with_stale_checks() {
        let mut ops = StubNativeOps::default();
        let actor = ops.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let stale = EntityHandle::new(999, 1);

        let mut bridge = Rage9Bridge::new(ops);
        bridge.bind_current_thread_as_script_fiber();
        let mut snap = WorldSnapshot::with_capacity(4, 32, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        let action = GarmentActionKind::SubMeshMask {
            hide_chunk_bits: 0x0F,
        };
        let cmds = [
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyGarmentAction {
                    actor,
                    slot_id: 2,
                    state_id: 1,
                    action,
                    thickness_mm: 2.0,
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ResetActorCloth { actor },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SetPedIkControl {
                    actor,
                    disable_leg_ik: true,
                    disable_torso_ik: true,
                    disable_head_ik: false,
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ResetActorCloth { actor: stale },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SetPedIkControl {
                    actor: stale,
                    disable_leg_ik: false,
                    disable_torso_ik: false,
                    disable_head_ik: false,
                },
            },
        ];

        assert_eq!(bridge.execute_commands(1, &cmds), 2);
        let recorded = bridge.ops().recorded_calls();
        assert!(recorded.contains(&RecordedNativeCall::ApplyGarmentAction {
            actor,
            slot_id: 2,
            state_id: 1,
            action,
            thickness_mm: 2.0,
        }));
        assert!(recorded.contains(&RecordedNativeCall::ResetActorCloth { actor }));
        assert!(recorded.contains(&RecordedNativeCall::SetPedIkControl {
            actor,
            disable_leg_ik: true,
            disable_torso_ik: true,
            disable_head_ik: false,
        }));
    }

    #[test]
    fn game_target_profile_carries_verified_rdr2_and_fail_closed_gta6_specs() {
        let gta6 = GameTargetProfile::gta6_default();
        assert!(!gta6.skeleton_layout.is_verified());
        assert!(!gta6.cr_frame_layout.is_verified());
        assert!(!gta6.ragdoll_bounds_layout.is_verified());
        assert_eq!(gta6.retarget_profile, RetargetRigProfile::rage9_biped_v1());
        assert!(gta6.physics_bone_prefixes.iter().any(|p| p == "PH_"));

        let rdr2 = GameTargetProfile::rdr2_testbed();
        assert!(rdr2.skeleton_layout.is_verified());
        assert!(rdr2.cr_frame_layout.is_verified());
        assert!(rdr2.ragdoll_bounds_layout.is_verified());
        assert_eq!(rdr2.retarget_profile, RetargetRigProfile::rage9_biped_v1());
        assert!(rdr2.physics_bone_prefixes.iter().any(|p| p == "CLOTH_"));
    }

    #[test]
    fn live_m_name_aux_roles_local_scale_post_facial_and_physics_preservation_work() {
        let mk_bone = |idx: u16, id: u16, parent: i16, name: &str, def_pos: [f32; 3]| LiveRestBone {
            bone_index: idx,
            engine_bone_id: id,
            parent_index: parent,
            name: name.to_string(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: def_pos,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let rest_bones = vec![
            mk_bone(0, 0, -1, "SKEL_ROOT", [0.0, 0.0, 0.0]),
            mk_bone(1, 56200, 0, "SKEL_Pelvis", [0.0, 0.0, 0.95]),
            mk_bone(2, 14410, 1, "SKEL_Spine0", [0.0, 0.0, 0.12]),
            mk_bone(3, 14412, 2, "SKEL_Spine2", [0.0, 0.0, 0.28]),
            mk_bone(4, 21030, 3, "SKEL_Head", [0.0, 0.0, 0.30]),
            mk_bone(5, 37873, 3, "SKEL_L_UpperArm", [-0.20, 0.0, 0.05]),
            mk_bone(6, 46065, 3, "SKEL_R_UpperArm", [0.20, 0.0, 0.05]),
            mk_bone(7, 53675, 5, "SKEL_L_Forearm", [-0.28, 0.0, 0.0]),
            mk_bone(8, 34606, 7, "SKEL_L_Hand", [-0.26, 0.0, 0.0]),
            mk_bone(9, 54187, 6, "SKEL_R_Forearm", [0.28, 0.0, 0.0]),
            mk_bone(10, 22798, 9, "SKEL_R_Hand", [0.26, 0.0, 0.0]),
            mk_bone(11, 65478, 1, "SKEL_L_Thigh", [-0.10, 0.0, -0.05]),
            mk_bone(12, 55120, 11, "SKEL_L_Calf", [0.0, 0.0, -0.44]),
            mk_bone(13, 45454, 12, "SKEL_L_Foot", [0.0, 0.0, -0.44]),
            mk_bone(14, 6884, 1, "SKEL_R_Thigh", [0.10, 0.0, -0.05]),
            mk_bone(15, 43312, 14, "SKEL_R_Calf", [0.0, 0.0, -0.44]),
            mk_bone(16, 33646, 15, "SKEL_R_Foot", [0.0, 0.0, -0.44]),
            mk_bone(17, 41111, 4, "FACIAL_L_Cheek", [-0.05, 0.06, -0.02]),
            mk_bone(18, 42222, 8, "SKEL_L_Finger22", [-0.04, 0.0, 0.0]),
            mk_bone(19, 43333, 3, "AUX_Chest_L", [-0.08, 0.11, 0.0]),
            mk_bone(20, 44444, 1, "PH_CoatTail_L", [-0.10, -0.10, -0.30]),
        ];
        let snap = LiveEntitySkeletonSnapshot {
            entity_id: 77,
            entity_ptr: 0x10000,
            cr_skeleton_ptr: 0x0000_0200_1234_5670,
            transforms_ptr: 0x30000,
            parent_matrix_ptr: 0x40000,
            num_sub_skeletons: 1,
            total_bones: rest_bones.len() as u32,
            skel_scale: 1.0,
            parent_matrix: None,
            sub_skeleton_attachments: vec![(0, rest_bones.len() as u16, 0)],
            rest_bones,
            local_rotations: Vec::new(),
            local_positions: Vec::new(),
            // Intentionally crouched live object positions (0.4m shorter) to prove rest_metrics
            // ignores transient animation crouch poses!
            object_positions: vec![[0.0, 0.0, 0.50]; 21],
        };
        let capsules = vec![
            RagdollCapsule {
                part_index: 0,
                center_local: [0.0, 0.04, 1.35],
                axis_local: [0.0, 0.0, 1.0],
                radius_m: 0.17,
                half_height_m: 0.12,
                radius_around_centroid_m: 0.29,
            },
            RagdollCapsule {
                part_index: 1,
                center_local: [0.0, 0.0, 0.95],
                axis_local: [0.0, 0.0, 1.0],
                radius_m: 0.16,
                half_height_m: 0.10,
                radius_around_centroid_m: 0.26,
            },
        ];

        let cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &BoneIdMap::rdr2_rage8(),
            &RetargetRigProfile::rage9_biped_v1(),
            1,
            &capsules,
            0xAAA1,
            0xBBB2,
        );
        // Pose-invariant rest pose shoulder height (~1.40m = 1400mm), NOT crouched 0.50m!
        assert!(cached.rest_metrics.shoulder_height_mm >= 1300);
        // Ragdoll capsule refined chest anterior depth (>= 170mm) flows directly into elliptical self-collision!
        assert!(cached.rest_metrics.chest_anterior_mm >= 170);
        assert!(cached.self_collision.enabled);
        assert!(cached.self_collision.torso_depth_front_m >= 0.17);
        assert_ne!(cached.skeleton_sig_hash, 0);

        let cheek_id = backlot_bridge::resolve_bone_id("FACIAL_L_Cheek");
        let finger_id = backlot_bridge::resolve_bone_id("SKEL_L_Finger22");
        let aux_role_id = backlot_bridge::resolve_bone_id("@role:aux.chest_l");
        let coat_id = backlot_bridge::resolve_bone_id("PH_CoatTail_L");
        assert_eq!(cached.bones_by_resolved_id.get(&cheek_id).unwrap().bone_index, 17);
        assert_eq!(cached.bones_by_resolved_id.get(&finger_id).unwrap().bone_index, 18);
        assert_eq!(cached.bones_by_resolved_id.get(&aux_role_id).unwrap().bone_index, 19);
        assert_eq!(cached.bones_by_resolved_id.get(&coat_id).unwrap().bone_index, 20);

        let mut ops = Win32Rage9Ops::new_stub_fallback();
        ops.live_skeleton_cache.insert(77, cached);
        let actor = EntityHandle::new(77, 1);
        let q = [0.0, 0.0, 0.258819, 0.9659258];
        let overrides = vec![
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_PELVIS,
                local_rotation: Some(q),
                local_translation: None,
                local_scale: Some([1.08, 1.08, 1.08]),
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: finger_id,
                local_rotation: Some(q),
                local_translation: None,
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: cheek_id,
                local_rotation: Some(q),
                local_translation: None,
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: aux_role_id,
                local_rotation: Some(q),
                local_translation: None,
                local_scale: Some([1.12, 1.12, 1.12]),
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: coat_id,
                local_rotation: Some(q),
                local_translation: None,
                local_scale: None,
                weight: 1.0,
            },
        ];

        ops.apply_bone_pose_overrides(actor, 9001, 1, false, 1.0, &overrides);
        let frame = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("published frame");
        assert_eq!(frame.actors.len(), 1);
        let entry = &frame.actors[0];
        assert!(entry.owns_full_body_root, "Override pelvis layer owns full-body root");

        let pre_skin = entry
            .resolved_layers
            .iter()
            .find(|l| l.pass == CrSkeletonPassOrder::PostAnimPreSkinning && l.priority == 10)
            .expect("PreSkinning layer");
        // Pelvis (idx 1) + Finger22 (idx 18) present, PH_CoatTail_L (idx 20) PRESERVED (skipped)!
        assert!(pre_skin
            .writes
            .iter()
            .any(|w| w.bone_index == 1 && w.local_scale == Some([1.08, 1.08, 1.08])));
        assert!(pre_skin.writes.iter().any(|w| w.bone_index == 18));
        assert!(
            !pre_skin.writes.iter().any(|w| w.bone_index == 20),
            "PH_CoatTail_L must be preserved unless explicitly driven"
        );

        let post_facial = entry
            .resolved_layers
            .iter()
            .find(|l| l.pass == CrSkeletonPassOrder::PostFacialAndHelper)
            .expect("PostFacialAndHelper layer");
        // FACIAL_L_Cheek (idx 17) and @role:aux.chest_l -> AUX_Chest_L (idx 19 with local_scale!)
        assert!(post_facial.writes.iter().any(|w| w.bone_index == 17));
        assert!(post_facial
            .writes
            .iter()
            .any(|w| w.bone_index == 19 && w.local_scale == Some([1.12, 1.12, 1.12])));

        // Now explicitly drive `PH_CoatTail_L` -> must pass through!
        ops.configure_explicitly_driven_physics_bones(vec![coat_id]);
        ops.apply_bone_pose_overrides(actor, 9001, 1, false, 1.0, &overrides);
        let frame2 = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("republished frame");
        let pre_skin2 = frame2.actors[0]
            .resolved_layers
            .iter()
            .find(|l| l.pass == CrSkeletonPassOrder::PostAnimPreSkinning && l.priority == 10)
            .expect("PreSkinning layer 2");
        assert!(pre_skin2.writes.iter().any(|w| w.bone_index == 20));
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_ops_wardrobe_inside_out_restore_surgical_actions_and_ik_flags() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicU32, Ordering};

        static GATE: SafetyGate = SafetyGate::new(1);
        // 0 = normal recorder, 1 = simulate removal, 2 = coat missing.
        // Manual fitting mock adds lower body and a satchel. Mode 2 ignores
        // the shirt removal to exercise rollback after partial success.
        static FIT: AtomicU32 = AtomicU32::new(0);
        static MISSING: AtomicU32 = AtomicU32::new(0);
        static BAD_SHOP: AtomicU32 = AtomicU32::new(0);
        fn component_index(index: u32) -> u32 {
            if FIT.load(Ordering::Relaxed) != 0 {
                let missing = MISSING.load(Ordering::Relaxed);
                return (0u32..8).filter(|&i| missing & (1 << i) == 0)
                    .nth(index as usize).unwrap_or(8);
            }
            index + u32::from(index > 0 && COAT.load(Ordering::Relaxed) == 2)
        }
        static COAT: AtomicU32 = AtomicU32::new(0);
        static STATE: AtomicU32 = AtomicU32::new(0);
        static TINT: AtomicU32 = AtomicU32::new(3);
        static VARIANT_COUNT: AtomicU32 = AtomicU32::new(1);
        unsafe extern "C" fn mock_variants(ctx: *mut ScrNativeCallContext) {
            (*ctx).set_result_u64(VARIANT_COUNT.load(Ordering::Relaxed).into());
        }
        unsafe extern "C" fn mock_variant(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let hash = if c.arg_u64(1) == Some(0) { 17 } else { 9 };
            c.set_result_u64(hash);
        }

        static CALLS: Mutex<Vec<(u64, Vec<u64>)>> = Mutex::new(Vec::new());

        const COMP_HAT: u32 = 0x1111_0001;
        const COMP_COAT: u32 = 0x2222_0002;
        const COMP_SHIRT: u32 = 0x3333_0003;
        const COMP_LOWER: u32 = 0x5555_0005;
        const COMP_GEAR: u32 = 0x6666_0006;
        const COMP_BODY_UP: u32 = 0x4444_0004;

        unsafe extern "C" fn mock_does_exist(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            c.set_result_u64(1);
        }
        unsafe extern "C" fn mock_num_comps(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let count = if BAD_SHOP.load(Ordering::Relaxed) == 4 {
                65
            } else if FIT.load(Ordering::Relaxed) != 0 {
                8 - MISSING.load(Ordering::Relaxed).count_ones()
            } else if COAT.load(Ordering::Relaxed) == 2 { 3 } else { 4 };
            c.set_result_u64(count.into());
        }
        unsafe extern "C" fn mock_comp_at_idx(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let idx = c.arg_u64(1).unwrap_or(0) as u32;
            // Shop order is deliberately reversed relative to rendered tags.
            let idx = if FIT.load(Ordering::Relaxed) != 0 {
                component_index(7 - MISSING.load(Ordering::Relaxed).count_ones() - idx)
            } else {
                component_index(idx)
            };
            if idx >= 3 || (idx == 2 && BAD_SHOP.load(Ordering::Relaxed) == 1) {
                c.set_result_u64(0); // Base body, gear and direct drawables are not shop items.
                return;
            }
            let hash = match idx {
                0 => COMP_HAT,
                1 => COMP_COAT,
                2 => COMP_SHIRT,
                4 => COMP_LOWER,
                5 => COMP_GEAR,
                _ => COMP_BODY_UP,
            };
            if STATE.load(Ordering::Relaxed) != u32::MAX {
                *(c.arg_u64(4).unwrap() as *mut u32) = STATE.load(Ordering::Relaxed);
            }
            c.set_result_u64(u64::from(hash));
        }
        unsafe extern "C" fn mock_comp_cat(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            if c.arg_u64(2) != Some(0) || c.arg_u64(1) != Some(1) {
                c.set_result_u64(0);
                return;
            }
            let comp = c.arg_u64(0).unwrap_or(0) as u32;
            let cat = match comp {
                COMP_HAT => rdr2_natives::PED_CATEGORY_HATS,
                COMP_COAT => rdr2_natives::PED_CATEGORY_COATS,
                COMP_SHIRT => rdr2_natives::PED_CATEGORY_SHIRTS_FULL,
                COMP_LOWER => rdr2_natives::PED_CATEGORY_BODIES_LOWER,
                COMP_GEAR => rdr2_natives::PED_CATEGORY_SATCHELS,
                _ => rdr2_natives::PED_CATEGORY_BODIES_UPPER,
            };
            c.set_result_u64(u64::from(cat));
        }
        unsafe extern "C" fn mock_render_cat(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let idx = component_index(c.arg_u64(1).unwrap() as u32);
            let category = match idx {
                0 => rdr2_natives::PED_CATEGORY_HATS,
                1 => rdr2_natives::PED_CATEGORY_COATS,
                2 => rdr2_natives::PED_CATEGORY_SHIRTS_FULL,
                3 => rdr2_natives::PED_CATEGORY_BODIES_UPPER,
                4 => rdr2_natives::PED_CATEGORY_BODIES_LOWER,
                5 if BAD_SHOP.load(Ordering::Relaxed) == 3 => rdr2_natives::PED_CATEGORY_BODIES_UPPER,
                5 => rdr2_natives::PED_CATEGORY_SATCHELS,
                _ => 0x9999_6000, // repeated unknown tags
            };
            let ok = c.arg_u64(2) == Some(0);
            c.set_result_u64(if ok { category.into() } else { 0 });
        }
        unsafe extern "C" fn mock_asset_guid(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let idx = c.arg_u64(1).unwrap_or(0) as u32;
            let idx = component_index(idx);
            let changed = idx == 3 && BAD_SHOP.compare_exchange(5, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok();
            *(c.arg_u64(2).unwrap_or(0) as *mut u64) = u64::from(0xD000 + idx + u32::from(changed));
            *(c.arg_u64(3).unwrap_or(0) as *mut u64) = u64::from(0xA000 + idx);
            *(c.arg_u64(4).unwrap_or(0) as *mut u64) = u64::from(0xB000 + idx);
            if BAD_SHOP.load(Ordering::Relaxed) != 2 {
                *(c.arg_u64(5).unwrap_or(0) as *mut u64) = if idx == 1 { 0 } else { u64::from(0xC000 + idx) };
            }
            c.set_result_u64(1);
        }
        unsafe extern "C" fn mock_asset_tint(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let idx = c.arg_u64(1).unwrap_or(0) as u32;
            let idx = component_index(idx);
            *(c.arg_u64(2).unwrap_or(0) as *mut u64) = if idx == 1 { 0 } else { u64::from(0xE000 + idx) };
            *(c.arg_u64(3).unwrap_or(0) as *mut u64) = 1;
            *(c.arg_u64(4).unwrap_or(0) as *mut u64) = 2;
            let tint = TINT.load(Ordering::Relaxed);
            if tint != u32::MAX {
                *(c.arg_u64(5).unwrap_or(0) as *mut u32) = tint;
            }
            c.set_result_u64(1);
        }
        macro_rules! rec_handler {
            ($name:ident, $hash:expr, $argc:expr) => {
                unsafe extern "C" fn $name(ctx: *mut ScrNativeCallContext) {
                    let c = &mut *ctx;
                    let args: Vec<u64> = (0..$argc).map(|i| c.arg_u64(i).unwrap_or(0)).collect();
                    if $hash == rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY
                        && COAT.load(Ordering::Relaxed) == 1
                    {
                        COAT.store(2, Ordering::Relaxed);
                    }
                    if $hash == rdr2_natives::APPLY_SHOP_ITEM_TO_PED && args[1] == COMP_COAT as u64 {
                        COAT.store(0, Ordering::Relaxed);
                    }
                    if FIT.load(Ordering::Relaxed) != 0 {
                        let bit = match args[1] as u32 {
                            COMP_HAT | rdr2_natives::PED_CATEGORY_HATS => 1,
                            COMP_COAT | rdr2_natives::PED_CATEGORY_COATS => 2,
                            COMP_SHIRT | rdr2_natives::PED_CATEGORY_SHIRTS_FULL => 4,
                            _ => 0,
                        };
                        if $hash == rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY
                            && !(FIT.load(Ordering::Relaxed) == 2 && bit == 4)
                        {
                            MISSING.fetch_or(bit, Ordering::Relaxed);
                        } else if $hash == rdr2_natives::APPLY_SHOP_ITEM_TO_PED {
                            MISSING.fetch_and(!bit, Ordering::Relaxed);
                        }
                    }
                    CALLS.lock().unwrap().push(($hash, args));
                }
            };
        }
        rec_handler!(mock_apply, rdr2_natives::APPLY_SHOP_ITEM_TO_PED, 5);
        rec_handler!(mock_set_tag, rdr2_natives::SET_META_PED_TAG, 9);
        rec_handler!(
            mock_remove_cat,
            rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
            4
        );
        rec_handler!(
            mock_wear_state,
            rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE,
            6
        );
        rec_handler!(mock_update_var, rdr2_natives::UPDATE_PED_VARIATION, 6);
        rec_handler!(mock_reset_flag, rdr2_natives::SET_PED_RESET_FLAG, 3);

        CALLS.lock().unwrap().clear();
        let mut table = LiveNativeHandlerTable::new();
        table.register(rdr2_natives::DOES_ENTITY_EXIST, mock_does_exist);
        table.register(rdr2_natives::GET_ENTITY_MODEL, mock_does_exist);
        table.register(rdr2_natives::GET_META_PED_TYPE, mock_does_exist);
        table.register(rdr2_natives::GET_SHOP_ITEM_NUM_WEARABLE_STATES, mock_variants);
        table.register(rdr2_natives::GET_SHOP_ITEM_WEARABLE_STATE_BY_INDEX, mock_variant);
        table.register(rdr2_natives::GET_NUM_COMPONENTS_IN_PED, mock_num_comps);
        table.register(rdr2_natives::GET_SHOP_PED_COMPONENT_AT_INDEX, mock_comp_at_idx);
        table.register(rdr2_natives::GET_SHOP_PED_COMPONENT_CATEGORY, mock_comp_cat);
        table.register(rdr2_natives::GET_META_PED_COMPONENT_CATEGORY, mock_render_cat);
        table.register(rdr2_natives::GET_META_PED_ASSET_GUID, mock_asset_guid);
        table.register(rdr2_natives::GET_META_PED_ASSET_TINT, mock_asset_tint);
        table.register(rdr2_natives::APPLY_SHOP_ITEM_TO_PED, mock_apply);
        table.register(rdr2_natives::SET_META_PED_TAG, mock_set_tag);
        table.register(
            rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
            mock_remove_cat,
        );
        table.register(
            rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE,
            mock_wear_state,
        );
        table.register(rdr2_natives::UPDATE_PED_VARIATION, mock_update_var);
        table.register(rdr2_natives::SET_PED_RESET_FLAG, mock_reset_flag);

        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        let ped = EntityHandle::new(42, 1);

        // 1. Snapshot & inside-out restore with SET_META_PED_TAG + single UPDATE_PED_VARIATION!
        assert!(ops.alloc_outfit_snapshot(ped, 1).is_none());
        assert!(ops.inner.active_outfits().is_empty());
        ops.test_owner = Some((42, 0x10000));
        ops.bind_safety_gate(&GATE);
        assert_eq!(ops.rendered_body_slots(ped), Err("gate"));
        assert_eq!(ops.probe_outfit_capture(ped, true), Err("gate"));
        GATE.observe(SessionProbe::SinglePlayer, false);
        assert_eq!(ops.probe_outfit_capture(ped, true), Err("state unknown"));
        // Slot evidence is independent of wearable-state ambiguity and requires no writes.
        let partial = ops.rendered_body_slots(ped).unwrap();
        assert_eq!(partial.model, 1);
        assert_eq!(partial.upper.unwrap().drawable, 0xD003);
        assert!(partial.lower.is_none());
        assert_eq!(ops.rendered_body_slots(EntityHandle::new(43, 1)), Err("binding"));
        FIT.store(1, Ordering::Relaxed);
        let full = ops.rendered_body_slots(ped).unwrap();
        assert_eq!(full.lower, Some(RenderedBodySlot {
            category: rdr2_natives::PED_CATEGORY_BODIES_LOWER, drawable: 0xD004,
            albedo: 0xA004, normal: 0xB004, material: 0xC004,
        }));
        BAD_SHOP.store(2, Ordering::Relaxed);
        assert_eq!(ops.rendered_body_slots(ped), Err("GUID"));
        BAD_SHOP.store(3, Ordering::Relaxed);
        assert_eq!(ops.rendered_body_slots(ped), Err("duplicate"));
        BAD_SHOP.store(4, Ordering::Relaxed);
        assert_eq!(ops.rendered_body_slots(ped), Err("count"));
        BAD_SHOP.store(5, Ordering::Relaxed);
        assert_eq!(ops.rendered_body_slots(ped), Err("unstable"));
        BAD_SHOP.store(0, Ordering::Relaxed);
        FIT.store(0, Ordering::Relaxed);
        assert!(CALLS.lock().unwrap().is_empty());
        STATE.store(42, Ordering::Relaxed); // Not a member of this component's states.
        assert_eq!(ops.probe_outfit_capture(ped, true), Err("state mismatch"));
        STATE.store(17, Ordering::Relaxed);
        for count in [0, 65] {
            VARIANT_COUNT.store(count, Ordering::Relaxed);
            assert_eq!(ops.probe_outfit_capture(ped, true), Err(if count == 0 { "state mismatch" } else { "variants" }));
            assert!(!ops.exact_coat_ready(ped, 0x10000));
            assert!(!ops.remove_exact_coat(ped, 0x10000));
        }
        VARIANT_COUNT.store(2, Ordering::Relaxed);
        STATE.store(9, Ordering::Relaxed);
        assert_eq!(ops.probe_outfit_capture(ped, true), Ok(4));
        VARIANT_COUNT.store(0, Ordering::Relaxed);
        STATE.store(u32::MAX, Ordering::Relaxed);
        assert_eq!(ops.probe_outfit_capture(ped, true), Err("state output"));
        STATE.store(0, Ordering::Relaxed);
        assert_eq!(ops.probe_outfit_capture(ped, true), Ok(4));
        VARIANT_COUNT.store(1, Ordering::Relaxed);
        STATE.store(17, Ordering::Relaxed);
        BAD_SHOP.store(1, Ordering::Relaxed);
        assert_eq!(ops.probe_outfit_capture(ped, true), Err("missing shop"));
        BAD_SHOP.store(2, Ordering::Relaxed);
        assert_eq!(ops.probe_outfit_capture(ped, true), Err("GUID"));
        BAD_SHOP.store(0, Ordering::Relaxed);
        TINT.store(u32::MAX, Ordering::Relaxed); // Missing output despite BOOL success.
        assert_eq!(ops.probe_outfit_capture(ped, true), Err("tint"));
        TINT.store(3, Ordering::Relaxed);
        assert_eq!(ops.probe_outfit_capture(ped, false), Err("gate"));
        assert_eq!(ops.probe_outfit_capture(EntityHandle::new(43, 1), true), Err("binding"));
        assert_eq!(ops.probe_outfit_capture(ped, true), Ok(4));
        assert!(ops.alloc_outfit_snapshot(ped, 1).is_none());
        let mut capture = [Rdr2ComponentSnapshot::default(); 128];
        assert_eq!(ops.stable_outfit(ped, 0x10000, 1, &mut capture), Ok(4));
        assert_eq!(capture[0].kind, ExactComponentKind::Retained);
        assert!(capture[1..4].iter().all(|c| c.wearable_state_hash == 17));
        assert!(!ops.restore_ped_shop_components(ped, 0x20000, 1, &capture[..4]));
        assert!(CALLS.lock().unwrap().is_empty());
        assert!(ops.restore_ped_shop_components(ped, 0x10000, 1, &capture[..4]));
        {
            let calls = CALLS.lock().unwrap();
            let applied: Vec<u32> = calls
                .iter()
                .filter(|(h, _)| *h == rdr2_natives::APPLY_SHOP_ITEM_TO_PED)
                .map(|(_, a)| a[1] as u32)
                .collect();
            assert_eq!(
                applied,
                vec![COMP_SHIRT, COMP_COAT, COMP_HAT],
                "restoration must strictly apply components inside-out!"
            );
            let tag_calls = calls
                .iter()
                .filter(|(h, _)| *h == rdr2_natives::SET_META_PED_TAG)
                .count();
            assert_eq!(tag_calls, 3, "retained tags must never be written");
            let var_calls = calls
                .iter()
                .filter(|(h, _)| *h == rdr2_natives::UPDATE_PED_VARIATION)
                .count();
            assert_eq!(var_calls, 1, "restore must flush with a SINGLE final UPDATE_PED_VARIATION");
        }

        TINT.store(4, Ordering::Relaxed);
        assert!(!ops.restore_ped_shop_components(ped, 0x10000, 1, &capture[..4]));

        TINT.store(3, Ordering::Relaxed);
        CALLS.lock().unwrap().clear();
        let (owner, saved) = ops.capture_exact_outfit(ped).unwrap();
        assert!(ops.exact_coat_ready(ped, owner));
        assert!(!ops.exact_coat_ready(ped, owner + 1));
        assert!(!ops.remove_exact_coat(ped, owner + 1));
        assert!(CALLS.lock().unwrap().is_empty());
        assert!(!ops.remove_exact_coat(ped, owner)); // Handler ran but did nothing.
        COAT.store(1, Ordering::Relaxed);
        assert!(ops.remove_exact_coat(ped, owner));
        assert_eq!(ops.capture_exact_outfit(ped).unwrap().1.count, 3);
        assert!(!ops.exact_coat_ready(ped, owner));
        CALLS.lock().unwrap().clear();
        assert!(!ops.restore_exact_outfit(ped, owner + 1, &saved));
        TINT.store(4, Ordering::Relaxed);
        assert!(!ops.restore_exact_outfit(ped, owner, &saved));
        assert!(CALLS.lock().unwrap().is_empty());
        TINT.store(3, Ordering::Relaxed);
        assert!(ops.restore_exact_outfit(ped, owner, &saved));
        assert_eq!(ops.capture_exact_outfit(ped).unwrap().1, saved);
        assert_eq!(CALLS.lock().unwrap().iter()
            .filter(|(h, _)| *h == rdr2_natives::APPLY_SHOP_ITEM_TO_PED).count(), 1);

        assert_eq!(ops.fitting_clothing_count(ped, owner), None); // Missing lower layer.
        FIT.store(1, Ordering::Relaxed);
        VARIANT_COUNT.store(0, Ordering::Relaxed);
        STATE.store(0, Ordering::Relaxed);
        let (_, fitting) = ops.capture_exact_outfit(ped).unwrap();
        assert_eq!(ops.fitting_clothing_count(ped, owner), Some(3));
        assert_eq!(fitting.count, 8);
        let coat = single_coat(&fitting).unwrap();
        assert_eq!(coat.kind, ExactComponentKind::Stateless);
        assert_eq!((coat.drawable_hash, coat.material_hash, coat.palette_hash), (0xD001, 0, 0));
        CALLS.lock().unwrap().clear();
        assert!(!ops.remove_fitting_clothing(ped, owner, &saved));
        assert!(!ops.remove_fitting_clothing(ped, owner + 1, &fitting));
        assert!(CALLS.lock().unwrap().is_empty());
        assert!(ops.remove_fitting_clothing(ped, owner, &fitting));
        assert_eq!(ops.fitting_clothing_count(ped, owner), None);
        assert!(ops.restore_exact_outfit(ped, owner, &fitting));
        assert_eq!(ops.capture_exact_outfit(ped).unwrap().1, fitting);
        {
            let calls = CALLS.lock().unwrap();
            let values = |hash| calls.iter().filter(|(h, _)| *h == hash)
                .map(|(_, args)| args[1] as u32).collect::<Vec<_>>();
            assert!(values(rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE).is_empty());
            assert_eq!(values(rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY),
                [rdr2_natives::PED_CATEGORY_HATS, rdr2_natives::PED_CATEGORY_COATS,
                 rdr2_natives::PED_CATEGORY_SHIRTS_FULL]);
            assert_eq!(values(rdr2_natives::APPLY_SHOP_ITEM_TO_PED), [COMP_SHIRT, COMP_COAT, COMP_HAT]);
        }
        FIT.store(2, Ordering::Relaxed);
        CALLS.lock().unwrap().clear();
        assert!(!ops.remove_fitting_clothing(ped, owner, &fitting));
        assert_eq!(ops.capture_exact_outfit(ped).unwrap().1, fitting);
        assert_eq!(CALLS.lock().unwrap().iter()
            .filter(|(h, _)| *h == rdr2_natives::APPLY_SHOP_ITEM_TO_PED)
            .map(|(_, args)| args[1] as u32).collect::<Vec<_>>(), [COMP_COAT, COMP_HAT]);
        FIT.store(0, Ordering::Relaxed);

        // 2. Surgical RemoveCategory (4 args) + WearableState (6 args) + ComponentSwap!
        CALLS.lock().unwrap().clear();
        ops.apply_garment_action(
            ped,
            backlot_bridge::GarmentSlotId::Outerwear.as_u8(),
            2,
            GarmentActionKind::RemoveCategory {
                category_hash: rdr2_natives::PED_CATEGORY_COATS,
                drop_as_prop: false,
            },
            0.0,
        );
        ops.apply_garment_action(
            ped,
            backlot_bridge::GarmentSlotId::Outerwear.as_u8(), // coats: the mock ped wears COMP_COAT
            1,
            GarmentActionKind::WearableState {
                state_hash: 0xDEAD_BEEF,
            },
            2.0,
        );
        ops.apply_garment_action(
            ped,
            0,
            0,
            GarmentActionKind::ComponentSwap {
                item_hash: 0x5555_1234,
                drawable_id: 0,
                texture_id: 0,
                drop_as_prop: false,
            },
            1.0,
        );
        {
            let calls = CALLS.lock().unwrap();
            let rem = calls
                .iter()
                .find(|(h, _)| *h == rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY)
                .expect("remove category called");
            assert_eq!(rem.1.len(), 4);
            assert_eq!(rem.1[1] as u32, rdr2_natives::PED_CATEGORY_COATS);

            let ws = calls
                .iter()
                .find(|(h, _)| *h == rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE)
                .expect("wearable state called");
            assert_eq!(ws.1.len(), 6, "UPDATE_SHOP_ITEM_WEARABLE_STATE must pass all 6 args");
            assert_eq!(ws.1[2] as u32, 0xDEAD_BEEF);
        }

        // 3. Config-driven SET_PED_RESET_FLAG: default None calls 0 natives; configured IDs emit exact flags!
        CALLS.lock().unwrap().clear();
        ops.set_ped_ik_control(ped, true, true, true);
        assert!(
            CALLS.lock().unwrap().is_empty(),
            "unconfigured IK reset flags must NEVER guess an unverified flag index"
        );
        ops.configure_ped_ik_reset_flags(PedIkResetFlagConfig {
            disable_leg_ik_flag: Some(111),
            disable_torso_ik_flag: None,
            disable_head_ik_flag: Some(222),
        });
        ops.set_ped_ik_control(ped, true, true, true);
        {
            let calls = CALLS.lock().unwrap();
            let flag_ids: Vec<i32> = calls
                .iter()
                .filter(|(h, _)| *h == rdr2_natives::SET_PED_RESET_FLAG)
                .map(|(_, a)| a[1] as i32)
                .collect();
            assert_eq!(flag_ids, vec![111, 222]);
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn native_probe_counts_separate_unavailable_failed_and_downgraded_sweeps() {
        unsafe extern "C" fn start_ray(ctx: *mut ScrNativeCallContext) {
            (*ctx).set_result_u64(1);
        }
        unsafe extern "C" fn start_sweep(ctx: *mut ScrNativeCallContext) {
            (*ctx).set_result_u64(2);
        }
        unsafe extern "C" fn result(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            // Pending sweep, ready ray with no hit.
            c.set_result_u64(if c.arg_u64(0) == Some(2) { 1 } else { 2 });
        }

        let sweep = WorldProbeRequest {
            start: [0.0; 3],
            end: [1.0, 0.0, 0.0],
            shape: WorldProbeShape::SweptSphere { radius_m: 0.25 },
            mask: WorldProbeMask::WORLD,
            ignore: Vec::new(),
        };
        let mut table = LiveNativeHandlerTable::new();
        table.register(rdr2_natives::GET_SHAPE_TEST_RESULT, result);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        let mut counts = WorldProbeCounts::default();
        ops.probe_world_batch_into(std::slice::from_ref(&sweep), &mut [None], &mut counts);
        assert_eq!(counts.unsupported, 1);

        ops.direct_natives.register(rdr2_natives::START_SHAPE_TEST_SWEPT_SPHERE, start_sweep);
        ops.probe_world_batch_into(std::slice::from_ref(&sweep), &mut [None], &mut counts);
        assert_eq!(counts.failed, 1);
        ops.direct_natives.register(rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE, start_ray);
        ops.probe_world_batch_into(&[sweep], &mut [None], &mut counts);
        assert_eq!(counts, WorldProbeCounts {
            unsupported: 1, failed: 1, degraded: 1, ..Default::default()
        });
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_ops_probe_world_batch_and_direct_rage_nearby_discovery_work() {
        use std::sync::Mutex;

        static PROBE_MASKS: Mutex<Vec<(u64, i32)>> = Mutex::new(Vec::new());

        unsafe extern "C" fn mock_los_probe(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let flags = c.arg_u64(6).unwrap_or(0) as i32;
            PROBE_MASKS
                .lock()
                .unwrap()
                .push((rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE, flags));
            c.set_result_u64(101); // static world ray handle
        }
        unsafe extern "C" fn mock_swept_sphere(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let radius = f32::from_bits(c.arg_u64(6).unwrap_or(0) as u32);
            let flags = c.arg_u64(7).unwrap_or(0) as i32;
            assert!((radius - 0.12).abs() < 1e-4);
            PROBE_MASKS
                .lock()
                .unwrap()
                .push((rdr2_natives::START_SHAPE_TEST_SWEPT_SPHERE, flags));
            c.set_result_u64(202); // vehicle swept-sphere handle
        }
        unsafe extern "C" fn mock_shape_result(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let handle = c.arg_u64(0).unwrap_or(0) as i32;
            *(c.arg_u64(1).unwrap_or(0) as *mut u64) = 1; // hit = true
            let end_p = c.arg_u64(2).unwrap_or(0) as *mut ScrVector3;
            let norm_p = c.arg_u64(3).unwrap_or(0) as *mut ScrVector3;
            let ent_p = c.arg_u64(4).unwrap_or(0) as *mut u64;
            (*end_p).x = 1.0;
            (*end_p).y = 2.0;
            (*end_p).z = 0.0;
            (*norm_p).x = 0.0;
            (*norm_p).y = 0.0;
            (*norm_p).z = 1.0;
            *ent_p = if handle == 202 { 555 } else { 0 };
            c.set_result_u64(2); // SHAPETEST_STATUS_RESULTS_READY
        }
        unsafe extern "C" fn mock_is_ped(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let id = c.arg_u64(0).unwrap_or(0) as i32;
            c.set_result_u64(u64::from(id == 10 || id == 11));
        }
        unsafe extern "C" fn mock_is_veh(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let id = c.arg_u64(0).unwrap_or(0) as i32;
            c.set_result_u64(u64::from(id == 555 || id == 556));
        }
        unsafe extern "C" fn mock_entity_coords(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            c.result_storage[0] = 10.0f32.to_bits() as u64;
            c.result_storage[1] = 20.0f32.to_bits() as u64;
            c.result_storage[2] = 3.0f32.to_bits() as u64;
        }
        unsafe extern "C" fn mock_entity_rot(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            c.result_storage[0] = 0.0f32.to_bits() as u64;
            c.result_storage[1] = 0.0f32.to_bits() as u64;
            c.result_storage[2] = 90.0f32.to_bits() as u64;
        }
        unsafe extern "C" fn mock_player_ped(ctx: *mut ScrNativeCallContext) {
            (&mut *ctx).set_result_u64(10);
        }
        unsafe extern "C" fn mock_does_exist(ctx: *mut ScrNativeCallContext) {
            (&mut *ctx).set_result_u64(1);
        }
        unsafe extern "C" fn mock_entity_model(ctx: *mut ScrNativeCallContext) {
            (&mut *ctx).set_result_u64(0x1234_ABCD);
        }
        unsafe extern "C" fn mock_nearby_peds(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let buf = c.arg_u64(1).unwrap_or(0) as *mut u64;
            assert!(*buf >= 2);
            *buf.add(1) = 11;
            c.set_result_u64(1);
        }
        unsafe extern "C" fn mock_nearby_vehs(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let buf = c.arg_u64(1).unwrap_or(0) as *mut u64;
            assert!(*buf >= 2);
            *buf.add(1) = 556;
            c.set_result_u64(1);
        }

        PROBE_MASKS.lock().unwrap().clear();
        let mut table = LiveNativeHandlerTable::new();
        table.register(
            rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
            mock_los_probe,
        );
        table.register(rdr2_natives::START_SHAPE_TEST_SWEPT_SPHERE, mock_swept_sphere);
        table.register(rdr2_natives::GET_SHAPE_TEST_RESULT, mock_shape_result);
        table.register(rdr2_natives::IS_ENTITY_A_PED, mock_is_ped);
        table.register(rdr2_natives::IS_ENTITY_A_VEHICLE, mock_is_veh);
        table.register(rdr2_natives::GET_ENTITY_COORDS, mock_entity_coords);
        table.register(rdr2_natives::GET_ENTITY_ROTATION, mock_entity_rot);
        table.register(rdr2_natives::PLAYER_PED_ID, mock_player_ped);
        table.register(rdr2_natives::DOES_ENTITY_EXIST, mock_does_exist);
        table.register(rdr2_natives::GET_ENTITY_MODEL, mock_entity_model);
        table.register(rdr2_natives::GET_PED_NEARBY_PEDS, mock_nearby_peds);
        table.register(rdr2_natives::GET_PED_NEARBY_VEHICLES, mock_nearby_vehs);

        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);

        // 1. `raycast_surface` must use `WorldProbeMask::GROUND_DEFAULT` (19), never `-1`!
        let ray_hit = ops
            .raycast_surface([1.0, 2.0, 2.0], [0.0, 0.0, -1.0], 5.0, &[])
            .expect("raycast hit");
        assert!((ray_hit.distance - 2.0).abs() < 1e-4);
        assert_eq!(PROBE_MASKS.lock().unwrap()[0].1, 19);

        // 2. `probe_world_batch` handles Ray + SweptSphere + entity classification + transform!
        let batch_hits = ops.probe_world_batch(&[
            WorldProbeRequest {
                start: [1.0, 2.0, 2.0],
                end: [1.0, 2.0, -1.0],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: Vec::new(),
            },
            WorldProbeRequest {
                start: [1.0, 2.0, 2.0],
                end: [1.0, 2.0, -1.0],
                shape: WorldProbeShape::SweptSphere { radius_m: 0.12 },
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: Vec::new(),
            },
        ]);
        assert_eq!(batch_hits.len(), 2);
        assert_eq!(batch_hits[0].unwrap().entity_kind, ProbeEntityKind::StaticWorld);
        let veh_hit = batch_hits[1].unwrap();
        assert_eq!(veh_hit.entity_kind, ProbeEntityKind::Vehicle);
        assert_eq!(veh_hit.hit_entity, Some(EntityHandle::new(555, 1)));
        assert_eq!(veh_hit.entity_transform.unwrap().position, [10.0, 20.0, 3.0]);

        // 3. `DirectRage` `capture_snapshot` discovers nearby peds AND vehicles without ScriptHook!
        let mut snap = WorldSnapshot::with_capacity(8, 32, 4, 0);
        ops.capture_snapshot(1, &mut snap);
        assert_eq!(snap.actors.len(), 2, "player + nearby ped discovered in DirectRage");
        assert_eq!(snap.vehicles.len(), 1, "nearby vehicle discovered in DirectRage");
        assert_eq!(snap.vehicles[0].handle, EntityHandle::new(556, 1));
        assert_eq!(snap.actors[0].anatomy_key.ped_model_hash, 0x1234_ABCD);

        // 4. Encrypted RDR2 pool decryptors fail closed when is_set == 0 and round-trip when set.
        assert_eq!(decrypt_rdr2_ped_pool_ptr(0, 0x1234, 0x5678), 0);
        assert_eq!(decrypt_rdr2_vehicle_pool_ptr(0, 0x1234, 0x5678), 0);
        assert_eq!(decrypt_rdr2_object_pool_ptr(0, 0x1234, 0x5678), 0);
        let target_ptr = 0x0000_01F0_1234_5678u64;
        let key = 0x9E37_79B9_7F4A_7C15u64;
        let k_ped = key.rotate_left(32).rotate_right(2);
        let cl_ped = ((k_ped as u32) & 0x1F) + 3;
        let enc_ped = ((!target_ptr).rotate_right(32).rotate_right(cl_ped)) ^ k_ped;
        assert_eq!(decrypt_rdr2_ped_pool_ptr(1, key, enc_ped), target_ptr);
        assert!(is_rage_pool_slot_active(0x01));
        assert!(!is_rage_pool_slot_active(0x80));
    }

    #[test]
    fn win32_rage9_ops_two_bone_ik_pin_and_pelvis_offset_populate_and_clear_queue() {
        let bone_map = BoneIdMap::rdr2_rage8();
        let mk_bone = |bone_index: u16, canon_id: u16, parent_index: i16, name: &str| LiveRestBone {
            bone_index,
            engine_bone_id: bone_map.to_engine(CanonicalBoneId(canon_id)).0,
            parent_index,
            name: name.into(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: [0.0; 3],
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };

        // Construct a realistic multi-sub-skeleton snapshot with RAGE 8 split pelvis
        // (`SKEL_ROOT` -> `SKEL_Pelvis` + `SKEL_Spine_Root`) + all 4 IK limb chains.
        let snap = LiveEntitySkeletonSnapshot {
            entity_id: 77,
            entity_ptr: 0x0000_0100_0001_0000,
            cr_skeleton_ptr: 0x0000_0200_CAFE_BAB0,
            transforms_ptr: 0x0000_0200_1000_0000,
            parent_matrix_ptr: 0x0000_0200_2000_0000,
            num_sub_skeletons: 1,
            total_bones: 18,
            skel_scale: 1.0,
            parent_matrix: Some(RageMat34V::IDENTITY),
            sub_skeleton_attachments: vec![(0, 18, 0)],
            rest_bones: vec![
                mk_bone(0, backlot_bridge::bones::SKEL_ROOT, -1, "SKEL_ROOT"),
                mk_bone(1, backlot_bridge::bones::SKEL_PELVIS, 0, "SKEL_Pelvis"),
                LiveRestBone {
                    bone_index: 2,
                    engine_bone_id: 9999,
                    parent_index: 0,
                    name: "SKEL_Spine_Root".into(),
                    default_rot: [0.0, 0.0, 0.0, 1.0],
                    default_pos: [0.0; 3],
                    rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
                },
                mk_bone(3, backlot_bridge::bones::SKEL_SPINE0, 2, "SKEL_Spine0"),
                mk_bone(4, backlot_bridge::bones::SKEL_L_CLAVICLE, 3, "SKEL_L_Clavicle"),
                mk_bone(5, backlot_bridge::bones::SKEL_L_UPPER_ARM, 4, "SKEL_L_UpperArm"),
                mk_bone(6, backlot_bridge::bones::SKEL_L_FOREARM, 5, "SKEL_L_Forearm"),
                mk_bone(7, backlot_bridge::bones::SKEL_L_HAND, 6, "SKEL_L_Hand"),
                mk_bone(8, backlot_bridge::bones::SKEL_R_CLAVICLE, 3, "SKEL_R_Clavicle"),
                mk_bone(9, backlot_bridge::bones::SKEL_R_UPPER_ARM, 8, "SKEL_R_UpperArm"),
                mk_bone(10, backlot_bridge::bones::SKEL_R_FOREARM, 9, "SKEL_R_Forearm"),
                mk_bone(11, backlot_bridge::bones::SKEL_R_HAND, 10, "SKEL_R_Hand"),
                mk_bone(12, backlot_bridge::bones::SKEL_L_THIGH, 1, "SKEL_L_Thigh"),
                mk_bone(13, backlot_bridge::bones::SKEL_L_CALF, 12, "SKEL_L_Calf"),
                mk_bone(14, backlot_bridge::bones::SKEL_L_FOOT, 13, "SKEL_L_Foot"),
                mk_bone(15, backlot_bridge::bones::SKEL_R_THIGH, 1, "SKEL_R_Thigh"),
                mk_bone(16, backlot_bridge::bones::SKEL_R_CALF, 15, "SKEL_R_Calf"),
                mk_bone(17, backlot_bridge::bones::SKEL_R_FOOT, 16, "SKEL_R_Foot"),
            ],
            local_rotations: Vec::new(),
            local_positions: Vec::new(),
            object_positions: Vec::new(),
        };
        let cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &bone_map,
            &RetargetRigProfile::rage9_biped_v1(),
            1,
            &[],
            0,
            0,
        );

        let mut ops = Win32Rage9Ops::new_stub_fallback();
        ops.mode = LiveBackendMode::DirectRage;
        ops.last_trace_tick = 1;
        ops.live_skeleton_cache.insert(77, cached.clone());

        let actor = EntityHandle::new(77, 1);

        // Tick 1: Issue ONLY SetTwoBoneIkPin (LeftFoot + RightFoot + LeftHand) & SetPelvisOffset
        // inside a command batch with ZERO pose layers — actor MUST publish into CrSkeletonWriteQueue!
        Rage9NativeOps::begin_command_batch(&mut ops, 1);
        Rage9NativeOps::set_pelvis_offset(&mut ops, actor, [0.0, 0.0, -0.09], 0.85);
        Rage9NativeOps::set_two_bone_ik_pin(
            &mut ops,
            actor,
            LimbSlot::LeftFoot,
            [-0.10, 0.0, 0.08],
            [-0.10, 0.35, 0.45],
            1.0,
        );
        Rage9NativeOps::set_two_bone_ik_pin(
            &mut ops,
            actor,
            LimbSlot::RightFoot,
            [0.10, 0.0, 0.08],
            [0.10, 0.35, 0.45],
            1.0,
        );
        Rage9NativeOps::set_two_bone_ik_pin(
            &mut ops,
            actor,
            LimbSlot::LeftHand,
            [-0.25, 0.40, 1.10],
            [-0.45, 0.0, 1.00],
            0.75,
        );
        // Not yet published until end_command_batch!
        assert!(!ops.skeleton_queue().has_active_overrides());
        Rage9NativeOps::end_command_batch(&mut ops, 1);
        assert!(ops.skeleton_queue().has_active_overrides());

        let (pins, _effs, pel_off, pel_idx, pel_parent) = ops
            .skeleton_queue()
            .acquire_live_ik_snapshot(snap.cr_skeleton_ptr, 18, true)
            .expect("live IK & pelvis snapshot published");
        assert_eq!(pel_idx, 0, "RAGE 8 split-pelvis routes offset onto SKEL_ROOT");
        assert_eq!(pel_parent, -1);
        assert_eq!(pel_off, Some(([0.0, 0.0, -0.09], 0.85)));

        let lh = pins[LimbSlot::LeftHand as usize].expect("LeftHand pin resolved");
        assert_eq!((lh.upper_parent_idx, lh.upper_idx, lh.mid_idx, lh.end_idx), (4, 5, 6, 7));
        assert!(!lh.keep_end_level, "hands must NOT force keep_end_level");

        assert!(pins[LimbSlot::RightHand as usize].is_none());

        let lf = pins[LimbSlot::LeftFoot as usize].expect("LeftFoot pin resolved");
        assert_eq!((lf.upper_parent_idx, lf.upper_idx, lf.mid_idx, lf.end_idx), (1, 12, 13, 14));
        assert!(lf.keep_end_level, "LeftFoot must enable keep_end_level");

        let rf = pins[LimbSlot::RightFoot as usize].expect("RightFoot pin resolved");
        assert_eq!((rf.upper_parent_idx, rf.upper_idx, rf.mid_idx, rf.end_idx), (1, 15, 16, 17));
        assert!(rf.keep_end_level, "RightFoot must enable keep_end_level");

        // Tick 2: Add a pose layer and then stop it — actor MUST stay active because IK pins remain!
        Rage9NativeOps::begin_command_batch(&mut ops, 2);
        Rage9NativeOps::apply_bone_pose_overrides(
            &mut ops,
            actor,
            500,
            1,
            false,
            1.0,
            &[BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_SPINE0,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_translation: None,
                local_scale: None,
                weight: 1.0,
            }],
        );
        Rage9NativeOps::stop_layered_clip(&mut ops, actor, 0, 0.1);
        Rage9NativeOps::end_command_batch(&mut ops, 2);
        assert!(
            ops.skeleton_queue().has_active_overrides(),
            "actor must stay active while IK pins & pelvis offset remain"
        );

        // Tick 3: Clear ALL pins and pelvis offset with weight = 0.0 -> queue clears cleanly!
        Rage9NativeOps::begin_command_batch(&mut ops, 3);
        Rage9NativeOps::set_pelvis_offset(&mut ops, actor, [0.0; 3], 0.0);
        Rage9NativeOps::set_two_bone_ik_pin(&mut ops, actor, LimbSlot::LeftFoot, [0.0; 3], [0.0; 3], 0.0);
        Rage9NativeOps::set_two_bone_ik_pin(&mut ops, actor, LimbSlot::RightFoot, [0.0; 3], [0.0; 3], 0.0);
        Rage9NativeOps::set_two_bone_ik_pin(&mut ops, actor, LimbSlot::LeftHand, [0.0; 3], [0.0; 3], 0.0);
        Rage9NativeOps::end_command_batch(&mut ops, 3);
        assert!(
            !ops.skeleton_queue().has_active_overrides(),
            "queue must clear cleanly once all pins & pelvis offsets are zeroed"
        );
        assert!(ops
            .skeleton_queue()
            .acquire_live_ik_snapshot(snap.cr_skeleton_ptr, 18, true)
            .is_none());

        // Also verify Rage9Bridge end-to-end dispatch in StubFallback (records into `inner` AND
        // populates `CrSkeletonWriteQueue` when a cached skeleton is present).
        let mut stub_ops = Win32Rage9Ops::new_stub_fallback();
        let stub_actor = stub_ops.stub_inner_mut().spawn_actor(
            77,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        stub_ops
            .live_skeleton_cache
            .insert(Win32Rage9Ops::resolve_entity_id(stub_actor), cached);
        let mut bridge = Rage9Bridge::new(stub_ops);
        bridge.bind_current_thread_as_script_fiber();
        let mut world_snap = WorldSnapshot::with_capacity(4, 0, 0, 0);
        bridge.capture_snapshot(1, &mut world_snap);
        let bridge_cmds = [
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SetTwoBoneIkPin {
                    actor: stub_actor,
                    limb: LimbSlot::RightFoot,
                    target_world: [0.10, 0.0, 0.08],
                    pole_world: [0.10, 0.35, 0.45],
                    weight: 1.0,
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SetPelvisOffset {
                    actor: stub_actor,
                    delta_world: [0.0, 0.0, -0.05],
                    weight: 1.0,
                },
            },
        ];
        assert_eq!(bridge.execute_commands(1, &bridge_cmds), 0);
        assert_eq!(bridge.ops().stub_inner().recorded_calls().len(), 2);
        assert!(bridge.ops().skeleton_queue().has_active_overrides());
        assert!(bridge
            .ops()
            .skeleton_queue()
            .acquire_live_ik_snapshot(snap.cr_skeleton_ptr, 18, true)
            .is_some());
    }

    #[test]
    fn cached_live_skeleton_auto_detects_rest_facing_and_propagates_to_all_pose_layers() {
        let bone_map = BoneIdMap::rdr2_rage8();
        let mk_bone = |idx: u16, canon_id: u16, parent: i16, name: &str, pos: [f32; 3]| LiveRestBone {
            bone_index: idx,
            engine_bone_id: bone_map.to_engine(CanonicalBoneId(canon_id)).0,
            parent_index: parent,
            name: name.to_string(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: pos,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };

        let make_snap = |l_sh_x: f32, r_sh_x: f32, include_arms: bool| {
            let mut rest_bones = vec![
                mk_bone(0, backlot_bridge::bones::SKEL_ROOT, -1, "SKEL_ROOT", [0.0, 0.0, 0.0]),
                mk_bone(1, backlot_bridge::bones::SKEL_PELVIS, 0, "SKEL_Pelvis", [0.0, 0.0, 0.95]),
                LiveRestBone {
                    bone_index: 2,
                    engine_bone_id: 9999,
                    parent_index: 0,
                    name: "SKEL_Spine_Root".into(),
                    default_rot: [0.0, 0.0, 0.0, 1.0],
                    default_pos: [0.0, 0.0, 0.95],
                    rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
                },
                mk_bone(3, backlot_bridge::bones::SKEL_SPINE0, 2, "SKEL_Spine0", [0.0, 0.0, 0.12]),
                mk_bone(4, backlot_bridge::bones::SKEL_SPINE2, 3, "SKEL_Spine2", [0.0, 0.0, 0.34]),
                mk_bone(5, backlot_bridge::bones::SKEL_L_THIGH, 1, "SKEL_L_Thigh", [l_sh_x * 0.5, 0.0, -0.05]),
                mk_bone(6, backlot_bridge::bones::SKEL_R_THIGH, 1, "SKEL_R_Thigh", [r_sh_x * 0.5, 0.0, -0.05]),
                LiveRestBone {
                    bone_index: 7,
                    engine_bone_id: 46240,
                    parent_index: 4,
                    name: "FACIAL_jaw".into(),
                    default_rot: [0.0, 0.0, 0.0, 1.0],
                    default_pos: [0.0, 0.0, 0.25],
                    rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
                },
            ];
            if include_arms {
                rest_bones.push(mk_bone(
                    8,
                    backlot_bridge::bones::SKEL_L_UPPER_ARM,
                    4,
                    "SKEL_L_UpperArm",
                    [l_sh_x, 0.0, 0.05],
                ));
                rest_bones.push(mk_bone(
                    9,
                    backlot_bridge::bones::SKEL_R_UPPER_ARM,
                    4,
                    "SKEL_R_UpperArm",
                    [r_sh_x, 0.0, 0.05],
                ));
            }
            LiveEntitySkeletonSnapshot {
                entity_id: 88,
                entity_ptr: 0x10000,
                cr_skeleton_ptr: 0x0000_0200_8888_0000,
                transforms_ptr: 0x30000,
                parent_matrix_ptr: 0x40000,
                num_sub_skeletons: 1,
                total_bones: rest_bones.len() as u32,
                skel_scale: 1.0,
                parent_matrix: None,
                sub_skeleton_attachments: vec![(0, rest_bones.len() as u16, 0)],
                rest_bones,
                local_rotations: Vec::new(),
                local_positions: Vec::new(),
                object_positions: Vec::new(),
            }
        };

        // 1) Retail RDR2 `-Y`-forward rest pose (`L_UpperArm = +0.20`, `R_UpperArm = -0.20`) -> 0 deg Identity!
        let biped_profile = RetargetRigProfile::rage9_biped_v1();
        let rdr2_cached = build_cached_live_skeleton_from_snapshot(
            &make_snap(0.20, -0.20, true),
            &bone_map,
            &biped_profile,
            1,
            &[],
            0,
            0,
        );
        assert_eq!(rdr2_cached.canon_to_rest_obj_rot, [0.0, 0.0, 0.0, 1.0]);
        assert!(rdr2_cached.canon_to_rest_yaw_deg.abs() < 1e-4);

        // Verify ALL 3 ResolvedPoseLayer types (root additive trans, pre-skin body + split-pelvis
        // SKEL_Spine_Root, and post-facial) receive `canon_to_rest_obj_rot == Identity`!
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        ops.live_skeleton_cache.insert(88, rdr2_cached);
        let actor = EntityHandle::new(88, 1);
        let jaw_id = backlot_bridge::resolve_bone_id("FACIAL_jaw");
        ops.apply_bone_pose_overrides(
            actor,
            777,
            1,
            false,
            1.0,
            &[
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_PELVIS,
                    local_rotation: Some(glam::Quat::from_rotation_x(0.2).to_array()),
                    local_translation: Some([0.12, 0.0, 0.0]),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_L_UPPER_ARM,
                    local_rotation: Some(
                        glam::Quat::from_rotation_y(core::f32::consts::FRAC_PI_2).to_array(),
                    ),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: jaw_id,
                    local_rotation: Some(glam::Quat::from_rotation_x(0.1).to_array()),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
            ],
        );
        let frame = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("published frame");
        assert_eq!(frame.actors.len(), 1);
        let layers = &frame.actors[0].resolved_layers;
        assert_eq!(layers.len(), 3, "root trans + pre-skin + post-facial layers expected");
        let root_layer = layers
            .iter()
            .find(|l| l.priority == 5 && l.mode == PoseLayerMode::Override)
            .expect("full-body override clip must emit Override root translation layer");
        assert_eq!(
            root_layer.canon_to_rest_obj_rot,
            DEFAULT_CANON_TO_REST_OBJ_ROT,
            "SKEL_ROOT translation (parent=-1) must map into RAGE entity space via R_z(pi)"
        );
        for layer in layers.iter().filter(|l| l.priority != 5) {
            assert_eq!(
                layer.canon_to_rest_obj_rot,
                [0.0, 0.0, 0.0, 1.0],
                "child-bone layers under SKEL_ROOT must inherit RDR2 0 deg crSkeletonData alignment"
            );
        }
        // Confirm split-pelvis SKEL_Spine_Root (bone_index 2) is inside pre-skin layer with 0 deg align.
        let pre_skin = layers
            .iter()
            .find(|l| {
                l.priority == 10
                    && l.mode == PoseLayerMode::Override
                    && l.pass == CrSkeletonPassOrder::PostAnimPreSkinning
            })
            .expect("pre-skin layer");
        assert!(pre_skin.writes.iter().any(|w| w.bone_index == 2));

        // Confirm `additive == true` keeps `PoseLayerMode::Additive` on the root layer.
        ops.apply_bone_pose_overrides(
            actor,
            778,
            2,
            true,
            1.0,
            &[BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_PELVIS,
                local_rotation: None,
                local_translation: Some([0.05, 0.0, 0.0]),
                local_scale: None,
                weight: 1.0,
            }],
        );
        let add_frame = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("published additive frame");
        assert!(
            add_frame.actors[0]
                .resolved_layers
                .iter()
                .any(|l| l.priority == 5 && l.mode == PoseLayerMode::Additive),
            "additive clip must preserve PoseLayerMode::Additive on SKEL_ROOT translation"
        );

        // 2) `+Y`-forward rest pose (`L_UpperArm = -0.20`, `R_UpperArm = +0.20`) -> 180 deg R_z(PI)!
        let plus_y_cached = build_cached_live_skeleton_from_snapshot(
            &make_snap(-0.20, 0.20, true),
            &bone_map,
            &biped_profile,
            1,
            &[],
            0,
            0,
        );
        assert_eq!(plus_y_cached.canon_to_rest_obj_rot, DEFAULT_CANON_TO_REST_OBJ_ROT);
        assert!((plus_y_cached.canon_to_rest_yaw_deg - 180.0).abs() < 1e-4);

        // 3) Armless custom rig falls back cleanly to `SKEL_L_Thigh` / `SKEL_R_Thigh`!
        let armless_cached = build_cached_live_skeleton_from_snapshot(
            &make_snap(0.20, -0.20, false),
            &bone_map,
            &biped_profile,
            1,
            &[],
            0,
            0,
        );
        assert_eq!(armless_cached.canon_to_rest_obj_rot, [0.0, 0.0, 0.0, 1.0]);
        assert!(armless_cached.canon_to_rest_yaw_deg.abs() < 1e-4);
    }

    #[test]
    #[allow(clippy::approx_constant)]
    fn skel_root_explicit_override_preserves_entity_plus_y_facing_on_rdr2_and_plus_y_rigs() {
        let bone_map = BoneIdMap::rdr2_rage8();
        let biped_profile = RetargetRigProfile::rage9_biped_v1();
        let mk = |idx: u16, canon_id: u16, parent: i16, name: &str, rot: [f32; 4], pos: [f32; 3]| {
            LiveRestBone {
                bone_index: idx,
                engine_bone_id: bone_map.to_engine(CanonicalBoneId(canon_id)).0,
                parent_index: parent,
                name: name.to_string(),
                default_rot: rot,
                default_pos: pos,
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_rest_local_rot: rot,
                retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
            }
        };

        // Case A: Retail RDR2 Arthur skeleton where `SKEL_ROOT.default_rot = R_z(180 deg)` puts
        // bind-pose shoulders at `L = +X, R = -X` (`-Y`-forward), while live RAGE entity space
        // faces `+Y` (`SET_ENTITY_HEADING = 270 deg` -> East `+X`, Left = `-X` = World North).
        let mut rdr2_bones = vec![
            mk(0, backlot_bridge::bones::SKEL_ROOT, -1, "SKEL_ROOT", [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
            mk(1, backlot_bridge::bones::SKEL_PELVIS, 0, "SKEL_Pelvis", [0.0, 0.707107, 0.0, 0.707107], [0.0, 0.0, 0.95]),
            mk(2, backlot_bridge::bones::SKEL_SPINE2, 0, "SKEL_Spine2", [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 1.40]),
            mk(3, backlot_bridge::bones::SKEL_L_UPPER_ARM, 2, "SKEL_L_UpperArm", [0.0, 0.0, 0.0, 1.0], [0.18, 0.0, 0.05]),
            mk(4, backlot_bridge::bones::SKEL_R_UPPER_ARM, 2, "SKEL_R_UpperArm", [0.0, 0.0, 0.0, 1.0], [-0.18, 0.0, 0.05]),
        ];
        // Note: `Spine2` has `default_rot = R_z(180 deg)` under `SKEL_ROOT = R_z(180 deg)`, so
        // `rest_obj_rot[Spine2] = I` and `L_UpperArm = [+0.18, 0, 1.45]` (`+X`), `R_UpperArm = [-0.18, 0, 1.45]` (`-X`)!
        let rdr2_len = rdr2_bones.len();
        compute_live_rest_object_rotations(&mut rdr2_bones, &[(0, rdr2_len, None)]);
        let rdr2_snap = LiveEntitySkeletonSnapshot {
            entity_id: 64258,
            entity_ptr: 0x10000,
            cr_skeleton_ptr: 0x0000_0200_6425_8000,
            transforms_ptr: 0x30000,
            parent_matrix_ptr: 0x40000,
            num_sub_skeletons: 1,
            total_bones: rdr2_bones.len() as u32,
            skel_scale: 1.0,
            parent_matrix: None,
            sub_skeleton_attachments: vec![(0, rdr2_bones.len() as u16, 0)],
            rest_bones: rdr2_bones.clone(),
            local_rotations: Vec::new(),
            local_positions: Vec::new(),
            object_positions: Vec::new(),
        };
        let rdr2_cached = build_cached_live_skeleton_from_snapshot(
            &rdr2_snap,
            &bone_map,
            &biped_profile,
            1,
            &[],
            0,
            0,
        );
        assert_eq!(rdr2_cached.canon_to_rest_obj_rot, [0.0, 0.0, 0.0, 1.0]);
        assert!(
            glam::Quat::from_array(rdr2_cached.live_root_rest_rot)
                .angle_between(glam::Quat::IDENTITY)
                < 1e-4,
            "RDR2 live_root_rest_rot must pre-align to Identity so SKEL_ROOT faces Entity +Y"
        );

        let mut ops = Win32Rage9Ops::new_stub_fallback();
        ops.live_skeleton_cache.insert(64258, rdr2_cached);
        let actor = EntityHandle::new(64258, 1);

        // Simulate a `.bclip` frame (like TonicCare / CorridorQA) that explicitly drives BOTH
        // `SKEL_ROOT` (`identity rot`, `[0,0,0]` trans) and `SKEL_Pelvis` (`[0, -0.05, 0.02]`
        // forward+up canonical delta).
        ops.apply_bone_pose_overrides(
            actor,
            901,
            0,
            false,
            1.0,
            &[
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_ROOT,
                    local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                    local_translation: Some([0.0, 0.0, 0.0]),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_PELVIS,
                    local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                    local_translation: Some([0.0, -0.05, 0.02]),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_SPINE2,
                    local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
            ],
        );
        let frame = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("published frame");
        let layers = &frame.actors[0].resolved_layers;
        // `SKEL_ROOT` (bone 0) MUST appear ONLY in priority 5 root layer, NEVER in pre_skin!
        let pre_skin = layers
            .iter()
            .find(|l| l.priority == 10)
            .expect("pre_skin layer");
        assert!(
            !pre_skin.writes.iter().any(|w| w.bone_index == 0),
            "SKEL_ROOT must never be written in bind-pose pre_skin layer"
        );
        let root_layer = layers
            .iter()
            .find(|l| l.priority == 5)
            .expect("root layer");
        assert_eq!(root_layer.canon_to_rest_obj_rot, DEFAULT_CANON_TO_REST_OBJ_ROT);
        assert_eq!(root_layer.writes.len(), 1);
        assert_eq!(
            root_layer.writes[0].local_translation,
            Some([0.0, -0.05, 0.02]),
            "SKEL_ROOT zero translation must not clobber SKEL_Pelvis routed translation"
        );

        // Apply onto live `RageTransformV` starting from worst-case backward `SKEL_ROOT = R_z(pi)`
        // and rebuild `m_ObjectTransforms`: Arthur MUST face Entity `+Y` (`L = -X`, `R = +X`)!
        let mut locals: Vec<RageTransformV> = rdr2_bones
            .iter()
            .map(|b| RageTransformV {
                rotation: b.default_rot,
                translation: [b.default_pos[0], b.default_pos[1], b.default_pos[2], 0.0],
                scale: [1.0, 1.0, 1.0, 1.0],
            })
            .collect();
        apply_resolved_pose_layers_to_transform_v(
            layers,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            1.0,
            false,
            &mut locals,
        );
        assert!(
            locals[0].rotation_quat().angle_between(glam::Quat::IDENTITY) < 1e-4,
            "live SKEL_ROOT must rotate to Identity (Entity +Y forward), got {:?}",
            locals[0].rotation
        );
        assert!(
            (locals[0].translation[1] - 0.05).abs() < 1e-4
                && (locals[0].translation[2] - 0.02).abs() < 1e-4,
            "canonical -Y forward delta must map to Entity +Y forward (+0.05), got {:?}",
            locals[0].translation
        );
        let eval_objects = |locs: &[RageTransformV], pars: &[i16]| -> Vec<glam::Vec3> {
            let mut pos = vec![glam::Vec3::ZERO; locs.len()];
            let mut rot = vec![glam::Quat::IDENTITY; locs.len()];
            for i in 0..locs.len() {
                let p = pars[i];
                let (pp, pr) = if p >= 0 {
                    (pos[p as usize], rot[p as usize])
                } else {
                    (glam::Vec3::ZERO, glam::Quat::IDENTITY)
                };
                pos[i] = pp + pr.mul_vec3(locs[i].translation_vec3());
                rot[i] = (pr * locs[i].rotation_quat()).normalize();
            }
            pos
        };
        let parents: Vec<i16> = rdr2_bones.iter().map(|b| b.parent_index).collect();
        let objects = eval_objects(&locals, &parents);
        assert!(
            objects[3].x < -0.15 && objects[4].x > 0.15,
            "Arthur shoulders must face Entity +Y (L=-X, R=+X), got L={:?} R={:?}",
            objects[3],
            objects[4]
        );

        // Case B: Explicit non-zero canonical root yaw (+30 deg CCW around +Z) rotates live
        // `SKEL_ROOT` by +30 deg CCW around +Z in Entity space!
        let yaw30 = glam::Quat::from_rotation_z(30.0_f32.to_radians());
        ops.apply_bone_pose_overrides(
            actor,
            902,
            0,
            false,
            1.0,
            &[BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_ROOT,
                local_rotation: Some(yaw30.to_array()),
                local_translation: None,
                local_scale: None,
                weight: 1.0,
            }],
        );
        let yaw_frame = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("yaw frame");
        let mut yaw_locals = locals.clone();
        apply_resolved_pose_layers_to_transform_v(
            &yaw_frame.actors[0].resolved_layers,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            1.0,
            false,
            &mut yaw_locals,
        );
        assert!(
            yaw_locals[0].rotation_quat().angle_between(yaw30) < 1e-4,
            "canonical +30 deg root yaw must produce +30 deg live Entity yaw, got {:?}",
            yaw_locals[0].rotation
        );

        // Case C: Standard `+Y`-forward rig (`SKEL_ROOT.default_rot = I`, `L = -X`, `R = +X`)
        // ALSO keeps `SKEL_ROOT = Identity` (Entity `+Y` forward) under the exact same clip!
        let mut plus_y_bones = vec![
            mk(0, backlot_bridge::bones::SKEL_ROOT, -1, "SKEL_ROOT", [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0]),
            mk(1, backlot_bridge::bones::SKEL_PELVIS, 0, "SKEL_Pelvis", [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.95]),
            mk(2, backlot_bridge::bones::SKEL_SPINE2, 1, "SKEL_Spine2", [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.45]),
            mk(3, backlot_bridge::bones::SKEL_L_UPPER_ARM, 2, "SKEL_L_UpperArm", [0.0, 0.0, 0.0, 1.0], [-0.18, 0.0, 0.05]),
            mk(4, backlot_bridge::bones::SKEL_R_UPPER_ARM, 2, "SKEL_R_UpperArm", [0.0, 0.0, 0.0, 1.0], [0.18, 0.0, 0.05]),
        ];
        let plus_y_len = plus_y_bones.len();
        compute_live_rest_object_rotations(&mut plus_y_bones, &[(0, plus_y_len, None)]);
        let plus_y_snap = LiveEntitySkeletonSnapshot {
            entity_id: 99001,
            entity_ptr: 0x10000,
            cr_skeleton_ptr: 0x0000_0200_9900_1000,
            transforms_ptr: 0x30000,
            parent_matrix_ptr: 0x40000,
            num_sub_skeletons: 1,
            total_bones: plus_y_bones.len() as u32,
            skel_scale: 1.0,
            parent_matrix: None,
            sub_skeleton_attachments: vec![(0, plus_y_bones.len() as u16, 0)],
            rest_bones: plus_y_bones.clone(),
            local_rotations: Vec::new(),
            local_positions: Vec::new(),
            object_positions: Vec::new(),
        };
        let plus_y_cached = build_cached_live_skeleton_from_snapshot(
            &plus_y_snap,
            &bone_map,
            &biped_profile,
            1,
            &[],
            0,
            0,
        );
        assert_eq!(plus_y_cached.canon_to_rest_obj_rot, DEFAULT_CANON_TO_REST_OBJ_ROT);
        assert!(
            glam::Quat::from_array(plus_y_cached.live_root_rest_rot)
                .angle_between(glam::Quat::IDENTITY)
                < 1e-4
        );
        ops.live_skeleton_cache.insert(99001, plus_y_cached);
        let plus_actor = EntityHandle::new(99001, 1);
        ops.apply_bone_pose_overrides(
            plus_actor,
            903,
            0,
            false,
            1.0,
            &[BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_ROOT,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_translation: Some([0.0, -0.05, 0.0]),
                local_scale: None,
                weight: 1.0,
            }],
        );
        let py_frame = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("plus_y frame");
        let py_actor = py_frame
            .actors
            .iter()
            .find(|a| a.actor == plus_actor)
            .expect("plus_y actor");
        let mut py_locals: Vec<RageTransformV> = plus_y_bones
            .iter()
            .map(|b| RageTransformV {
                rotation: b.default_rot,
                translation: [b.default_pos[0], b.default_pos[1], b.default_pos[2], 0.0],
                scale: [1.0, 1.0, 1.0, 1.0],
            })
            .collect();
        apply_resolved_pose_layers_to_transform_v(
            &py_actor.resolved_layers,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            1.0,
            false,
            &mut py_locals,
        );
        assert!(py_locals[0].rotation_quat().angle_between(glam::Quat::IDENTITY) < 1e-4);
        let py_parents: Vec<i16> = plus_y_bones.iter().map(|b| b.parent_index).collect();
        let py_objects = eval_objects(&py_locals, &py_parents);
        assert!(
            py_objects[3].x < -0.15 && py_objects[4].x > 0.15,
            "+Y-forward rig shoulders must also stay facing Entity +Y, got L={:?} R={:?}",
            py_objects[3],
            py_objects[4]
        );
    }

    #[test]
    #[allow(clippy::approx_constant)]
    fn build_cached_live_skeleton_wires_tpose_retarget_tight_self_collision_and_inspect_counters() {
        let bone_map = BoneIdMap::rdr2_rage8();
        let mk = |idx: u16, canon_id: u16, parent: i16, name: &str, rot: [f32; 4], pos: [f32; 3]| {
            LiveRestBone {
                bone_index: idx,
                engine_bone_id: bone_map.to_engine(CanonicalBoneId(canon_id)).0,
                parent_index: parent,
                name: name.to_string(),
                default_rot: rot,
                default_pos: pos,
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_rest_local_rot: rot,
                retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
            }
        };
        let mut rest_bones = vec![
            mk(0, backlot_bridge::bones::SKEL_ROOT, -1, "SKEL_ROOT", [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
            mk(1, backlot_bridge::bones::SKEL_PELVIS, 0, "SKEL_Pelvis", [0.0, 0.707107, 0.0, 0.707107], [0.0, 0.0, 0.95]),
            mk(2, backlot_bridge::bones::SKEL_SPINE2, 0, "SKEL_Spine2", [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 1.40]),
            mk(3, backlot_bridge::bones::SKEL_L_CLAVICLE, 2, "SKEL_L_Clavicle", [1.0, 0.0, 0.0, 0.0], [0.05, 0.0, 0.05]),
            mk(4, backlot_bridge::bones::SKEL_L_UPPER_ARM, 3, "SKEL_L_UpperArm", [0.002053, -0.325861, 0.148025, 0.933755], [0.15, 0.0, 0.0]),
            mk(5, backlot_bridge::bones::SKEL_L_FOREARM, 4, "SKEL_L_Forearm", [-0.009861, -0.026928, 0.244864, 0.969133], [0.2995225, 0.0, 0.0]),
            mk(6, backlot_bridge::bones::SKEL_L_HAND, 5, "SKEL_L_Hand", [0.0, 0.0, 0.0, 1.0], [0.25878483, 0.0, 0.0]),
            mk(7, backlot_bridge::bones::SKEL_R_CLAVICLE, 2, "SKEL_R_Clavicle", [0.0, 0.0, 1.0, 0.0], [-0.05, 0.0, 0.05]),
            mk(8, backlot_bridge::bones::SKEL_R_UPPER_ARM, 7, "SKEL_R_UpperArm", [-0.002051, 0.325869, 0.148016, 0.933754], [0.15, 0.0, 0.0]),
            mk(9, backlot_bridge::bones::SKEL_R_FOREARM, 8, "SKEL_R_Forearm", [0.009859, 0.026925, 0.244865, 0.969133], [0.29952362, 0.0, 0.0]),
            mk(10, backlot_bridge::bones::SKEL_R_HAND, 9, "SKEL_R_Hand", [0.0, 0.0, 0.0, 1.0], [0.25878355, 0.0, 0.0]),
        ];
        let bone_count = rest_bones.len();
        compute_live_rest_object_rotations(&mut rest_bones, &[(0, bone_count, None)]);
        let snap = LiveEntitySkeletonSnapshot {
            entity_id: 64514,
            entity_ptr: 0x10000,
            cr_skeleton_ptr: 0x0000_0200_6451_4000,
            transforms_ptr: 0x30000,
            parent_matrix_ptr: 0x40000,
            num_sub_skeletons: 1,
            total_bones: rest_bones.len() as u32,
            skel_scale: 1.0,
            parent_matrix: None,
            sub_skeleton_attachments: vec![(0, rest_bones.len() as u16, 0)],
            rest_bones,
            local_rotations: Vec::new(),
            local_positions: Vec::new(),
            object_positions: Vec::new(),
        };

        let cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &bone_map,
            &RetargetRigProfile::rage9_biped_v1(),
            1,
            &[],
            0,
            0,
        );
        // Elliptical self-collision parameters derived directly from `rest_metrics` (zero magic multipliers!).
        let m = cached.rest_metrics;
        assert!(cached.self_collision.enabled);
        let expected_hw = 0.5 * (f32::from(m.chest_width_mm.max(m.waist_width_mm)) / 1000.0);
        let expected_df = f32::from(m.chest_anterior_mm.max(m.belly_anterior_mm)) / 1000.0;
        let expected_db = f32::from(m.chest_posterior_mm.max(m.belly_posterior_mm)) / 1000.0;
        let expected_pe = f32::from(m.pelvis_anterior_mm.max(m.pelvis_posterior_mm)) / 1000.0;
        let expected_ar = f32::from(m.effective_arm_radius_mm()) / 1000.0;
        assert!((cached.self_collision.torso_half_width_m - expected_hw).abs() < 1e-6);
        assert!((cached.self_collision.torso_depth_front_m - expected_df).abs() < 1e-6);
        assert!((cached.self_collision.torso_depth_back_m - expected_db).abs() < 1e-6);
        assert!((cached.self_collision.torso_pelvis_ext_m - expected_pe).abs() < 1e-6);
        assert!((cached.self_collision.arm_radius_m - expected_ar).abs() < 1e-6);
        assert!((cached.self_collision.soft_margin_m - 0.5 * expected_ar).abs() < 1e-6);

        // Verify uniform root-basis `canonical_bone_indices` pre-alignment on RDR2 (`SKEL_ROOT.default_rot = R_z(pi)`):
        // - `SKEL_ROOT`: `R_z(pi) * R_z(pi) = Identity`
        // - `SKEL_Pelvis`: `R_z(pi) * (R_z(pi) * R_y(90 deg)) = R_y(90 deg)`
        let (_, _, root_live_rest) = cached
            .canonical_bone_indices
            .iter()
            .copied()
            .find(|&(cid, _, _)| cid == backlot_bridge::bones::SKEL_ROOT)
            .expect("SKEL_ROOT in canonical_bone_indices");
        let (_, _, pel_live_rest) = cached
            .canonical_bone_indices
            .iter()
            .copied()
            .find(|&(cid, _, _)| cid == backlot_bridge::bones::SKEL_PELVIS)
            .expect("SKEL_Pelvis in canonical_bone_indices");
        assert!(
            glam::Quat::from_array(root_live_rest).angle_between(glam::Quat::IDENTITY) < 1e-4,
            "RDR2 SKEL_ROOT live_rest_obj_rot must pre-align to Identity, got {root_live_rest:?}"
        );
        let ry_90 = glam::Quat::from_rotation_y(core::f32::consts::FRAC_PI_2);
        assert!(
            glam::Quat::from_array(pel_live_rest).angle_between(ry_90) < 1e-4,
            "RDR2 SKEL_Pelvis live_rest_obj_rot must pre-align to R_y(90 deg), got {pel_live_rest:?}"
        );

        // Verify `RetargetRigProfile::quadruped_v1()` dynamically swaps target limb directions
        // (`L_UpperArm` aligns to `-Z` instead of `+X`, and `L_Hand` is held world-level).
        let quad_cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &bone_map,
            &RetargetRigProfile::quadruped_v1(),
            1,
            &[],
            0,
            0,
        );
        let quad_l_upper = quad_cached
            .resolve_bone(backlot_bridge::bones::SKEL_L_UPPER_ARM, &bone_map)
            .expect("quad L_UpperArm");
        let biped_l_upper_q = glam::Quat::from_array(
            cached
                .resolve_bone(backlot_bridge::bones::SKEL_L_UPPER_ARM, &bone_map)
                .unwrap()
                .retarget_rest_local_rot,
        );
        let quad_l_upper_q = glam::Quat::from_array(quad_l_upper.retarget_rest_local_rot);
        assert!(
            biped_l_upper_q.angle_between(quad_l_upper_q).to_degrees() > 75.0,
            "quadruped_v1 (-Z forelegs) must produce distinct ~90 deg retarget frame vs rage9_biped_v1 (+X arms)"
        );

        let l_upper = cached
            .resolve_bone(backlot_bridge::bones::SKEL_L_UPPER_ARM, &bone_map)
            .expect("L_UpperArm cached")
            .clone();
        let l_forearm = cached
            .resolve_bone(backlot_bridge::bones::SKEL_L_FOREARM, &bone_map)
            .expect("L_Forearm cached")
            .clone();
        let q_def_u = glam::Quat::from_array(l_upper.default_rot);
        let q_ret_u = glam::Quat::from_array(l_upper.retarget_rest_local_rot);
        assert!(
            q_def_u.angle_between(q_ret_u).to_degrees() > 35.0,
            "Arthur's ~39.3 deg A-pose upper arm must be straightened in retarget_rest_local_rot"
        );
        let q_p_raw = glam::Quat::from_array(l_forearm.parent_rest_obj_rot);
        let q_p_ret = glam::Quat::from_array(l_forearm.retarget_parent_rest_obj_rot);
        assert!(
            q_p_raw.angle_between(q_p_ret).to_degrees() > 35.0,
            "L_Forearm must inherit straightened virtual parent orientation"
        );

        // Verify `apply_bone_pose_overrides` wires `retarget_rest_local_rot` & `retarget_parent_rest_obj_rot`.
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        ops.configure_retarget_profile(RetargetRigProfile::quadruped_v1());
        assert_eq!(ops.retarget_profile, RetargetRigProfile::quadruped_v1());
        ops.configure_retarget_profile(RetargetRigProfile::rage9_biped_v1());
        ops.live_skeleton_cache.insert(64514, cached);
        let actor = EntityHandle::new(64514, 1);
        ops.apply_bone_pose_overrides(
            actor,
            888,
            1,
            false,
            1.0,
            &[
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_L_UPPER_ARM,
                    local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_L_FOREARM,
                    local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
            ],
        );
        let frame = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("published frame");
        let pre_skin = &frame.actors[0].resolved_layers[0];
        let w_u = pre_skin.writes.iter().find(|w| w.bone_index == 4).unwrap();
        let w_f = pre_skin.writes.iter().find(|w| w.bone_index == 5).unwrap();
        assert_eq!(w_u.rest_local_rot, l_upper.retarget_rest_local_rot);
        assert_eq!(w_u.parent_rest_obj_rot, l_upper.retarget_parent_rest_obj_rot);
        assert_eq!(w_f.rest_local_rot, l_forearm.retarget_rest_local_rot);
        assert_eq!(w_f.parent_rest_obj_rot, l_forearm.retarget_parent_rest_obj_rot);

        // Verify new Stage-1 & IK telemetry fields on `LiveSkeletonInspectResult` serde round-trip.
        let inspect = LiveSkeletonInspectResult {
            ok: true,
            hook_pre_expr_calls: 123,
            hook_pre_expr_dofs_written: 4567,
            hook_ik_pins_solved: 89,
            ..LiveSkeletonInspectResult::default()
        };
        let json = serde_json::to_string(&inspect).expect("serialize inspect");
        let parsed: LiveSkeletonInspectResult = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed.hook_pre_expr_calls, 123);
        assert_eq!(parsed.hook_pre_expr_dofs_written, 4567);
        assert_eq!(parsed.hook_ik_pins_solved, 89);
    }

    #[test]
    fn facial_semantic_roles_resolve_rdr2_fb_and_gta_facial_into_post_facial_pass() {
        let bone_map = BoneIdMap::rdr2_rage8();
        let make_bone = |idx: u16, parent: i16, eng_id: u16, name: &str, pos: [f32; 3]| LiveRestBone {
            bone_index: idx,
            parent_index: parent,
            engine_bone_id: eng_id,
            name: name.to_string(),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: pos,
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let mut rest_bones = vec![
            make_bone(0, -1, 0, "SKEL_ROOT", [0.0, 0.0, 0.0]),
            make_bone(1, 0, 56200, "SKEL_Pelvis", [0.0, 0.0, 0.98]),
            make_bone(2, 1, 21030, "SKEL_Head", [0.0, 0.0, 0.65]),
            make_bone(3, 2, 46240, "FB_Jaw_000", [0.0, 0.04, -0.05]),
            make_bone(4, 2, 21550, "FB_L_CheekBone_000", [-0.05, 0.06, -0.02]),
            make_bone(5, 2, 21551, "FB_L_CheekInner_000", [-0.045, 0.07, -0.04]),
            make_bone(6, 2, 19336, "FB_R_CheekBone_000", [0.05, 0.06, -0.02]),
            make_bone(7, 3, 20623, "FB_LowerLip_000", [0.0, 0.08, -0.03]),
            make_bone(8, 2, 61839, "FB_UpperLip_000", [0.0, 0.08, -0.04]),
            make_bone(9, 2, 29868, "FB_L_Lip_Corner_000", [-0.03, 0.08, -0.045]),
        ];
        let bone_count = rest_bones.len();
        compute_live_rest_object_rotations(&mut rest_bones, &[(0, bone_count, None)]);
        let snap = LiveEntitySkeletonSnapshot {
            entity_id: 777,
            entity_ptr: 0x1000_0000,
            cr_skeleton_ptr: 0x2000_0000,
            transforms_ptr: 0x3000_0000,
            parent_matrix_ptr: 0x4000_0000,
            num_sub_skeletons: 1,
            total_bones: rest_bones.len() as u32,
            skel_scale: 1.0,
            parent_matrix: None,
            sub_skeleton_attachments: vec![(0, rest_bones.len() as u16, 0)],
            rest_bones,
            local_rotations: Vec::new(),
            local_positions: Vec::new(),
            object_positions: Vec::new(),
        };
        let cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &bone_map,
            &RetargetRigProfile::rage9_biped_v1(),
            1,
            &[],
            0,
            0,
        );

        // Soft cheek inner (`idx 5`) must outrank bony cheekbone (`idx 4`), while right cheek falls
        // back cleanly to `FB_R_CheekBone_000` (`idx 6`).
        let jaw_id = backlot_bridge::resolve_bone_id("@role:face.jaw");
        let cheek_l_id = backlot_bridge::resolve_bone_id("@role:face.cheek_l");
        let cheek_r_id = backlot_bridge::resolve_bone_id("@role:face.cheek_r");
        let lip_low_id = backlot_bridge::resolve_bone_id("@role:face.lip_lower");
        assert_eq!(cached.bones_by_resolved_id.get(&jaw_id).unwrap().bone_index, 3);
        assert_eq!(cached.bones_by_resolved_id.get(&cheek_l_id).unwrap().bone_index, 5);
        assert_eq!(cached.bones_by_resolved_id.get(&cheek_r_id).unwrap().bone_index, 6);
        assert_eq!(cached.bones_by_resolved_id.get(&lip_low_id).unwrap().bone_index, 7);

        let mut ops = Win32Rage9Ops::new_stub_fallback();
        ops.live_skeleton_cache.insert(777, cached);
        let actor = EntityHandle::new(777, 1);
        ops.apply_bone_pose_overrides(
            actor,
            9001,
            42,
            true,
            1.0,
            &[
                BonePoseOverride {
                    bone_id: jaw_id,
                    local_rotation: Some(glam::Quat::from_rotation_x(25.0f32.to_radians()).to_array()),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: cheek_l_id,
                    local_rotation: None,
                    local_translation: Some([0.008, 0.0, 0.0]),
                    local_scale: Some([1.08, 1.08, 1.08]),
                    weight: 1.0,
                },
            ],
        );
        let frame = ops
            .skeleton_queue()
            .consume_latest(|f, _| f.clone())
            .expect("published facial frame");
        assert_eq!(frame.actors.len(), 1);
        let post_facial = frame.actors[0]
            .resolved_layers
            .iter()
            .find(|l| l.pass == CrSkeletonPassOrder::PostFacialAndHelper)
            .expect("@role:face.* overrides must route to Stage 2 PostFacialAndHelper");
        assert!(post_facial.writes.iter().any(|w| w.bone_index == 3));
        assert!(post_facial
            .writes
            .iter()
            .any(|w| w.bone_index == 5 && w.local_scale == Some([1.08, 1.08, 1.08])));
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_live_prop_streams_spawns_attaches_collision_off_and_detaches_cleanly() {
        use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use std::sync::Mutex;

        static LAST_HASH: AtomicU64 = AtomicU64::new(0);
        static MODEL_LOADED: AtomicBool = AtomicBool::new(false);
        static ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static CALL_LOG: Mutex<Vec<(u64, Vec<u64>)>> = Mutex::new(Vec::new());
        static RET: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

        unsafe extern "C" fn sh_reg(_h: *mut core::ffi::c_void, _f: crate::scripthook_rdr2::ScriptMainFn) {}
        unsafe extern "C" fn sh_unreg(_h: *mut core::ffi::c_void) {}
        unsafe extern "C" fn sh_wait(_ms: u32) {}
        unsafe extern "C" fn sh_init(hash: u64) {
            LAST_HASH.store(hash, Ordering::SeqCst);
            if let Ok(mut g) = ARGS.lock() {
                g.clear();
            }
        }
        unsafe extern "C" fn sh_push(arg: u64) {
            if let Ok(mut g) = ARGS.lock() {
                g.push(arg);
            }
        }
        unsafe extern "C" fn sh_call() -> *mut u64 {
            let h = LAST_HASH.load(Ordering::SeqCst);
            let args_snapshot = ARGS.lock().map(|g| g.clone()).unwrap_or_default();
            if let Ok(mut log) = CALL_LOG.lock() {
                log.push((h, args_snapshot.clone()));
            }
            match h {
                crate::rdr2_natives::PLAYER_PED_ID => RET[0].store(77, Ordering::SeqCst),
                crate::rdr2_natives::IS_MODEL_VALID => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_ENTITY_MODEL => RET[0].store(123, Ordering::SeqCst),
                crate::rdr2_natives::HAS_MODEL_LOADED => {
                    RET[0].store(u64::from(MODEL_LOADED.load(Ordering::SeqCst)), Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_ENTITY_COORDS => {
                    RET[0].store(1.0f32.to_bits() as u64, Ordering::SeqCst);
                    RET[1].store(2.0f32.to_bits() as u64, Ordering::SeqCst);
                    RET[2].store(3.0f32.to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_PED_BONE_INDEX => RET[0].store(57, Ordering::SeqCst),
                crate::rdr2_natives::CREATE_OBJECT => RET[0].store(8801, Ordering::SeqCst),
                crate::rdr2_natives::DOES_ENTITY_EXIST => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_FRAME_TIME => {
                    RET[0].store((1.0f32 / 60.0).to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_ENTITY_HEIGHT_ABOVE_GROUND => {
                    RET[0].store(0.99f32.to_bits() as u64, Ordering::SeqCst);
                }
                _ => RET[0].store(0, Ordering::SeqCst),
            }
            RET.as_ptr() as *mut u64
        }

        CALL_LOG.lock().unwrap().clear();
        MODEL_LOADED.store(false, Ordering::SeqCst);
        let sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
        );
        let mut ops = Win32Rage9Ops::from_scripthook(sh);
        let prop_hash = backlot_bridge::hash_canonical_str("p_bottlemedicine01x");
        ops.register_prop_names(&[(prop_hash, "p_bottlemedicine01x".to_string())]);
        let actor = EntityHandle::new(77, 1);

        // Tick 1: model not yet loaded -> queued asynchronously without blocking.
        ops.attach_prop(
            actor,
            10,
            prop_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            [0.08, 0.02, -0.01],
            [90.0, 0.0, 0.0],
        );
        assert_eq!(ops.pending_prop_attaches.len(), 1);
        assert!(ops.attached_live_props.is_empty());

        // Tick 2: model finishes streaming -> capture_snapshot spawns & attaches cleanly.
        MODEL_LOADED.store(true, Ordering::SeqCst);
        let mut world = WorldSnapshot::default();
        ops.capture_snapshot(1, &mut world);
        assert!(ops.pending_prop_attaches.is_empty());
        assert_eq!(ops.attached_live_props.len(), 1);
        assert_eq!(
            ops.attached_live_props
                .get(&(actor, 10, prop_hash))
                .unwrap()
                .object_handle,
            8801
        );

        let log = CALL_LOG.lock().unwrap().clone();
        let create_call = log
            .iter()
            .find(|(h, _)| *h == crate::rdr2_natives::CREATE_OBJECT)
            .expect("CREATE_OBJECT must be invoked");
        assert_eq!(create_call.1[0], u64::from(crate::rdr2_natives::joaat("p_bottlemedicine01x")));
        assert_eq!(create_call.1[4], 0, "isNetwork MUST be false in single-player");
        let col_call = log
            .iter()
            .find(|(h, _)| *h == crate::rdr2_natives::SET_ENTITY_COLLISION)
            .expect("SET_ENTITY_COLLISION(false, false) must be invoked");
        assert_eq!(col_call.1[0], 8801);
        assert_eq!(col_call.1[1], 0);
        let attach_call = log
            .iter()
            .find(|(h, _)| *h == crate::rdr2_natives::ATTACH_ENTITY_TO_ENTITY)
            .expect("ATTACH_ENTITY_TO_ENTITY must be invoked");
        assert_eq!(attach_call.1[0], 8801);
        assert_eq!(attach_call.1[1], 77);
        assert_eq!(attach_call.1[2], 57);

        // Detach must detach and delete the live entity cleanly with zero leaks.
        ops.detach_prop(actor, 10, prop_hash);
        assert!(ops.attached_live_props.is_empty());
        let log2 = CALL_LOG.lock().unwrap().clone();
        assert!(log2.iter().any(|(h, a)| *h == crate::rdr2_natives::DETACH_ENTITY && a[0] == 8801));
        assert!(log2.iter().any(|(h, _)| *h == crate::rdr2_natives::DELETE_ENTITY));
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_holds_a_scene_npc_where_the_scene_left_it_until_released() {
        use core::sync::atomic::{AtomicU64, Ordering};
        use std::sync::Mutex;

        static LAST_HASH: AtomicU64 = AtomicU64::new(0);
        static ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static CALL_LOG: Mutex<Vec<(u64, Vec<u64>)>> = Mutex::new(Vec::new());
        static NPC_POS: Mutex<[f32; 3]> = Mutex::new([10.0, 20.0, 30.0]);
        static NPC_HEADING: Mutex<f32> = Mutex::new(90.0);
        static RET: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

        unsafe extern "C" fn sh_reg(_h: *mut core::ffi::c_void, _f: crate::scripthook_rdr2::ScriptMainFn) {}
        unsafe extern "C" fn sh_unreg(_h: *mut core::ffi::c_void) {}
        unsafe extern "C" fn sh_wait(_ms: u32) {}
        unsafe extern "C" fn sh_init(hash: u64) {
            LAST_HASH.store(hash, Ordering::SeqCst);
            if let Ok(mut g) = ARGS.lock() {
                g.clear();
            }
        }
        unsafe extern "C" fn sh_push(arg: u64) {
            if let Ok(mut g) = ARGS.lock() {
                g.push(arg);
            }
        }
        unsafe extern "C" fn sh_call() -> *mut u64 {
            let h = LAST_HASH.load(Ordering::SeqCst);
            let args_snapshot = ARGS.lock().map(|g| g.clone()).unwrap_or_default();
            if let Ok(mut log) = CALL_LOG.lock() {
                log.push((h, args_snapshot));
            }
            match h {
                crate::rdr2_natives::PLAYER_PED_ID => RET[0].store(77, Ordering::SeqCst),
                crate::rdr2_natives::GET_ENTITY_MODEL => RET[0].store(123, Ordering::SeqCst),
                crate::rdr2_natives::GET_ENTITY_COORDS => {
                    let pos = NPC_POS.lock().map(|g| *g).unwrap_or([0.0; 3]);
                    for (slot, v) in RET.iter().zip(pos) {
                        slot.store(u64::from(v.to_bits()), Ordering::SeqCst);
                    }
                }
                crate::rdr2_natives::GET_ENTITY_HEADING => {
                    let hdg = NPC_HEADING.lock().map(|g| *g).unwrap_or(0.0);
                    RET[0].store(u64::from(hdg.to_bits()), Ordering::SeqCst);
                }
                crate::rdr2_natives::DOES_ENTITY_EXIST => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_FRAME_TIME => {
                    RET[0].store(u64::from((1.0f32 / 60.0).to_bits()), Ordering::SeqCst);
                }
                _ => RET[0].store(0, Ordering::SeqCst),
            }
            RET.as_ptr() as *mut u64
        }

        fn calls_for(hash: u64, ped: i32) -> Vec<Vec<u64>> {
            CALL_LOG
                .lock()
                .unwrap()
                .iter()
                .filter(|(h, args)| {
                    *h == hash && args.first() == Some(&crate::scripthook_rdr2::arg_i32(ped))
                })
                .map(|(_, args)| args.clone())
                .collect()
        }
        fn tick(ops: &mut Win32Rage9Ops, tick: &mut TickId) {
            let mut snap = WorldSnapshot::with_capacity(4, 0, 0, 0);
            *tick += 1;
            ops.capture_snapshot(*tick, &mut snap);
        }
        fn repins(ops: &Win32Rage9Ops) -> usize {
            ops.native_trace.iter().filter(|e| e.op == "HOLD_REPIN").count()
        }

        CALL_LOG.lock().unwrap().clear();
        let sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
        );
        let mut ops = Win32Rage9Ops::from_scripthook(sh);
        let player = EntityHandle::new(77, 1);
        let npc = EntityHandle::new(88, 1);
        let mut t: TickId = 0;
        tick(&mut ops, &mut t);

        // Scene start: both actors are locked. Only the NPC is held; the player is never pinned.
        ops.set_ambient_ai_lock(player, true);
        ops.set_ambient_ai_lock(npc, true);
        assert_eq!(ops.scene_holds.len(), 1);
        assert_eq!(ops.scene_holds[0].ped, 88);
        assert_eq!(calls_for(crate::rdr2_natives::TASK_STAND_STILL, 88).len(), 1);

        // Stage 2 begins: the runner clears every actor's tasks (which drops the stand-still),
        // then moves the NPC into alignment for a few ticks. The hold must not fight either.
        ops.cancel_navigation(npc);
        for _ in 0..5 {
            ops.set_actor_root_transform(npc, [10.0, 20.0, 29.0], [0.0, 0.0, 0.0, 1.0], true);
            *NPC_POS.lock().unwrap() = [10.2, 20.1, 30.0];
            tick(&mut ops, &mut t);
        }
        assert_eq!(repins(&ops), 0);
        assert_eq!(calls_for(crate::rdr2_natives::TASK_STAND_STILL, 88).len(), 1);

        // Once the scene stops moving the NPC, its position becomes the anchor and the
        // stand-still that Stage 2 cleared is issued again, exactly once.
        for _ in 0..(SCENE_HOLD_SETTLE_TICKS + 4) {
            tick(&mut ops, &mut t);
        }
        assert_eq!(
            ops.native_trace.iter().filter(|e| e.op == "HOLD_SETTLE").count(),
            1
        );
        assert_eq!(calls_for(crate::rdr2_natives::TASK_STAND_STILL, 88).len(), 2);
        assert_eq!(repins(&ops), 0);
        assert!(calls_for(crate::rdr2_natives::SET_ENTITY_COORDS_NO_OFFSET, 88)
            .iter()
            .all(|args| args[1] != u64::from(10.2f32.to_bits())));

        // Small shifts inside the tolerance are left alone.
        *NPC_POS.lock().unwrap() = [10.23, 20.1, 30.0];
        tick(&mut ops, &mut t);
        assert_eq!(repins(&ops), 0);

        // Another script walks the NPC off: it is put back on the anchor, facing the held
        // heading, with its tasks cleared and the stand-still issued again.
        *NPC_POS.lock().unwrap() = [10.9, 20.4, 30.0];
        *NPC_HEADING.lock().unwrap() = 200.0;
        tick(&mut ops, &mut t);
        assert_eq!(repins(&ops), 1);
        let put_back = calls_for(crate::rdr2_natives::SET_ENTITY_COORDS_NO_OFFSET, 88);
        let last = put_back.last().expect("NPC put back on its anchor");
        assert_eq!(last[1], u64::from(10.2f32.to_bits()));
        assert_eq!(last[2], u64::from(20.1f32.to_bits()));
        assert_eq!(last[3], u64::from(30.0f32.to_bits()));
        let headings = calls_for(crate::rdr2_natives::SET_ENTITY_HEADING, 88);
        assert_eq!(headings.last().unwrap()[1], u64::from(90.0f32.to_bits()));
        assert_eq!(calls_for(crate::rdr2_natives::TASK_STAND_STILL, 88).len(), 3);
        *NPC_POS.lock().unwrap() = [10.2, 20.1, 30.0];
        *NPC_HEADING.lock().unwrap() = 90.0;

        // Turning away on the spot counts as leaving too.
        *NPC_HEADING.lock().unwrap() = 130.0;
        tick(&mut ops, &mut t);
        assert_eq!(repins(&ops), 2);
        *NPC_HEADING.lock().unwrap() = 90.0;

        // A Backlot approach walk moves the actor on purpose: no put-back while it runs.
        ops.navigate_to_anchor(npc, [14.0, 20.0, 30.0], 0.0, 0.3, 1.4);
        *NPC_POS.lock().unwrap() = [12.0, 20.0, 30.0];
        for _ in 0..(SCENE_HOLD_SETTLE_TICKS + 4) {
            tick(&mut ops, &mut t);
        }
        assert_eq!(repins(&ops), 2);

        // Release: the hold is gone and the NPC may go where the game sends it.
        ops.set_ambient_ai_lock(npc, false);
        assert!(ops.scene_holds.is_empty());
        *NPC_POS.lock().unwrap() = [40.0, 20.0, 30.0];
        for _ in 0..(SCENE_HOLD_SETTLE_TICKS + 4) {
            tick(&mut ops, &mut t);
        }
        assert_eq!(repins(&ops), 2);
    }

    #[test]
    fn heading_delta_deg_wraps_across_north() {
        assert!((heading_delta_deg(350.0, 10.0) + 20.0).abs() < 1e-4);
        assert!((heading_delta_deg(10.0, 350.0) - 20.0).abs() < 1e-4);
        assert!((heading_delta_deg(180.0, 0.0).abs() - 180.0).abs() < 1e-4);
        assert!(heading_delta_deg(90.0, 90.0).abs() < 1e-4);
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_measures_live_prop_dimensions_populates_snapshot_and_clears_on_detach() {
        use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
        use std::sync::Mutex;

        static LAST_HASH: AtomicU64 = AtomicU64::new(0);
        static MODEL_LOADED: AtomicBool = AtomicBool::new(false);
        static NEXT_OBJ_ID: AtomicU32 = AtomicU32::new(9100);
        static ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static DIM_CALL_COUNT: AtomicU32 = AtomicU32::new(0);
        static RET: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

        unsafe extern "C" fn sh_reg(
            _h: *mut core::ffi::c_void,
            _f: crate::scripthook_rdr2::ScriptMainFn,
        ) {
        }
        unsafe extern "C" fn sh_unreg(_h: *mut core::ffi::c_void) {}
        unsafe extern "C" fn sh_wait(_ms: u32) {}
        unsafe extern "C" fn sh_init(hash: u64) {
            LAST_HASH.store(hash, Ordering::SeqCst);
            if let Ok(mut g) = ARGS.lock() {
                g.clear();
            }
        }
        unsafe extern "C" fn sh_push(arg: u64) {
            if let Ok(mut g) = ARGS.lock() {
                g.push(arg);
            }
        }
        unsafe extern "C" fn sh_call() -> *mut u64 {
            let h = LAST_HASH.load(Ordering::SeqCst);
            let args = ARGS.lock().map(|g| g.clone()).unwrap_or_default();
            let bottle_joaat = u64::from(crate::rdr2_natives::joaat("p_bottlemedicine01x"));
            let canteen_joaat = u64::from(crate::rdr2_natives::joaat("p_canteen01x"));
            match h {
                crate::rdr2_natives::PLAYER_PED_ID => RET[0].store(77, Ordering::SeqCst),
                crate::rdr2_natives::IS_MODEL_VALID => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_ENTITY_MODEL => RET[0].store(123, Ordering::SeqCst),
                crate::rdr2_natives::HAS_MODEL_LOADED => {
                    RET[0].store(u64::from(MODEL_LOADED.load(Ordering::SeqCst)), Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_ENTITY_COORDS => {
                    RET[0].store(1.0f32.to_bits() as u64, Ordering::SeqCst);
                    RET[1].store(2.0f32.to_bits() as u64, Ordering::SeqCst);
                    RET[2].store(3.0f32.to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_PED_BONE_INDEX => RET[0].store(57, Ordering::SeqCst),
                crate::rdr2_natives::CREATE_OBJECT => {
                    let obj = NEXT_OBJ_ID.fetch_add(1, Ordering::SeqCst);
                    RET[0].store(u64::from(obj), Ordering::SeqCst);
                }
                crate::rdr2_natives::DOES_ENTITY_EXIST => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_FRAME_TIME => {
                    RET[0].store((1.0f32 / 60.0).to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_ENTITY_HEIGHT_ABOVE_GROUND => {
                    RET[0].store(0.99f32.to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_MODEL_DIMENSIONS => {
                    DIM_CALL_COUNT.fetch_add(1, Ordering::SeqCst);
                    let model = args[0];
                    let min_ptr = args[1] as *mut ScrVector3;
                    let max_ptr = args[2] as *mut ScrVector3;
                    if !min_ptr.is_null() && !max_ptr.is_null() {
                        if model == bottle_joaat {
                            unsafe {
                                *min_ptr = ScrVector3::from_array([-0.025, -0.025, -0.05]);
                                *max_ptr = ScrVector3::from_array([0.025, 0.025, 0.125]);
                            }
                        } else if model == canteen_joaat {
                            unsafe {
                                *min_ptr = ScrVector3::from_array([-0.055, -0.045, -0.08]);
                                *max_ptr = ScrVector3::from_array([0.055, 0.045, 0.08]);
                            }
                        }
                    }
                    RET[0].store(0, Ordering::SeqCst);
                }
                _ => RET[0].store(0, Ordering::SeqCst),
            }
            RET.as_ptr() as *mut u64
        }

        DIM_CALL_COUNT.store(0, Ordering::SeqCst);
        NEXT_OBJ_ID.store(9100, Ordering::SeqCst);
        MODEL_LOADED.store(false, Ordering::SeqCst);

        let sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
        );
        let mut ops = Win32Rage9Ops::from_scripthook(sh);
        let bottle_hash = backlot_bridge::hash_canonical_str("p_bottlemedicine01x");
        let canteen_hash = backlot_bridge::hash_canonical_str("p_canteen01x");
        ops.register_prop_names(&[
            (bottle_hash, "p_bottlemedicine01x".to_string()),
            (canteen_hash, "p_canteen01x".to_string()),
        ]);
        let actor = EntityHandle::new(77, 1);

        // 1. Deferred path: bottle model finishes loading on tick 1 -> measured ONCE via GET_MODEL_DIMENSIONS.
        ops.attach_prop(
            actor,
            10,
            bottle_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            [0.08, 0.02, -0.01],
            [90.0, 0.0, 0.0],
        );
        assert_eq!(DIM_CALL_COUNT.load(Ordering::SeqCst), 0);

        MODEL_LOADED.store(true, Ordering::SeqCst);
        let mut world = WorldSnapshot::with_capacity(4, 32, 0, 0);
        ops.capture_snapshot(1, &mut world);
        assert_eq!(DIM_CALL_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(world.attached_props.len(), 1);
        let bottle_snap = world
            .attached_prop_for(actor, backlot_bridge::bones::SKEL_R_HAND)
            .cloned()
            .expect("WorldSnapshot must emit measured bottle prop");
        assert_eq!(bottle_snap.prop_hash, bottle_hash);
        assert!((bottle_snap.bounds_half_extents[0] - 0.025).abs() < 1e-5);
        assert!((bottle_snap.bounds_half_extents[1] - 0.025).abs() < 1e-5);
        assert!((bottle_snap.bounds_half_extents[2] - 0.0875).abs() < 1e-5);
        assert!((bottle_snap.radius_m - 0.025).abs() < 1e-5);
        assert!((bottle_snap.length_m - 0.175).abs() < 1e-5);

        // PROP_ATTACH trace must record the measured bounds/radius/length for `backlot-cli live trace`.
        let traces = ops.recent_native_traces(8);
        let attach_trace = traces
            .iter()
            .rev()
            .find(|t| t.op == "PROP_ATTACH" && t.ok)
            .expect("PROP_ATTACH trace entry expected");
        assert!(
            attach_trace.detail.contains("r=0.025m") && attach_trace.detail.contains("len=0.175m"),
            "unexpected PROP_ATTACH trace detail: {}",
            attach_trace.detail
        );

        // Subsequent capture_snapshot ticks must make ZERO additional GET_MODEL_DIMENSIONS calls.
        ops.capture_snapshot(2, &mut world);
        ops.capture_snapshot(3, &mut world);
        assert_eq!(DIM_CALL_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(world.attached_props.len(), 1);

        // Attaching the same prop again with the same pose is a no-op; with a new pose it moves
        // the existing object (as the grasp solver's palm seat does) instead of spawning another.
        let reattach_count = |ops: &Win32Rage9Ops| {
            ops.recent_native_traces(32)
                .iter()
                .filter(|t| t.op == "PROP_REATTACH")
                .count()
        };
        ops.attach_prop(
            actor,
            10,
            bottle_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            [0.08, 0.02, -0.01],
            [90.0, 0.0, 0.0],
        );
        assert_eq!(reattach_count(&ops), 0);
        ops.attach_prop(
            actor,
            10,
            bottle_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            [0.08, 0.02, -0.0235],
            [90.0, 0.0, 0.0],
        );
        assert_eq!(reattach_count(&ops), 1);
        let reattach_trace = ops
            .recent_native_traces(32)
            .into_iter()
            .rev()
            .find(|t| t.op == "PROP_REATTACH")
            .expect("PROP_REATTACH trace entry expected");
        assert!(
            reattach_trace.ok && reattach_trace.detail.contains("obj=9100"),
            "the object spawned first must be the one that moves: {}",
            reattach_trace.detail
        );
        assert_eq!(NEXT_OBJ_ID.load(Ordering::SeqCst), 9101, "no second object is created");
        assert_eq!(DIM_CALL_COUNT.load(Ordering::SeqCst), 1, "the cached bounds are reused");
        ops.capture_snapshot(4, &mut world);
        assert_eq!(world.attached_props.len(), 1);
        // The moved pose is now the current one, so repeating it does nothing.
        ops.attach_prop(
            actor,
            10,
            bottle_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            [0.08, 0.02, -0.0235],
            [90.0, 0.0, 0.0],
        );
        assert_eq!(reattach_count(&ops), 1);

        // 2. Detach bottle & swap to wider canteen (immediate path: MODEL_LOADED already true).
        ops.detach_prop(actor, 10, bottle_hash);
        ops.capture_snapshot(4, &mut world);
        assert!(
            world.attached_props.is_empty(),
            "detach_prop must remove prop from WorldSnapshot::attached_props"
        );

        ops.attach_prop(
            actor,
            10,
            canteen_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            [0.05, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        );
        assert_eq!(DIM_CALL_COUNT.load(Ordering::SeqCst), 2);
        ops.capture_snapshot(5, &mut world);
        assert_eq!(DIM_CALL_COUNT.load(Ordering::SeqCst), 2);
        assert_eq!(world.attached_props.len(), 1);
        let canteen_snap = world
            .attached_prop_for(actor, backlot_bridge::bones::SKEL_R_HAND)
            .expect("WorldSnapshot must emit measured canteen prop");
        assert_eq!(canteen_snap.prop_hash, canteen_hash);
        assert!((canteen_snap.radius_m - 0.050).abs() < 1e-5);
        assert!((canteen_snap.length_m - 0.160).abs() < 1e-5);
        assert!(canteen_snap.radius_m > bottle_snap.radius_m);

        // 3. Actor cleanup via delete_entity also clears attached_props cleanly.
        ops.delete_entity(actor);
        ops.capture_snapshot(6, &mut world);
        assert!(
            world.attached_props.is_empty(),
            "actor deletion must clear its attached props from WorldSnapshot"
        );
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_rejects_degenerate_nan_inverted_and_huge_model_dimensions() {
        use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
        use std::sync::Mutex;

        static LAST_HASH: AtomicU64 = AtomicU64::new(0);
        static MODE_CASE: AtomicU32 = AtomicU32::new(0);
        static ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static RET: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

        unsafe extern "C" fn sh_reg(
            _h: *mut core::ffi::c_void,
            _f: crate::scripthook_rdr2::ScriptMainFn,
        ) {
        }
        unsafe extern "C" fn sh_unreg(_h: *mut core::ffi::c_void) {}
        unsafe extern "C" fn sh_wait(_ms: u32) {}
        unsafe extern "C" fn sh_init(hash: u64) {
            LAST_HASH.store(hash, Ordering::SeqCst);
            if let Ok(mut g) = ARGS.lock() {
                g.clear();
            }
        }
        unsafe extern "C" fn sh_push(arg: u64) {
            if let Ok(mut g) = ARGS.lock() {
                g.push(arg);
            }
        }
        unsafe extern "C" fn sh_call() -> *mut u64 {
            let h = LAST_HASH.load(Ordering::SeqCst);
            let args = ARGS.lock().map(|g| g.clone()).unwrap_or_default();
            match h {
                crate::rdr2_natives::PLAYER_PED_ID => RET[0].store(77, Ordering::SeqCst),
                crate::rdr2_natives::IS_MODEL_VALID => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::HAS_MODEL_LOADED => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_ENTITY_COORDS => {
                    RET[0].store(0, Ordering::SeqCst);
                    RET[1].store(0, Ordering::SeqCst);
                    RET[2].store(0, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_PED_BONE_INDEX => RET[0].store(57, Ordering::SeqCst),
                crate::rdr2_natives::CREATE_OBJECT => RET[0].store(9201, Ordering::SeqCst),
                crate::rdr2_natives::DOES_ENTITY_EXIST => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_FRAME_TIME => {
                    RET[0].store((1.0f32 / 60.0).to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_MODEL_DIMENSIONS => {
                    let min_ptr = args[1] as *mut ScrVector3;
                    let max_ptr = args[2] as *mut ScrVector3;
                    if !min_ptr.is_null() && !max_ptr.is_null() {
                        match MODE_CASE.load(Ordering::SeqCst) {
                            // 0 = zero/unloaded stub bounds
                            0 => unsafe {
                                *min_ptr = ScrVector3::from_array([0.0, 0.0, 0.0]);
                                *max_ptr = ScrVector3::from_array([0.0, 0.0, 0.0]);
                            },
                            // 1 = NaN in min/max
                            1 => unsafe {
                                *min_ptr = ScrVector3::from_array([f32::NAN, -0.02, -0.05]);
                                *max_ptr = ScrVector3::from_array([0.02, 0.02, 0.05]);
                            },
                            // 2 = inverted (max < min)
                            2 => unsafe {
                                *min_ptr = ScrVector3::from_array([0.1, -0.02, -0.05]);
                                *max_ptr = ScrVector3::from_array([-0.1, 0.02, 0.05]);
                            },
                            // 3 = corrupted oversized (>= 50m sum of extents)
                            3 => unsafe {
                                *min_ptr = ScrVector3::from_array([-10.0, -10.0, -10.0]);
                                *max_ptr = ScrVector3::from_array([10.0, 10.0, 10.0]);
                            },
                            // 4 = infinity
                            _ => unsafe {
                                *min_ptr = ScrVector3::from_array([-0.02, -0.02, -0.05]);
                                *max_ptr = ScrVector3::from_array([f32::INFINITY, 0.02, 0.05]);
                            },
                        }
                    }
                    RET[0].store(0, Ordering::SeqCst);
                }
                _ => RET[0].store(0, Ordering::SeqCst),
            }
            RET.as_ptr() as *mut u64
        }

        let sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
        );
        let mut ops = Win32Rage9Ops::from_scripthook(sh);
        let model_joaat = crate::rdr2_natives::joaat("p_bottlemedicine01x");

        // Model hash 0 must always return None.
        assert!(ops.query_model_dimensions(0).is_none());

        for case in 0..=4 {
            MODE_CASE.store(case, Ordering::SeqCst);
            assert!(
                ops.query_model_dimensions(model_joaat).is_none(),
                "invalid bounds case {case} must yield None"
            );
        }

        // Attaching a prop whose model returns zero/degenerate bounds still tracks the live handle,
        // but MUST NOT emit any garbage AttachedPropSnapshot into WorldSnapshot::attached_props.
        MODE_CASE.store(0, Ordering::SeqCst);
        let prop_hash = backlot_bridge::hash_canonical_str("p_bottlemedicine01x");
        ops.register_prop_names(&[(prop_hash, "p_bottlemedicine01x".to_string())]);
        let actor = EntityHandle::new(77, 1);
        ops.attach_prop(
            actor,
            12,
            prop_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            [0.0; 3],
            [0.0; 3],
        );
        assert_eq!(ops.attached_live_props.len(), 1);
        assert!(ops
            .attached_live_props
            .get(&(actor, 12, prop_hash))
            .unwrap()
            .bounds_half_extents
            .is_none());

        let mut world = WorldSnapshot::default();
        ops.capture_snapshot(1, &mut world);
        assert!(
            world.attached_props.is_empty(),
            "degenerate bounds must not emit any AttachedPropSnapshot"
        );
    }

    #[test]
    #[allow(unsafe_code)]
    fn direct_rage_and_stub_ops_emit_and_clear_attached_prop_bounds() {
        // 1. DirectRage path via LiveNativeHandlerTable + ScrNativeCallContext.
        unsafe extern "C" fn mock_get_model_dims(ctx: *mut ScrNativeCallContext) {
            let c = unsafe { &mut *ctx };
            let min_ptr = c.arg_u64(1).unwrap_or(0) as *mut ScrVector3;
            let max_ptr = c.arg_u64(2).unwrap_or(0) as *mut ScrVector3;
            if !min_ptr.is_null() && !max_ptr.is_null() {
                unsafe {
                    *min_ptr = ScrVector3::from_array([-0.025, -0.025, -0.05]);
                    *max_ptr = ScrVector3::from_array([0.025, 0.025, 0.125]);
                }
            }
        }

        let mut table = LiveNativeHandlerTable::new();
        table.register(crate::rdr2_natives::GET_MODEL_DIMENSIONS, mock_get_model_dims);
        let direct_ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        let (min, max) = direct_ops
            .query_model_dimensions(crate::rdr2_natives::joaat("p_bottlemedicine01x"))
            .expect("DirectRage GET_MODEL_DIMENSIONS must decode ScrVector3 min/max");
        assert!((min[0] - (-0.025)).abs() < 1e-6);
        assert!((max[2] - 0.125).abs() < 1e-6);

        // 2. StubNativeOps emits configured prop bounds and clears on detach/despawn.
        let mut stub = StubNativeOps::default();
        let actor = stub.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let prop_hash = backlot_bridge::hash_canonical_str("p_canteen01x");
        stub.set_prop_model_half_extents(prop_hash, [0.055, 0.045, 0.08]);
        stub.attach_prop(
            actor,
            5,
            prop_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            [0.0; 3],
            [0.0; 3],
        );
        let mut world = WorldSnapshot::default();
        stub.capture_snapshot(1, &mut world);
        assert_eq!(world.attached_props.len(), 1);
        assert!((world.attached_props[0].radius_m - 0.050).abs() < 1e-5);
        assert!((world.attached_props[0].length_m - 0.160).abs() < 1e-5);

        assert!(stub.despawn_actor(actor));
        stub.capture_snapshot(2, &mut world);
        assert!(world.attached_props.is_empty());
    }

    /// Helper building a full A-pose RDR2 (`39.3 deg` shoulder droop + `28.5 deg` elbow bend,
    /// `SKEL_ROOT.default_rot = R_z(pi)`) composite skeleton with 62 `sub0` extended bones
    /// (22 core + `PH_L_Hand` + `PH_R_Hand` + 38 fingers) and head-attached `sub1` facial rig.
    fn build_rdr2_a_pose_full_62_plus_facial_snapshot(
        entity_id: i32,
        include_ph_sockets: bool,
    ) -> LiveEntitySkeletonSnapshot {
        let bone_map = BoneIdMap::rdr2_rage8();
        let rz_pi = glam::Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT);
        let q_roll_l = glam::Quat::from_euler(glam::EulerRot::XYZ, -0.30, 0.50, -1.10);
        let q_roll_r = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.30, -0.50, 1.10);
        let l_upper_obj = (glam::Quat::from_rotation_y(39.3_f32.to_radians()) * q_roll_l).normalize();
        let l_fore_obj = (glam::Quat::from_rotation_z(28.5_f32.to_radians()) * l_upper_obj).normalize();
        let l_hand_obj = (l_fore_obj * glam::Quat::from_rotation_x(-0.35)).normalize();
        let r_upper_obj = (glam::Quat::from_rotation_y(-39.3_f32.to_radians()) * q_roll_r).normalize();
        let r_fore_obj = (glam::Quat::from_rotation_z(-28.5_f32.to_radians()) * r_upper_obj).normalize();
        let r_hand_obj = (r_fore_obj * glam::Quat::from_rotation_x(0.35)).normalize();

        let l_arm_local = q_roll_l.conjugate().mul_vec3(glam::Vec3::X);
        let r_arm_local = q_roll_r.conjugate().mul_vec3(glam::Vec3::NEG_X);

        let mut rest_bones: Vec<LiveRestBone> = Vec::new();
        let mut idx_by_canon: BTreeMap<u16, u16> = BTreeMap::new();
        let mut push_sub0 = |canon_id: u16, name: &str, parent_canon: Option<u16>, rot: glam::Quat, pos: [f32; 3]| {
            let parent_idx = parent_canon
                .and_then(|p| idx_by_canon.get(&p).copied())
                .map_or(-1i16, |i| i as i16);
            let idx = rest_bones.len() as u16;
            idx_by_canon.insert(canon_id, idx);
            let rot_arr = rot.normalize().to_array();
            rest_bones.push(LiveRestBone {
                bone_index: idx,
                engine_bone_id: bone_map.to_engine(CanonicalBoneId(canon_id)).0,
                parent_index: parent_idx,
                name: name.to_string(),
                default_rot: rot_arr,
                default_pos: pos,
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_rest_local_rot: rot_arr,
                retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
            });
        };

        use backlot_bridge::bones as B;
        push_sub0(B::SKEL_ROOT, "SKEL_ROOT", None, rz_pi, [0.0, 0.0, 0.0]);
        push_sub0(B::SKEL_PELVIS, "SKEL_Pelvis", Some(B::SKEL_ROOT), rz_pi.conjugate(), [0.0, 0.0, 0.96]);
        push_sub0(B::SKEL_SPINE0, "SKEL_Spine0", Some(B::SKEL_PELVIS), glam::Quat::IDENTITY, [0.0, 0.0, 0.10]);
        push_sub0(B::SKEL_SPINE1, "SKEL_Spine1", Some(B::SKEL_SPINE0), glam::Quat::IDENTITY, [0.0, 0.0, 0.11]);
        push_sub0(B::SKEL_SPINE2, "SKEL_Spine2", Some(B::SKEL_SPINE1), glam::Quat::IDENTITY, [0.0, 0.0, 0.11]);
        push_sub0(B::SKEL_SPINE3, "SKEL_Spine3", Some(B::SKEL_SPINE2), glam::Quat::IDENTITY, [0.0, 0.0, 0.12]);
        push_sub0(B::SKEL_NECK_1, "SKEL_Neck_1", Some(B::SKEL_SPINE3), glam::Quat::IDENTITY, [0.0, 0.0, 0.14]);
        push_sub0(B::SKEL_HEAD, "SKEL_Head", Some(B::SKEL_NECK_1), glam::Quat::IDENTITY, [0.0, 0.0, 0.10]);
        push_sub0(B::SKEL_L_CLAVICLE, "SKEL_L_Clavicle", Some(B::SKEL_SPINE3), glam::Quat::IDENTITY, [0.05, 0.0, 0.04]);
        push_sub0(B::SKEL_L_UPPER_ARM, "SKEL_L_UpperArm", Some(B::SKEL_L_CLAVICLE), l_upper_obj, [0.14, 0.0, 0.0]);
        push_sub0(B::SKEL_L_FOREARM, "SKEL_L_Forearm", Some(B::SKEL_L_UPPER_ARM), (l_upper_obj.conjugate() * l_fore_obj).normalize(), (l_arm_local * 0.30).to_array());
        push_sub0(B::SKEL_L_HAND, "SKEL_L_Hand", Some(B::SKEL_L_FOREARM), (l_fore_obj.conjugate() * l_hand_obj).normalize(), (l_arm_local * 0.26).to_array());
        push_sub0(B::SKEL_R_CLAVICLE, "SKEL_R_Clavicle", Some(B::SKEL_SPINE3), glam::Quat::IDENTITY, [-0.05, 0.0, 0.04]);
        push_sub0(B::SKEL_R_UPPER_ARM, "SKEL_R_UpperArm", Some(B::SKEL_R_CLAVICLE), r_upper_obj, [-0.14, 0.0, 0.0]);
        push_sub0(B::SKEL_R_FOREARM, "SKEL_R_Forearm", Some(B::SKEL_R_UPPER_ARM), (r_upper_obj.conjugate() * r_fore_obj).normalize(), (r_arm_local * 0.30).to_array());
        push_sub0(B::SKEL_R_HAND, "SKEL_R_Hand", Some(B::SKEL_R_FOREARM), (r_fore_obj.conjugate() * r_hand_obj).normalize(), (r_arm_local * 0.26).to_array());
        push_sub0(B::SKEL_L_THIGH, "SKEL_L_Thigh", Some(B::SKEL_PELVIS), glam::Quat::IDENTITY, [0.10, 0.0, -0.02]);
        push_sub0(B::SKEL_L_CALF, "SKEL_L_Calf", Some(B::SKEL_L_THIGH), glam::Quat::IDENTITY, [0.0, 0.0, -0.44]);
        push_sub0(B::SKEL_L_FOOT, "SKEL_L_Foot", Some(B::SKEL_L_CALF), glam::Quat::IDENTITY, [0.0, 0.0, -0.42]);
        push_sub0(B::SKEL_R_THIGH, "SKEL_R_Thigh", Some(B::SKEL_PELVIS), glam::Quat::IDENTITY, [-0.10, 0.0, -0.02]);
        push_sub0(B::SKEL_R_CALF, "SKEL_R_Calf", Some(B::SKEL_R_THIGH), glam::Quat::IDENTITY, [0.0, 0.0, -0.44]);
        push_sub0(B::SKEL_R_FOOT, "SKEL_R_Foot", Some(B::SKEL_R_CALF), glam::Quat::IDENTITY, [0.0, 0.0, -0.42]);

        if include_ph_sockets {
            push_sub0(
                B::PH_L_HAND,
                "PH_L_Hand",
                Some(B::SKEL_L_HAND),
                glam::Quat::from_euler(glam::EulerRot::XYZ, 0.12, -0.25, 0.40),
                [0.068, -0.012, -0.015],
            );
            push_sub0(
                B::PH_R_HAND,
                "PH_R_Hand",
                Some(B::SKEL_R_HAND),
                glam::Quat::from_euler(glam::EulerRot::XYZ, -0.15, 0.30, -0.45),
                [-0.068, -0.012, -0.015],
            );
        }

        for &(fname, fid) in backlot_bridge::RAGE9_BIPED_V1_FINGER_BONES {
            let parent_id = backlot_bridge::extended_bone_parent_id(fid);
            let is_left = fname.contains("_L_");
            let off = if is_left { [0.025, 0.0, 0.0] } else { [-0.025, 0.0, 0.0] };
            push_sub0(fid, fname, parent_id, glam::Quat::IDENTITY, off);
        }

        let sub0_count = rest_bones.len() as u16;
        let head_idx = idx_by_canon[&B::SKEL_HEAD];
        let sub1_specs: &[(&str, i16, [f32; 3])] = &[
            ("FB_FacialRoot_000", -1, [0.0, 0.0, 0.0]),
            ("FB_Jaw_000", 0, [0.0, -0.032, -0.044]),
            ("FB_UpperLip_000", 0, [0.0, -0.098, -0.016]),
            ("FB_LowerLip_000", 1, [0.0, -0.064, 0.010]),
            ("FB_L_Lip_Corner_000", 0, [0.029, -0.090, -0.025]),
            ("FB_R_Lip_Corner_000", 0, [-0.029, -0.090, -0.025]),
            ("FB_NoseTip_000", 0, [0.0, -0.115, 0.012]),
            ("FB_L_CheekInner_000", 0, [0.050, -0.065, -0.028]),
            ("FB_R_CheekInner_000", 0, [-0.050, -0.065, -0.028]),
        ];
        for &(fname, lp, pos) in sub1_specs {
            let idx = rest_bones.len() as u16;
            rest_bones.push(LiveRestBone {
                bone_index: idx,
                engine_bone_id: rdr2_convert_bone_name_to_id(fname),
                parent_index: lp,
                name: fname.to_string(),
                default_rot: [0.0, 0.0, 0.0, 1.0],
                default_pos: pos,
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
            });
        }
        let sub1_count = (rest_bones.len() as u16) - sub0_count;
        let sub_spans = [
            (0usize, sub0_count as usize, None),
            (sub0_count as usize, sub1_count as usize, Some(head_idx)),
        ];
        compute_live_rest_object_rotations(&mut rest_bones, &sub_spans);
        let obj_positions = compute_live_rest_object_positions(&rest_bones, &sub_spans);
        let local_rotations = rest_bones.iter().map(|b| b.default_rot).collect();
        let local_positions = rest_bones.iter().map(|b| b.default_pos).collect();
        let total_bones = rest_bones.len() as u32;
        LiveEntitySkeletonSnapshot {
            entity_id,
            entity_ptr: 0x10000,
            cr_skeleton_ptr: 0x0000_0200_0001_0000 + entity_id as usize,
            transforms_ptr: 0x30000,
            parent_matrix_ptr: 0x40000,
            num_sub_skeletons: 2,
            total_bones,
            skel_scale: 1.0,
            parent_matrix: Some(RageMat34V::IDENTITY),
            sub_skeleton_attachments: vec![(0, sub0_count, 0), (1, sub1_count, head_idx)],
            rest_bones,
            local_rotations,
            local_positions,
            object_positions: obj_positions,
        }
    }

    #[test]
    fn cached_live_skeleton_bijection_extended_62_bones_fingers_and_facial_landmarks() {
        let snap = build_rdr2_a_pose_full_62_plus_facial_snapshot(501, true);
        let bone_map = BoneIdMap::rdr2_rage8();
        let cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &bone_map,
            &RetargetRigProfile::rage9_biped_v1(),
            1,
            &[],
            0,
            0,
        );

        // 1) All 62 extended canonical bones (22 core + 2 PH sockets + 38 fingers) + 6 facial landmarks.
        for &(name, cid) in backlot_bridge::RAGE9_BIPED_V1_EXTENDED_BONES {
            assert!(
                cached.resolve_bone(cid, &bone_map).is_some(),
                "CachedLiveSkeleton missing extended bone `{name}` ({cid})"
            );
            assert!(
                cached.canonical_bone_indices.iter().any(|&(id, _, _)| id == cid),
                "canonical_bone_indices missing extended bone `{name}` ({cid})"
            );
        }
        for &role in LIVE_FACIAL_LANDMARK_ROLES {
            let rid = backlot_bridge::resolve_bone_id(role);
            assert!(
                cached.canonical_bone_indices.iter().any(|&(id, _, _)| id == rid),
                "canonical_bone_indices missing facial landmark `{role}`"
            );
        }

        // 2) `canonical_bone_indices` stores pre-aligned `retarget_obj_rot` (NOT raw A-pose `rest_obj_rot`).
        let r_hand = cached
            .resolve_bone(backlot_bridge::bones::SKEL_R_HAND, &bone_map)
            .unwrap();
        let (_, _, hand_live_retarget) = cached
            .canonical_bone_indices
            .iter()
            .copied()
            .find(|&(cid, _, _)| cid == backlot_bridge::bones::SKEL_R_HAND)
            .unwrap();
        let rest_to_live = glam::Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT);
        let expected_retarget =
            (rest_to_live * glam::Quat::from_array(r_hand.retarget_obj_rot)).normalize();
        let raw_rest = (rest_to_live * glam::Quat::from_array(r_hand.rest_obj_rot)).normalize();
        assert!(
            glam::Quat::from_array(hand_live_retarget).angle_between(expected_retarget) < 1e-4,
            "canonical_bone_indices must use retarget_obj_rot"
        );
        assert!(
            glam::Quat::from_array(hand_live_retarget)
                .angle_between(raw_rest)
                .to_degrees()
                > 35.0,
            "A-pose raw rest_obj_rot must differ from virtual T-pose retarget_obj_rot by >35 deg"
        );

        // 3) Procedural finger tracks + full Write -> FK -> Sample -> 6-DoF -> FK round-trip via Win32Rage9Ops.
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        ops.live_skeleton_cache.insert(501, cached.clone());
        let actor = EntityHandle::new(501, 1);
        let q_u = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.25, -0.35, -0.60).normalize();
        let q_f = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.12, 0.18, -0.45).normalize();
        let q_h = glam::Quat::from_euler(glam::EulerRot::XYZ, -0.15, 0.22, 0.10).normalize();
        let q_finger = glam::Quat::from_rotation_y(0.65).normalize();
        ops.apply_bone_pose_overrides(
            actor,
            7001,
            0,
            false,
            1.0,
            &[
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_R_UPPER_ARM,
                    local_rotation: Some(q_u.to_array()),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_R_FOREARM,
                    local_rotation: Some(q_f.to_array()),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_R_HAND,
                    local_rotation: Some(q_h.to_array()),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_R_FINGER11,
                    local_rotation: Some(q_finger.to_array()),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: backlot_bridge::bones::SKEL_L_FINGER02,
                    local_rotation: Some(q_finger.to_array()),
                    local_translation: None,
                    local_scale: None,
                    weight: 1.0,
                },
            ],
        );
        let frame = ops.skeleton_queue().consume_latest(|f, _| f.clone()).unwrap();
        let actor_ov = frame.actors.iter().find(|a| a.actor == actor).unwrap();
        assert_eq!(
            actor_ov.resolved_layers[0].writes.len(),
            5,
            "all 3 arm + 2 canonical finger overrides must resolve into crSkeleton::Update writes"
        );

        let parents = &cached.composite_parents;
        let mut locals: Vec<RageTransformV> = snap
            .rest_bones
            .iter()
            .enumerate()
            .map(|(i, b)| RageTransformV {
                rotation: if i == 0 {
                    cached.live_root_rest_rot
                } else {
                    b.default_rot
                },
                translation: [b.default_pos[0], b.default_pos[1], b.default_pos[2], 0.0],
                scale: [1.0, 1.0, 1.0, 1.0],
            })
            .collect();
        apply_resolved_pose_layers_to_transform_v(
            &actor_ov.resolved_layers,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            1.0,
            false,
            &mut locals,
        );
        let rebuild = |locs: &[RageTransformV]| -> Vec<RageTransformV> {
            let mut objs = vec![RageTransformV::IDENTITY; locs.len()];
            for i in 0..locs.len() {
                let p = parents[i];
                objs[i] = if p >= 0 && (p as usize) < i {
                    objs[p as usize].mul(&locs[i])
                } else {
                    locs[i]
                };
            }
            objs
        };
        let objs_written = rebuild(&locals);
        let ent_q = glam::Quat::from_rotation_z(-0.55);
        let ent_pos = glam::Vec3::new(12.0, 34.0, 5.0);
        let r_col = ent_q.mul_vec3(glam::Vec3::X);
        let f_col = ent_q.mul_vec3(glam::Vec3::Y);
        let u_col = ent_q.mul_vec3(glam::Vec3::Z);
        let pm = RageMat34V {
            right: [r_col.x, r_col.y, r_col.z, 0.0],
            forward: [f_col.x, f_col.y, f_col.z, 0.0],
            up: [u_col.x, u_col.y, u_col.z, 0.0],
            pos: [ent_pos.x, ent_pos.y, ent_pos.z, 1.0],
        };
        let canon_root_q = (ent_q * rest_to_live).normalize();
        let h_idx = r_hand.bone_index as usize;
        let hand_world_pos = ent_pos + ent_q.mul_vec3(objs_written[h_idx].translation_vec3());
        let hand_canon_world = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            objs_written[h_idx].rotation_quat(),
            hand_live_retarget,
            canon_root_q,
        );
        let expected_canon = (canon_root_q * q_u * q_f * q_h).normalize();
        assert!(
            hand_canon_world.angle_between(expected_canon).to_degrees() < 0.05,
            "Write->FK->Sample canonical hand orientation must agree < 0.05 deg"
        );

        let tip_off = [-0.19_f32, 0.0, 0.0];
        let target_tip_world = hand_world_pos + hand_canon_world.mul_vec3(glam::Vec3::from_array(tip_off));
        ops.set_six_dof_effector(SixDofEffectorParams {
            actor,
            source_bone_id: backlot_bridge::bones::SKEL_R_HAND,
            source_offset_local: tip_off,
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: target_tip_world.to_array(),
            target_rot: Some(hand_canon_world.to_array()),
            position_weight: 1.0,
            orientation_weight: 1.0,
            align_mode: 2,
        });
        let ik_snap = ops
            .skeleton_queue()
            .acquire_live_ik_snapshot(cached.cr_skeleton_ptr, snap.total_bones, true)
            .expect("6-DoF effector published into lock-free snapshot");
        let eff = ik_snap.1[LimbSlot::RightHand as usize].expect("right hand 6-DoF effector");
        assert!(eff.clavicle_idx >= 0 && eff.spine3_idx >= 0 && eff.spine_reach_share > 0.0);

        // Perturb arm, run `apply_live_six_dof_effectors`, and verify < 1.0 mm / < 0.5 deg!
        let u_idx = eff.upper_idx as usize;
        let m_idx = eff.mid_idx as usize;
        locals[u_idx].rotation =
            (glam::Quat::from_rotation_x(0.25) * locals[u_idx].rotation_quat())
                .normalize()
                .to_array();
        locals[m_idx].rotation =
            (glam::Quat::from_rotation_z(0.18) * locals[m_idx].rotation_quat())
                .normalize()
                .to_array();
        let objs_pert = rebuild(&locals);
        assert_eq!(apply_live_six_dof_effectors(&mut locals, &objs_pert, &pm, &ik_snap.1), 1);
        let objs_after = rebuild(&locals);
        let pos_after = ent_pos + ent_q.mul_vec3(objs_after[h_idx].translation_vec3());
        let rot_after = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            objs_after[h_idx].rotation_quat(),
            hand_live_retarget,
            canon_root_q,
        );
        let tip_after = pos_after + rot_after.mul_vec3(glam::Vec3::from_array(tip_off));
        assert!((tip_after - target_tip_world).length() * 1000.0 < 1.0);
        assert!(rot_after.angle_between(hand_canon_world).to_degrees() < 0.5);

        // Wave 3 F5: Verify `align_mode = 0` (PositionOnly) leaves wrist rotation untouched,
        // `align_mode = 1` (AlignNormal) aligns `+Y` normal without forcing twist, and
        // non-limb axial effectors (`SKEL_HEAD`, `SKEL_PELVIS`) publish & solve cleanly.
        let twisted_target =
            (hand_canon_world * glam::Quat::from_rotation_y(0.75)).normalize();
        ops.set_six_dof_effector(SixDofEffectorParams {
            actor,
            source_bone_id: backlot_bridge::bones::SKEL_R_HAND,
            source_offset_local: [0.0, 0.0, 0.0],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: hand_world_pos.to_array(),
            target_rot: Some(twisted_target.to_array()),
            position_weight: 1.0,
            orientation_weight: 1.0,
            align_mode: 0,
        });
        let pos_only_snap = ops
            .skeleton_queue()
            .acquire_live_ik_snapshot(cached.cr_skeleton_ptr, snap.total_bones, true)
            .expect("PositionOnly snapshot");
        let mut locals_pos_only = locals.clone();
        let hand_local_before = locals_pos_only[h_idx].rotation_quat();
        let objs_po_in = rebuild(&locals_pos_only);
        assert_eq!(
            apply_live_six_dof_effectors(&mut locals_pos_only, &objs_po_in, &pm, &pos_only_snap.1),
            1
        );
        assert!(
            locals_pos_only[h_idx]
                .rotation_quat()
                .angle_between(hand_local_before)
                .to_degrees()
                < 1e-3,
            "align_mode=0 (PositionOnly) must NOT rotate the wrist"
        );

        // AlignNormal (align_mode = 1): pure twist about +Y should produce ~0 rotation change.
        ops.set_six_dof_effector(SixDofEffectorParams {
            actor,
            source_bone_id: backlot_bridge::bones::SKEL_R_HAND,
            source_offset_local: [0.0, 0.0, 0.0],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: hand_world_pos.to_array(),
            target_rot: Some(twisted_target.to_array()),
            position_weight: 0.0,
            orientation_weight: 1.0,
            align_mode: 1,
        });
        let norm_snap = ops
            .skeleton_queue()
            .acquire_live_ik_snapshot(cached.cr_skeleton_ptr, snap.total_bones, true)
            .expect("AlignNormal snapshot");
        let mut locals_norm = locals.clone();
        let objs_n_in = rebuild(&locals_norm);
        apply_live_six_dof_effectors(&mut locals_norm, &objs_n_in, &pm, &norm_snap.1);
        let objs_n_out = rebuild(&locals_norm);
        let rot_n_out = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            objs_n_out[h_idx].rotation_quat(),
            hand_live_retarget,
            canon_root_q,
        );
        assert!(
            rot_n_out.angle_between(hand_canon_world).to_degrees() < 1.0,
            "align_mode=1 (AlignNormal) must ignore pure twist around +Y, got {:.2} deg",
            rot_n_out.angle_between(hand_canon_world).to_degrees()
        );

        // Non-limb axial effector on SKEL_PELVIS publishes and shifts pelvis cleanly.
        let pel_idx = cached
            .resolve_bone(backlot_bridge::bones::SKEL_PELVIS, &BoneIdMap::rdr2_rage8())
            .expect("pelvis")
            .bone_index as usize;
        let pel_world_now = ent_pos + ent_q.mul_vec3(objs_after[pel_idx].translation_vec3());
        let pel_target = pel_world_now + glam::Vec3::new(0.0, 0.0, 0.05);
        ops.set_six_dof_effector(SixDofEffectorParams {
            actor,
            source_bone_id: backlot_bridge::bones::SKEL_PELVIS,
            source_offset_local: [0.0, 0.0, 0.0],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: pel_target.to_array(),
            target_rot: None,
            position_weight: 1.0,
            orientation_weight: 0.0,
            align_mode: 0,
        });
        let axial_snap = ops
            .skeleton_queue()
            .acquire_live_axial_effectors(cached.cr_skeleton_ptr, snap.total_bones)
            .expect("axial pelvis effector published");
        let mut locals_ax = locals.clone();
        let objs_ax_in = rebuild(&locals_ax);
        assert_eq!(
            apply_live_axial_effectors(&mut locals_ax, &objs_ax_in, &pm, &axial_snap),
            1
        );
        let objs_ax_out = rebuild(&locals_ax);
        let pel_after = ent_pos + ent_q.mul_vec3(objs_ax_out[pel_idx].translation_vec3());
        assert!(
            (pel_after - pel_target).length() * 1000.0 < 1.5,
            "axial pelvis effector must move pelvis to target within 1.5 mm"
        );

        // Wave 5A W5.1: Verify GameTargetProfile soft-tissue helper-bone allow-list admits
        // `@role:aux.chest_l` and `MH_L_Breast` while keeping `PH_CoatTail_L` preserved.
        let rdr2_prof = GameTargetProfile::rdr2_testbed();
        let chest_l_id = backlot_bridge::resolve_bone_id("@role:aux.chest_l");
        let mh_breast_id = backlot_bridge::resolve_bone_id("MH_L_Breast");
        let coat_id = backlot_bridge::resolve_bone_id("PH_CoatTail_L");
        assert!(
            !should_preserve_physics_bone_with_prefixes(
                "MH_L_Breast",
                &rdr2_prof.physics_bone_prefixes,
                &rdr2_prof.explicitly_driven_physics_bones,
                chest_l_id,
            ) && !should_preserve_physics_bone_with_prefixes(
                "MH_L_Breast",
                &rdr2_prof.physics_bone_prefixes,
                &rdr2_prof.explicitly_driven_physics_bones,
                mh_breast_id,
            ),
            "RDR2 profile must admit @role:aux.chest_l and MH_L_Breast soft-tissue helpers"
        );
        assert!(
            should_preserve_physics_bone_with_prefixes(
                "PH_CoatTail_L",
                &rdr2_prof.physics_bone_prefixes,
                &rdr2_prof.explicitly_driven_physics_bones,
                coat_id,
            ),
            "RDR2 profile must continue preserving PH_CoatTail_L native cloth/coat physics"
        );
    }

    #[test]
    #[allow(unsafe_code)]
    fn try_spawn_and_attach_live_prop_routes_through_ph_socket_with_pivot_compensation_and_from_min_max() {
        use core::sync::atomic::{AtomicU64, Ordering};
        use std::sync::Mutex;

        type AttachCallRecord = (i32, [f32; 3], [f32; 3]);
        static LAST_HASH: AtomicU64 = AtomicU64::new(0);
        static ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static ATTACH_CALLS: Mutex<Vec<AttachCallRecord>> = Mutex::new(Vec::new());
        static RET: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

        unsafe extern "C" fn sh_reg(_: *mut core::ffi::c_void, _: crate::scripthook_rdr2::ScriptMainFn) {}
        unsafe extern "C" fn sh_unreg(_: *mut core::ffi::c_void) {}
        unsafe extern "C" fn sh_wait(_: u32) {}
        unsafe extern "C" fn sh_init(hash: u64) {
            LAST_HASH.store(hash, Ordering::SeqCst);
            ARGS.lock().unwrap().clear();
        }
        unsafe extern "C" fn sh_push(arg: u64) {
            ARGS.lock().unwrap().push(arg);
        }
        unsafe extern "C" fn sh_call() -> *mut u64 {
            let h = LAST_HASH.load(Ordering::SeqCst);
            let args = ARGS.lock().unwrap().clone();
            match h {
                crate::rdr2_natives::PLAYER_PED_ID => RET[0].store(88, Ordering::SeqCst),
                crate::rdr2_natives::IS_MODEL_VALID => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::HAS_MODEL_LOADED => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_ENTITY_COORDS => {
                    RET[0].store(0, Ordering::SeqCst);
                    RET[1].store(0, Ordering::SeqCst);
                    RET[2].store(0, Ordering::SeqCst);
                }
                crate::rdr2_natives::CREATE_OBJECT => RET[0].store(9501, Ordering::SeqCst),
                crate::rdr2_natives::DOES_ENTITY_EXIST => RET[0].store(1, Ordering::SeqCst),
                crate::rdr2_natives::GET_FRAME_TIME => {
                    RET[0].store((1.0f32 / 60.0).to_bits() as u64, Ordering::SeqCst);
                }
                crate::rdr2_natives::GET_MODEL_DIMENSIONS => {
                    let min_ptr = args[1] as *mut ScrVector3;
                    let max_ptr = args[2] as *mut ScrVector3;
                    unsafe {
                        *min_ptr = ScrVector3::from_array([-0.022, -0.022, -0.095]);
                        *max_ptr = ScrVector3::from_array([0.022, 0.022, 0.123]);
                    }
                    RET[0].store(0, Ordering::SeqCst);
                }
                crate::rdr2_natives::ATTACH_ENTITY_TO_ENTITY => {
                    let bone_idx = args[2] as i32;
                    let off = [
                        f32::from_bits(args[3] as u32),
                        f32::from_bits(args[4] as u32),
                        f32::from_bits(args[5] as u32),
                    ];
                    let rot = [
                        f32::from_bits(args[6] as u32),
                        f32::from_bits(args[7] as u32),
                        f32::from_bits(args[8] as u32),
                    ];
                    ATTACH_CALLS.lock().unwrap().push((bone_idx, off, rot));
                    RET[0].store(0, Ordering::SeqCst);
                }
                _ => RET[0].store(0, Ordering::SeqCst),
            }
            RET.as_ptr() as *mut u64
        }

        ATTACH_CALLS.lock().unwrap().clear();
        let sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
        );
        let mut ops = Win32Rage9Ops::from_scripthook(sh);
        let bone_map = BoneIdMap::rdr2_rage8();
        let prop_hash = backlot_bridge::hash_canonical_str("p_bottlemedicine01x");
        ops.register_prop_names(&[(prop_hash, "p_bottlemedicine01x".to_string())]);
        let actor = EntityHandle::new(88, 1);

        // 1) Skeleton WITH `PH_R_Hand`: `SKEL_R_HAND` attach MUST route onto `PH_R_Hand`!
        let snap_with_ph = build_rdr2_a_pose_full_62_plus_facial_snapshot(88, true);
        let cached_with_ph = build_cached_live_skeleton_from_snapshot(
            &snap_with_ph,
            &bone_map,
            &RetargetRigProfile::rage9_biped_v1(),
            1,
            &[],
            0,
            0,
        );
        let hand_bone = cached_with_ph
            .resolve_bone(backlot_bridge::bones::SKEL_R_HAND, &bone_map)
            .unwrap()
            .clone();
        let ph_bone = cached_with_ph
            .resolve_bone(backlot_bridge::bones::PH_R_HAND, &bone_map)
            .unwrap()
            .clone();
        ops.live_skeleton_cache.insert(88, cached_with_ph.clone());

        let offset_canon = [-0.04_f32, 0.015, -0.01];
        let rot_canon = [10.0_f32, -85.0, 20.0];
        ops.attach_prop(
            actor,
            1,
            prop_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            offset_canon,
            rot_canon,
        );
        let (attached_idx, eng_off, eng_rot) = ATTACH_CALLS.lock().unwrap()[0];
        assert_eq!(
            attached_idx,
            i32::from(ph_bone.bone_index),
            "SKEL_R_HAND attach must route through PH_R_Hand when present"
        );
        assert_ne!(attached_idx, i32::from(hand_bone.bone_index));

        // Verify world-space tip & centroid agreement < 0.1 mm / < 0.1 deg on an animated hand pose.
        let pm_q = glam::Quat::from_rotation_z(0.65);
        let rz = glam::Quat::from_rotation_z(core::f32::consts::PI);
        let canon_root_q = (pm_q * rz).normalize();
        let hand_live_ret = glam::Quat::from_array(cached_with_ph.live_retarget_obj_rot_for(&hand_bone));
        let delta_rage = (rz * glam::Quat::from_euler(glam::EulerRot::XYZ, 0.3, -0.4, 0.5) * rz.conjugate()).normalize();
        let live_hand_obj = (delta_rage * hand_live_ret).normalize();
        let hand_world_pos = glam::Vec3::new(5.0, -2.0, 1.3);
        let hand_world_rot_rage = (pm_q * live_hand_obj).normalize();
        let ph_world_pos = hand_world_pos
            + hand_world_rot_rage.mul_vec3(glam::Vec3::from_array(ph_bone.default_pos));
        let ph_world_rot_rage =
            (hand_world_rot_rage * glam::Quat::from_array(ph_bone.default_rot)).normalize();

        let (origin_world, prop_rot_world) =
            engine_prop_attach_to_world(ph_world_pos, ph_world_rot_rage, eng_off, eng_rot);
        let pivot = glam::Vec3::new(0.0, 0.0, 0.014);
        let tip_local = glam::Vec3::new(0.0, 0.0, 0.123);
        let hand_canon_world = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            live_hand_obj,
            hand_live_ret.to_array(),
            canon_root_q,
        );
        let expected_prop_rot = (hand_canon_world * canonical_xyz_deg_to_quat(rot_canon)).normalize();
        let expected_centroid =
            hand_world_pos + hand_canon_world.mul_vec3(glam::Vec3::from_array(offset_canon));
        let expected_tip = expected_centroid + expected_prop_rot.mul_vec3(tip_local - pivot);
        let actual_tip = origin_world + prop_rot_world.mul_vec3(tip_local);
        assert!((actual_tip - expected_tip).length() * 1000.0 < 0.1);
        assert!(prop_rot_world.angle_between(expected_prop_rot).to_degrees() < 0.1);

        // `WorldSnapshot::attached_prop_for` emits `from_min_max` with exact min/max/pivot!
        let mut world = WorldSnapshot::default();
        ops.capture_snapshot(1, &mut world);
        let snap_prop = world
            .attached_prop_for(actor, backlot_bridge::bones::SKEL_R_HAND)
            .expect("attached prop snapshot keyed by requested SKEL_R_HAND");
        assert!((snap_prop.min_local[2] - (-0.095)).abs() < 1e-5);
        assert!((snap_prop.max_local[2] - 0.123).abs() < 1e-5);
        assert!((snap_prop.pivot_offset_local[2] - 0.014).abs() < 1e-5);

        // 2) Skeleton WITHOUT `PH_R_Hand`: clean fallback to `SKEL_R_Hand` with identical world pose!
        let snap_no_ph = build_rdr2_a_pose_full_62_plus_facial_snapshot(88, false);
        let cached_no_ph = build_cached_live_skeleton_from_snapshot(
            &snap_no_ph,
            &bone_map,
            &RetargetRigProfile::rage9_biped_v1(),
            2,
            &[],
            0,
            0,
        );
        ops.live_skeleton_cache.insert(88, cached_no_ph);
        ops.attach_prop(
            actor,
            2,
            prop_hash,
            backlot_bridge::bones::SKEL_R_HAND,
            offset_canon,
            rot_canon,
        );
        let (fb_idx, fb_off, fb_rot) = ATTACH_CALLS.lock().unwrap()[1];
        assert_eq!(fb_idx, i32::from(hand_bone.bone_index), "must fall back to SKEL_R_Hand");
        let (fb_origin, fb_prop_rot) =
            engine_prop_attach_to_world(hand_world_pos, hand_world_rot_rage, fb_off, fb_rot);
        let fb_tip = fb_origin + fb_prop_rot.mul_vec3(tip_local);
        assert!((fb_tip - expected_tip).length() * 1000.0 < 0.1);
        assert!(fb_prop_rot.angle_between(expected_prop_rot).to_degrees() < 0.1);
    }

    #[test]
    #[allow(unsafe_code)]
    fn export_rig_calibration_works_on_rdr2_sub0_sub1_with_props_and_stub_bridge() {
        // 1) Live RDR2-style `DirectRage` + registered A-pose `sub0+sub1` snapshot + `GET_MODEL_DIMENSIONS`.
        unsafe extern "C" fn mock_get_model_dims(ctx: *mut ScrNativeCallContext) {
            let c = unsafe { &mut *ctx };
            let min_ptr = c.arg_u64(1).unwrap_or(0) as *mut ScrVector3;
            let max_ptr = c.arg_u64(2).unwrap_or(0) as *mut ScrVector3;
            if !min_ptr.is_null() && !max_ptr.is_null() {
                unsafe {
                    *min_ptr = ScrVector3::from_array([-0.022, -0.022, -0.095]);
                    *max_ptr = ScrVector3::from_array([0.022, 0.022, 0.123]);
                }
            }
        }

        let mut table = LiveNativeHandlerTable::new();
        table.register(crate::rdr2_natives::GET_MODEL_DIMENSIONS, mock_get_model_dims);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        let snap = build_rdr2_a_pose_full_62_plus_facial_snapshot(321, true);
        ops.register_test_skeleton_snapshot(321, snap);

        let mut bridge = Rage9Bridge::new(ops);
        let calib = bridge
            .export_rig_calibration(321, &["p_bottlemedicine01x".to_string()])
            .expect("export_rig_calibration succeeds for RDR2 sub0+sub1 snapshot");
        assert_eq!(calib.schema_version, RIG_CALIBRATION_SCHEMA_VERSION);
        assert_eq!(calib.engine_profile, "rdr2_rage8");
        assert_eq!(calib.actor_handle, 321);
        assert_eq!(calib.sub_skeletons.len(), 2);
        assert!(!calib.sub_skeletons[0].is_facial);
        assert!(calib.sub_skeletons[1].is_facial);
        assert_eq!(calib.bones.len(), 62 + 9);

        // Verify `retarget_obj_rot` is populated and diverges from raw A-pose `rest_obj_rot` on `SKEL_R_Hand`.
        let r_hand = calib
            .bones
            .iter()
            .find(|b| b.canonical_bone_id == Some(backlot_bridge::bones::SKEL_R_HAND))
            .expect("SKEL_R_Hand calibrated bone");
        assert!(
            glam::Quat::from_array(r_hand.rest_obj_rot)
                .angle_between(glam::Quat::from_array(r_hand.retarget_obj_rot))
                .to_degrees()
                > 35.0
        );

        // Verify PH prop sockets & all 4 semantic landmarks.
        assert!(calib.prop_sockets.iter().any(|s| s.name == "hand.prop_socket_r" && s.bone_name == "PH_R_Hand"));
        assert!(calib.prop_sockets.iter().any(|s| s.name == "hand.prop_socket_l" && s.bone_name == "PH_L_Hand"));
        for required_lm in [
            "face.mouth_center",
            "face.nose_tip",
            "face.jaw_hinge",
            "pelvis.corridor_entry",
        ] {
            let lm = calib
                .landmarks
                .iter()
                .find(|l| l.id == required_lm)
                .unwrap_or_else(|| panic!("missing landmark `{required_lm}`"));
            assert!(lm.local_from_anchor_m.iter().all(|v| v.is_finite()));
            assert!(lm.outward_normal_local[1] < -0.5, "`{required_lm}` outward must face canonical -Y");
            assert!(lm.inward_axis_local[1] > 0.5, "`{required_lm}` inward must face canonical +Y");
        }
        let mouth = calib.landmarks.iter().find(|l| l.id == "face.mouth_center").unwrap();
        assert!(mouth.source_bones.iter().any(|b| b == "FB_UpperLip_000"));
        assert!(mouth.source_bones.iter().any(|b| b == "FB_LowerLip_000"));

        // Verify `GET_MODEL_DIMENSIONS` prop geometry.
        assert_eq!(calib.prop_geometries.len(), 1);
        assert_eq!(calib.prop_geometries[0].model_name, "p_bottlemedicine01x");
        assert!((calib.prop_geometries[0].pivot_offset_local[2] - 0.014).abs() < 1e-5);
        assert!((calib.prop_geometries[0].length_m - 0.218).abs() < 1e-5);

        // 2) Stub/offline mode via `Rage9Bridge<StubNativeOps>`.
        let mut stub_bridge = Rage9Bridge::default();
        let actor = stub_bridge.ops_mut().spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let bottle_hash = backlot_bridge::hash_canonical_str("p_bottlemedicine01x");
        stub_bridge.ops_mut().set_prop_model_min_max(
            bottle_hash,
            [-0.022, -0.022, -0.095],
            [0.022, 0.022, 0.123],
        );
        let stub_calib = stub_bridge
            .export_rig_calibration(actor.raw, &["p_bottlemedicine01x".to_string()])
            .expect("stub export_rig_calibration succeeds");
        assert_eq!(stub_calib.engine_profile, "stub_canonical");
        assert_eq!(stub_calib.sub_skeletons.len(), 2);
        assert!(stub_calib.bones.len() >= 72);
        assert_eq!(stub_calib.prop_sockets.len(), 2);
        assert_eq!(stub_calib.landmarks.len(), 4);
        assert_eq!(stub_calib.prop_geometries.len(), 1);
    }

    #[test]
    fn vs3_flush_ped_variation_invalidates_cache_and_tracks_squash_submesh() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let actor = EntityHandle::new(77, 1);
        ops.live_skeleton_cache.insert(
            77,
            CachedLiveSkeleton {
                entity_ptr: 0x1000,
                cr_skeleton_ptr: 0x2000,
                transforms_ptr: 0x3000,
                total_bones: 120,
                skel_scale: 1.0,
                bones_by_engine_id: BTreeMap::new(),
                bones_by_resolved_id: BTreeMap::new(),
                root_bone: None,
                spine_root_bone: None,
                self_collision: SelfCollisionArmIndices::default(),
                canonical_bone_indices: Vec::new(),
                composite_parents: Vec::new(),
                rest_metrics: SkeletonMetrics::preset_average(),
                calibrated_heel_mm: None,
                canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                live_root_rest_rot: [0.0, 0.0, 0.0, 1.0],
                canon_to_rest_yaw_deg: 180.0,
                skeleton_sig_hash: 1,
                base_body_upper_hash: 0,
                base_body_lower_hash: 0,
                calibrated_hands: [None, None],
                cached_at_tick: 1,
            },
        );
        assert!(ops.resolve_actor_native_binding(actor).is_some());

        // ExpressionSquash & SubMeshMask are tracked natively (no longer no-op arms).
        ops.apply_garment_action(
            actor,
            8,
            2,
            GarmentActionKind::ExpressionSquash {
                expression_id: 0xCAFE_0001,
                value: -0.65,
            },
            4.0,
        );
        ops.apply_garment_action(
            actor,
            8,
            2,
            GarmentActionKind::SubMeshMask {
                hide_chunk_bits: 0x0000_00F3,
            },
            4.0,
        );
        assert_eq!(
            ops.active_garment_expression_squash(77, 0xCAFE_0001),
            Some(-0.65)
        );
        assert_eq!(ops.active_garment_submesh_mask(77, 8), Some(0x0000_00F3));

        // Flushing ped variation invalidates `live_skeleton_cache[77]` immediately to avoid dangling crSkeleton*.
        assert!(ops.flush_ped_variation(77));
        assert!(ops.resolve_actor_native_binding(actor).is_none());
    }

    #[test]
    fn live_capabilities_need_an_attached_backend_a_confirmed_gate_and_real_state() {
        let base = CapabilitySet::EMPTY.with(Capability::GameCommands);
        let attached = LiveCapabilityInputs {
            mode: LiveBackendMode::DirectRage,
            backend_attached: true,
            ..LiveCapabilityInputs::DETACHED
        };

        // Stub mode supports nothing; an attached backend with nothing else known can only
        // issue natives.
        assert_eq!(
            compute_live_capabilities(LiveCapabilityInputs::DETACHED),
            CapabilitySet::EMPTY
        );
        assert_eq!(compute_live_capabilities(attached), base);

        // The gate: unbound or confirmed lets natives through, unknown and tripped do not.
        for (gate, expected) in [
            (None, base),
            (Some(GateState::Unknown), CapabilitySet::EMPTY),
            (Some(GateState::Confirmed), base),
            (Some(GateState::Tripped), CapabilitySet::EMPTY),
        ] {
            assert_eq!(
                compute_live_capabilities(LiveCapabilityInputs { gate, ..attached }),
                expected,
                "gate {gate:?}"
            );
        }

        // Skeleton pose needs the symbols, a verified layout, the detour and write permission.
        let armed = LiveCapabilityInputs {
            skeleton_symbols_configured: true,
            skeleton_layout_verified: true,
            skeleton_hook_installed: true,
            skeleton_hook_write_enabled: true,
            ..attached
        };
        assert_eq!(
            compute_live_capabilities(armed),
            base.with(Capability::SkeletonPose)
        );
        for missing in 0..4 {
            let mut inputs = armed;
            match missing {
                0 => inputs.skeleton_symbols_configured = false,
                1 => inputs.skeleton_layout_verified = false,
                2 => inputs.skeleton_hook_installed = false,
                _ => inputs.skeleton_hook_write_enabled = false,
            }
            assert_eq!(compute_live_capabilities(inputs), base, "missing {missing}");
        }

        // Each remaining capability follows exactly one observation.
        for (cap, inputs) in [
            (
                Capability::GarmentCategory,
                LiveCapabilityInputs {
                    garment_natives_resolved: true,
                    ..attached
                },
            ),
            (
                Capability::WorldProbe,
                LiveCapabilityInputs {
                    probe_natives_resolved: true,
                    ..attached
                },
            ),
            (
                Capability::NativePrompt,
                LiveCapabilityInputs {
                    prompt_natives_resolved: true,
                    ..attached
                },
            ),
            (
                Capability::CustomBodyDraw,
                LiveCapabilityInputs {
                    custom_mesh_renderer_ready: true,
                    ..attached
                },
            ),
        ] {
            assert_eq!(compute_live_capabilities(inputs), base.with(cap));
        }

        // Every combination: nothing without natives reaching the game, and never a garment
        // state, which this backend has no native for.
        let flag = |bits: u32, i: u32| bits & (1 << i) != 0;
        for bits in 0u32..(1 << 9) {
            for mode in [
                LiveBackendMode::StubFallback,
                LiveBackendMode::ScriptHookRdr2,
                LiveBackendMode::DirectRage,
            ] {
                for gate in [
                    None,
                    Some(GateState::Unknown),
                    Some(GateState::Confirmed),
                    Some(GateState::Tripped),
                ] {
                    let inputs = LiveCapabilityInputs {
                        mode,
                        backend_attached: flag(bits, 0),
                        gate,
                        skeleton_symbols_configured: flag(bits, 1),
                        skeleton_layout_verified: flag(bits, 2),
                        skeleton_hook_installed: flag(bits, 3),
                        skeleton_hook_write_enabled: flag(bits, 4),
                        garment_natives_resolved: flag(bits, 5),
                        probe_natives_resolved: flag(bits, 6),
                        prompt_natives_resolved: flag(bits, 7),
                        custom_mesh_renderer_ready: flag(bits, 8),
                    };
                    let caps = compute_live_capabilities(inputs);
                    let reach = mode != LiveBackendMode::StubFallback
                        && inputs.backend_attached
                        && matches!(gate, None | Some(GateState::Confirmed));
                    assert_eq!(caps.contains(Capability::GameCommands), reach);
                    assert!(reach || caps.is_empty(), "{inputs:?} -> {caps:?}");
                    assert!(!caps.contains(Capability::GarmentState));
                }
            }
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_ops_compute_live_capabilities_from_their_own_state() {
        use crate::rdr2_natives;

        static GATE: SafetyGate = SafetyGate::new(1);
        unsafe extern "C" fn answers_one(ctx: *mut ScrNativeCallContext) {
            unsafe { &mut *ctx }.set_result_u64(1);
        }
        let base = CapabilitySet::EMPTY.with(Capability::GameCommands);

        // Stub fallback, and a direct table with nothing in it, never reach the game.
        let stub = Win32Rage9Ops::new_stub_fallback();
        assert_eq!(stub.live_capability_inputs().mode, LiveBackendMode::StubFallback);
        assert_eq!(stub.capabilities().live, CapabilitySet::EMPTY);
        let empty =
            Win32Rage9Ops::from_direct_natives(LiveNativeHandlerTable::new(), None, None, 0);
        assert_eq!(empty.capabilities().live, CapabilitySet::EMPTY);

        let mut table = LiveNativeHandlerTable::new();
        table.register(rdr2_natives::GET_ENTITY_HEALTH, answers_one);
        let mut ops = Win32Rage9Ops::from_direct_natives(table.clone(), None, None, 0);
        ops.bind_safety_gate(&GATE);

        // Gate unknown: nothing is supported, whatever else is in place.
        assert_eq!(GATE.state(), GateState::Unknown);
        assert_eq!(ops.live_capability_inputs().gate, Some(GateState::Unknown));
        assert_eq!(ops.capabilities().live, CapabilitySet::EMPTY);

        // Gate confirmed: natives go through, but the table has no clothing, probe or prompt
        // natives and no skeleton symbols are configured.
        GATE.observe(SessionProbe::SinglePlayer, false);
        assert!(GATE.is_confirmed());
        let inputs = ops.live_capability_inputs();
        assert!(inputs.backend_attached);
        assert!(!inputs.skeleton_symbols_configured);
        assert!(!inputs.garment_natives_resolved);
        assert!(!inputs.probe_natives_resolved);
        assert!(!inputs.prompt_natives_resolved);
        assert_eq!(compute_live_capabilities(inputs), base);
        assert!(ops.capabilities().live.contains(Capability::GameCommands));
        assert!(!ops.capabilities().live.contains(Capability::SkeletonPose));

        // Skeleton symbols configured with a verified layout: pose is supported exactly when
        // the detour is also installed and writing (process state the test does not own).
        ops.configure_cr_skeleton(
            0x1_4000_0000,
            SkeletonLayoutSpec::rdr2_rage8(),
            BoneIdMap::rdr2_rage8(),
        );
        let inputs = ops.live_capability_inputs();
        assert!(inputs.skeleton_symbols_configured && inputs.skeleton_layout_verified);
        assert!(compute_live_capabilities(LiveCapabilityInputs {
            skeleton_hook_installed: true,
            skeleton_hook_write_enabled: true,
            ..inputs
        })
        .contains(Capability::SkeletonPose));
        assert!(!compute_live_capabilities(LiveCapabilityInputs {
            skeleton_hook_installed: false,
            ..inputs
        })
        .contains(Capability::SkeletonPose));

        // An unverified layout, or no symbol address, is reported as it is.
        ops.configure_cr_skeleton(
            0x1_4000_0000,
            SkeletonLayoutSpec::gta6_rage9_unverified(),
            BoneIdMap::rdr2_rage8(),
        );
        assert!(!ops.live_capability_inputs().skeleton_layout_verified);
        assert!(!ops.capabilities().live.contains(Capability::SkeletonPose));
        ops.configure_cr_skeleton(0, SkeletonLayoutSpec::rdr2_rage8(), BoneIdMap::rdr2_rage8());
        assert!(!ops.live_capability_inputs().skeleton_symbols_configured);
        assert!(!ops.capabilities().live.contains(Capability::SkeletonPose));

        // Clothing, probes and prompts appear only once every native they issue resolves.
        let mut partial = table.clone();
        partial.register(rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY, answers_one);
        partial.register(rdr2_natives::GET_SHAPE_TEST_RESULT, answers_one);
        partial.register(rdr2_natives::UI_PROMPT_REGISTER_BEGIN, answers_one);
        let mut partial_ops = Win32Rage9Ops::from_direct_natives(partial, None, None, 0);
        partial_ops.bind_safety_gate(&GATE);
        assert_eq!(partial_ops.capabilities().live, base);

        let mut full = table;
        for hash in [
            rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
            rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE,
            rdr2_natives::APPLY_SHOP_ITEM_TO_PED,
            rdr2_natives::UPDATE_PED_VARIATION,
            rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
            rdr2_natives::GET_SHAPE_TEST_RESULT,
            rdr2_natives::UI_PROMPT_REGISTER_BEGIN,
            rdr2_natives::UI_PROMPT_REGISTER_END,
        ] {
            full.register(hash, answers_one);
        }
        let mut full_ops = Win32Rage9Ops::from_direct_natives(full, None, None, 0);
        full_ops.bind_safety_gate(&GATE);
        let live = full_ops.capabilities().live;
        assert!(live.contains(Capability::GarmentCategory));
        assert!(live.contains(Capability::WorldProbe));
        assert!(live.contains(Capability::NativePrompt));
        assert!(!live.contains(Capability::GarmentState));
        // The design-tier flags are separate from the live set and stay as planned.
        assert!(full_ops.capabilities().supports_two_bone_ik);

        // Gate tripped: nothing is supported any more, on any of them.
        GATE.trip();
        assert_eq!(ops.capabilities().live, CapabilitySet::EMPTY);
        assert_eq!(partial_ops.capabilities().live, CapabilitySet::EMPTY);
        assert_eq!(full_ops.capabilities().live, CapabilitySet::EMPTY);
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_ops_report_unsupported_and_failed_ops_instead_of_silent_success() {
        use crate::rdr2_natives;
        use std::sync::atomic::{AtomicU32, Ordering};

        static CALLS: AtomicU32 = AtomicU32::new(0);
        static GATE: SafetyGate = SafetyGate::new(1);
        unsafe extern "C" fn counted(ctx: *mut ScrNativeCallContext) {
            CALLS.fetch_add(1, Ordering::SeqCst);
            unsafe { &mut *ctx }.set_result_u64(1);
        }

        let actor = EntityHandle::new(77, 1);
        let pose = [BonePoseOverride {
            bone_id: backlot_bridge::bones::SKEL_L_HAND,
            local_translation: None,
            local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
            local_scale: None,
            weight: 1.0,
        }];
        let effector = SixDofEffectorParams {
            actor,
            source_bone_id: backlot_bridge::bones::SKEL_L_HAND,
            source_offset_local: [0.0; 3],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: [0.1, 0.2, 0.3],
            target_rot: None,
            position_weight: 1.0,
            orientation_weight: 0.0,
            align_mode: 0,
        };
        let outerwear = backlot_bridge::GarmentSlotId::Outerwear.as_u8();
        let remove_coat = GarmentActionKind::RemoveCategory {
            category_hash: rdr2_natives::PED_CATEGORY_COATS,
            drop_as_prop: false,
        };

        // Stub fallback: every request that asks for something is unsupported; a request
        // that only clears state always succeeds.
        let mut stub = Win32Rage9Ops::new_stub_fallback();
        assert_eq!(
            stub.set_garment_state(actor, outerwear, 1, 0, 0, 2.0),
            OpOutcome::Unsupported
        );
        assert_eq!(
            stub.apply_bone_pose_overrides(actor, 1, 2, false, 1.0, &pose),
            OpOutcome::Unsupported
        );
        assert_eq!(
            stub.apply_bone_pose_overrides(actor, 1, 2, false, 0.0, &pose),
            OpOutcome::Applied
        );
        assert_eq!(
            stub.set_two_bone_ik_pin(actor, LimbSlot::LeftHand, [0.1; 3], [0.0, 1.0, 0.0], 1.0),
            OpOutcome::Unsupported
        );
        assert_eq!(
            stub.set_two_bone_ik_pin(actor, LimbSlot::LeftHand, [0.1; 3], [0.0, 1.0, 0.0], 0.0),
            OpOutcome::Applied
        );
        assert_eq!(stub.set_six_dof_effector(effector), OpOutcome::Unsupported);
        assert_eq!(
            stub.set_pelvis_offset(actor, [0.0, 0.0, 0.05], 1.0),
            OpOutcome::Unsupported
        );
        assert_eq!(
            stub.apply_garment_action(actor, outerwear, 2, remove_coat, 0.0),
            OpOutcome::Unsupported
        );

        // Attached, with the two natives a category removal issues.
        let mut table = LiveNativeHandlerTable::new();
        table.register(rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY, counted);
        table.register(rdr2_natives::UPDATE_PED_VARIATION, counted);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);

        // No native takes a garment state, and no skeleton symbols are configured.
        assert_eq!(
            ops.set_garment_state(actor, outerwear, 1, 0, 0, 2.0),
            OpOutcome::Unsupported
        );
        assert_eq!(
            ops.apply_bone_pose_overrides(actor, 1, 2, false, 1.0, &pose),
            OpOutcome::Unsupported
        );
        assert_eq!(ops.set_six_dof_effector(effector), OpOutcome::Unsupported);
        assert_eq!(CALLS.load(Ordering::SeqCst), 0);

        // A category removal goes through: the removal plus one variation flush.
        assert_eq!(
            ops.apply_garment_action(actor, outerwear, 2, remove_coat, 0.0),
            OpOutcome::Applied
        );
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);

        // A slot the engine has no category for, and the two stored-only actions, issue
        // nothing and say so.
        assert_eq!(
            ops.apply_garment_action(
                actor,
                backlot_bridge::GarmentSlotId::UnderTop.as_u8(),
                2,
                GarmentActionKind::RemoveCategory {
                    category_hash: 0,
                    drop_as_prop: false,
                },
                0.0,
            ),
            OpOutcome::Unsupported
        );
        assert_eq!(
            ops.apply_garment_action(
                actor,
                outerwear,
                2,
                GarmentActionKind::ExpressionSquash {
                    expression_id: 0xCAFE_0001,
                    value: -0.5,
                },
                0.0,
            ),
            OpOutcome::Unsupported
        );
        assert_eq!(
            ops.apply_garment_action(
                actor,
                outerwear,
                2,
                GarmentActionKind::SubMeshMask {
                    hide_chunk_bits: 0x0F,
                },
                0.0,
            ),
            OpOutcome::Unsupported
        );
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);

        // A native the table cannot resolve, or an actor that is not an entity: failed.
        assert_eq!(
            ops.apply_garment_action(
                actor,
                outerwear,
                0,
                GarmentActionKind::ComponentSwap {
                    item_hash: 0x5555_1234,
                    drawable_id: 0,
                    texture_id: 0,
                    drop_as_prop: false,
                },
                0.0,
            ),
            OpOutcome::Failed
        );
        assert_eq!(
            ops.apply_garment_action(EntityHandle::new(0, 0), outerwear, 2, remove_coat, 0.0),
            OpOutcome::Failed
        );
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);

        // Gate bound and not confirmed: unsupported, and nothing reaches the game.
        ops.bind_safety_gate(&GATE);
        assert_eq!(
            ops.apply_garment_action(actor, outerwear, 2, remove_coat, 0.0),
            OpOutcome::Unsupported
        );
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);
        GATE.trip();
        assert_eq!(
            ops.apply_garment_action(actor, outerwear, 2, remove_coat, 0.0),
            OpOutcome::Unsupported
        );
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn rage9_bridge_collects_refused_ops_into_one_report_per_drain() {
        let mut ops = StubNativeOps::default();
        let actor = ops.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        assert_eq!(ops.capabilities().live, StubNativeOps::RECORDED_CAPABILITIES);
        ops.set_capability(Capability::GarmentState, false);
        assert!(!ops.capabilities().live.contains(Capability::GarmentState));

        let mut bridge = Rage9Bridge::new(ops);
        bridge.bind_current_thread_as_script_fiber();
        let mut snap = WorldSnapshot::with_capacity(4, 32, 0, 0);
        bridge.capture_snapshot(1, &mut snap);

        let garment_state = StampedCommand {
            issued_tick: 1,
            command: SceneCommand::SetGarmentState {
                actor,
                slot: 3,
                state: 1,
                drawable: 0,
                texture: 0,
                thickness_mm: 2.0,
            },
        };
        let category = SceneCommand::ApplyGarmentAction {
            actor,
            slot_id: 3,
            state_id: 2,
            action: GarmentActionKind::RemoveCategory {
                category_hash: 0,
                drop_as_prop: false,
            },
            thickness_mm: 0.0,
        };
        let pose = |weight| SceneCommand::ApplyBonePoseOverrides {
            actor,
            clip_hash: 1,
            bone_mask: 2,
            additive: false,
            weight,
            overrides: vec![BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_L_HAND,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            }],
        };

        // The refused op is not recorded by the stub, the supported ones are, and the report
        // names the refused op once however many commands asked for it.
        bridge.execute_commands(
            1,
            &[
                garment_state.clone(),
                garment_state,
                StampedCommand {
                    issued_tick: 1,
                    command: category.clone(),
                },
                StampedCommand {
                    issued_tick: 1,
                    command: pose(1.0),
                },
            ],
        );
        let recorded = bridge.ops().recorded_calls();
        assert!(!recorded
            .iter()
            .any(|c| matches!(c, RecordedNativeCall::SetGarmentState { .. })));
        assert!(recorded
            .iter()
            .any(|c| matches!(c, RecordedNativeCall::ApplyGarmentAction { .. })));
        assert!(recorded
            .iter()
            .any(|c| matches!(c, RecordedNativeCall::ApplyBonePoseOverrides { .. })));
        let report = GameBridge::take_op_report(&mut bridge);
        assert_eq!(
            report.unsupported_ops().collect::<Vec<_>>(),
            vec![BridgeOp::GarmentState]
        );
        assert_eq!(report.failed_ops().count(), 0);
        assert!(GameBridge::take_op_report(&mut bridge).is_empty());

        // A refused category action on a backend that does support categories means the
        // slot has none; with categories off it is the category action itself.
        bridge.note_op_outcome(&category, OpOutcome::Unsupported);
        assert_eq!(
            GameBridge::take_op_report(&mut bridge)
                .unsupported_ops()
                .collect::<Vec<_>>(),
            vec![BridgeOp::GarmentUncategorizedSlot]
        );
        bridge
            .ops_mut()
            .set_capability(Capability::GarmentCategory, false);
        bridge.execute_commands(
            2,
            &[StampedCommand {
                issued_tick: 2,
                command: category,
            }],
        );
        assert_eq!(
            GameBridge::take_op_report(&mut bridge)
                .unsupported_ops()
                .collect::<Vec<_>>(),
            vec![BridgeOp::GarmentCategoryAction]
        );

        // A garment state that only records the action right after it is not reported: the
        // action is what changes the game. On its own it is.
        bridge.ops_mut().set_capability(Capability::GarmentCategory, true);
        let paired_action = SceneCommand::ApplyGarmentAction {
            actor,
            slot_id: 3,
            state_id: 1,
            action: GarmentActionKind::WearableState { state_hash: 7 },
            thickness_mm: 2.0,
        };
        let state_cmd = || StampedCommand {
            issued_tick: 3,
            command: SceneCommand::SetGarmentState {
                actor,
                slot: 3,
                state: 1,
                drawable: 0,
                texture: 0,
                thickness_mm: 2.0,
            },
        };
        bridge.execute_commands(
            3,
            &[
                state_cmd(),
                StampedCommand {
                    issued_tick: 3,
                    command: paired_action,
                },
            ],
        );
        assert!(GameBridge::take_op_report(&mut bridge).is_empty());
        bridge.execute_commands(3, &[state_cmd()]);
        assert!(GameBridge::take_op_report(&mut bridge).is_unsupported(BridgeOp::GarmentState));

        // Failures are kept apart from refusals, and a command that only clears state is
        // never reported whatever the backend says.
        bridge.note_op_outcome(&pose(1.0), OpOutcome::Failed);
        bridge.note_op_outcome(&pose(0.0), OpOutcome::Unsupported);
        let report = GameBridge::take_op_report(&mut bridge);
        assert!(report.is_failed(BridgeOp::BonePoseOverrides));
        assert_eq!(report.unsupported_ops().count(), 0);

        // Switching the base capability off switches everything off.
        bridge
            .ops_mut()
            .set_capability(Capability::GameCommands, false);
        assert_eq!(bridge.capabilities().live, CapabilitySet::EMPTY);
    }

    #[test]
    fn closed_loop_procedural_clip_routes_to_post_base_pose_procedural_and_populates_calibrated_hands() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let snap = build_rdr2_a_pose_full_62_plus_facial_snapshot(42, true);
        let cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &ops.bone_map,
            &ops.retarget_profile,
            1,
            &[],
            0,
            0,
        );
        assert!(
            cached.calibrated_hands[0].is_some() && cached.calibrated_hands[1].is_some(),
            "62-bone RDR2 snapshot with PH sockets + finger chains must extract both calibrated hands"
        );
        let left_hand = cached.calibrated_hands[0].as_ref().unwrap();
        let right_hand = cached.calibrated_hands[1].as_ref().unwrap();
        assert!(left_hand
            .ph_socket_local_m
            .expect("PH_L_Hand socket present")
            .iter()
            .all(|v| v.is_finite()));
        assert!(right_hand
            .ph_socket_local_m
            .expect("PH_R_Hand socket present")
            .iter()
            .all(|v| v.is_finite()));
        for digit in &left_hand.digits {
            assert!(digit.base_pos_l.iter().all(|v| v.is_finite()));
            assert!(digit.seg_vecs_l.iter().flatten().all(|v| v.is_finite()));
        }

        let actor = EntityHandle::new(42, 1);
        ops.handle_to_entity_va = 0x7FF7_0001_0000;
        ops.live_skeleton_cache.insert(42, cached);

        let base_clip = backlot_bridge::hash_canonical_str("test_clip_base");
        let breathe_clip = backlot_bridge::hash_canonical_str("__backlot_reactive_drivers:clip");
        assert!(!backlot_bridge::is_closed_loop_procedural_clip_hash(base_clip));
        assert!(backlot_bridge::is_closed_loop_procedural_clip_hash(breathe_clip));

        let body_ov = vec![BonePoseOverride {
            bone_id: backlot_bridge::bones::SKEL_SPINE2,
            local_rotation: Some([0.0, 0.0, 0.05, 0.99875]),
            local_translation: None,
            local_scale: None,
            weight: 1.0,
        }];
        let mut facial_and_body_ov = body_ov.clone();
        facial_and_body_ov.push(BonePoseOverride {
            bone_id: backlot_bridge::resolve_bone_id("FB_Jaw_000"),
            local_rotation: Some([0.05, 0.0, 0.0, 0.99875]),
            local_translation: None,
            local_scale: None,
            weight: 1.0,
        });

        ops.apply_bone_pose_overrides(actor, base_clip, 1, false, 1.0, &body_ov);
        ops.apply_bone_pose_overrides(actor, breathe_clip, 2, true, 1.0, &facial_and_body_ov);

        let guard = ops.skeleton_queue.acquire_snapshot();
        let ov = guard
            .frame()
            .actors
            .iter()
            .find(|a| a.actor == actor)
            .expect("published actor override");
        assert_ne!(ov.pre_ik_slot_idx, u8::MAX);
        assert!(!ov.canonical_sample_bones.is_empty());
        assert!(ov.canonical_sample_bones.len() <= MAX_PRE_IK_BONES);

        assert!(
            ov.resolved_layers
                .iter()
                .any(|l| l.pass == CrSkeletonPassOrder::PostAnimPreSkinning),
            "base clip must stay in PostAnimPreSkinning"
        );
        assert!(
            ov.resolved_layers
                .iter()
                .any(|l| l.pass == CrSkeletonPassOrder::PostBasePoseProcedural),
            "closed-loop procedural clip must route to PostBasePoseProcedural"
        );
        assert!(
            ov.resolved_layers
                .iter()
                .any(|l| l.pass == CrSkeletonPassOrder::PostFacialAndHelper),
            "facial bones must stay in PostFacialAndHelper"
        );
        assert!(
            !ov.batch.post_anim_pre_skinning.is_empty()
                && !ov.batch.post_base_pose_procedural.is_empty()
                && !ov.batch.post_facial_and_helper.is_empty(),
            "Mat34V batch splits must mirror PostAnimPreSkinning, PostBasePoseProcedural, and PostFacialAndHelper"
        );
    }

    #[test]
    fn epic34_phase2_pre_expr_ik_sorts_after_base_clip_and_suppresses_stage2_fighting() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let snap = build_rdr2_a_pose_full_62_plus_facial_snapshot(77, true);
        let cached = build_cached_live_skeleton_from_snapshot(
            &snap,
            &ops.bone_map,
            &ops.retarget_profile,
            1,
            &[],
            0,
            0,
        );
        let actor = EntityHandle::new(77, 1);
        ops.live_skeleton_cache.insert(77, cached);

        let base_clip = backlot_bridge::hash_canonical_str("test_base_clip");
        let base_mask = backlot_bridge::hash_canonical_str("full");
        let base_ovs = vec![
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_PELVIS,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_HAND,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            },
        ];
        ops.apply_bone_pose_overrides(actor, base_clip, base_mask, false, 1.0, &base_ovs);
        // Also arm legacy Stage-2 6-DoF effector & foot pin on the same actor.
        ops.set_six_dof_effector(SixDofEffectorParams {
            actor,
            source_bone_id: backlot_bridge::bones::SKEL_R_HAND,
            source_offset_local: [0.0; 3],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: [0.0, -0.5, 1.2],
            target_rot: None,
            position_weight: 1.0,
            orientation_weight: 0.0,
            align_mode: 0,
        });
        // Now publish Stage-1 PRE_EXPR_IK covering SKEL_R_UpperArm / Forearm / Hand!
        let pre_expr_ovs = vec![
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_UPPER_ARM,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.1, 0.995]),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_FOREARM,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.3, 0.954]),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_HAND,
                local_translation: None,
                local_rotation: Some([0.2, 0.0, 0.0, 0.98]),
                local_scale: None,
                weight: 1.0,
            },
            // Neutral palm prop socket (`PH_R_Hand`) must pass through the `PH_*` physics filter
            // when driven by `PRE_EXPR_IK` so native idle twist never skews held props.
            BonePoseOverride {
                bone_id: backlot_bridge::bones::PH_R_HAND,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            },
        ];
        ops.apply_bone_pose_overrides(
            actor,
            backlot_bridge::PRE_EXPR_IK_CLIP_HASH,
            backlot_bridge::PRE_EXPR_IK_MASK_HASH,
            false,
            1.0,
            &pre_expr_ovs,
        );

        let guard = ops.skeleton_queue.acquire_snapshot();
        let ov = guard
            .frame()
            .actors
            .iter()
            .find(|a| a.actor == actor)
            .expect("published actor override");
        let pre_skin_priorities: Vec<i16> = ov
            .resolved_layers
            .iter()
            .filter(|l| l.pass == CrSkeletonPassOrder::PostAnimPreSkinning)
            .map(|l| l.priority)
            .collect();
        assert!(
            pre_skin_priorities.contains(&10) && pre_skin_priorities.contains(&18),
            "base clip (10) and PRE_EXPR_IK (18) must both live in PostAnimPreSkinning: {pre_skin_priorities:?}"
        );
        assert!(
            pre_skin_priorities.windows(2).all(|w| w[0] <= w[1]),
            "PRE_EXPR_IK (18) must sort strictly after base clip (10)"
        );
        let ph_r_idx = ops
            .live_skeleton_cache
            .get(&77)
            .expect("cached skeleton")
            .resolve_bone(backlot_bridge::bones::PH_R_HAND, &ops.bone_map)
            .expect("PH_R_Hand bone present in synthetic skeleton")
            .bone_index;
        let pre_expr_layer = ov
            .resolved_layers
            .iter()
            .find(|l| l.pass == CrSkeletonPassOrder::PostAnimPreSkinning && l.priority == 18)
            .expect("PRE_EXPR_IK layer published");
        assert!(
            pre_expr_layer.writes.iter().any(|w| w.bone_index == ph_r_idx),
            "PRE_EXPR_IK must admit canonical PH_R_Hand prop socket (idx={ph_r_idx}) through PH_* filter"
        );
        assert!(
            ov.live_six_dof_effectors[LimbSlot::RightHand as usize].is_none(),
            "Stage-2 live_six_dof_effectors[RightHand] must be suppressed when PRE_EXPR_IK solved SKEL_R_Hand"
        );
        assert!(
            ov.self_collision.enabled,
            "arm-vs-torso self_collision stays on for the actor; only solved arms are skipped"
        );
        assert_eq!(
            ov.self_collision.skip_arms_mask, 2,
            "PRE_EXPR_IK solved only the right arm: skip it (bit 1), keep the left arm's pushout"
        );
    }

    /// A scripted ScriptHookRDR2 for the scene-actor lifecycle tests: `PEDS` is what the ped
    /// pool enumerates (player `77` included), `GONE` peds fail `DOES_ENTITY_EXIST`, and
    /// `COMBAT` / `RAGDOLL` peds report that state. Every native call is logged.
    macro_rules! scene_ped_mock {
        () => {
            use core::sync::atomic::{AtomicU64, Ordering};
            use std::sync::Mutex;

            static LAST_HASH: AtomicU64 = AtomicU64::new(0);
            static ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
            static CALL_LOG: Mutex<Vec<(u64, Vec<u64>)>> = Mutex::new(Vec::new());
            static PEDS: Mutex<Vec<i32>> = Mutex::new(Vec::new());
            static GONE: Mutex<Vec<i32>> = Mutex::new(Vec::new());
            static MODEL: AtomicU64 = AtomicU64::new(123);
            static COMBAT: Mutex<Vec<i32>> = Mutex::new(Vec::new());
            static RAGDOLL: Mutex<Vec<i32>> = Mutex::new(Vec::new());
            static RET: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

            unsafe extern "C" fn sh_reg(
                _h: *mut core::ffi::c_void,
                _f: crate::scripthook_rdr2::ScriptMainFn,
            ) {
            }
            unsafe extern "C" fn sh_unreg(_h: *mut core::ffi::c_void) {}
            unsafe extern "C" fn sh_wait(_ms: u32) {}
            unsafe extern "C" fn sh_init(hash: u64) {
                LAST_HASH.store(hash, Ordering::SeqCst);
                ARGS.lock().unwrap().clear();
            }
            unsafe extern "C" fn sh_push(arg: u64) {
                ARGS.lock().unwrap().push(arg);
            }
            unsafe extern "C" fn sh_call() -> *mut u64 {
                let h = LAST_HASH.load(Ordering::SeqCst);
                let args = ARGS.lock().unwrap().clone();
                let ped = args.first().map_or(0, |a| *a as i32);
                CALL_LOG.lock().unwrap().push((h, args));
                let listed = |list: &Mutex<Vec<i32>>| u64::from(list.lock().unwrap().contains(&ped));
                for slot in &RET {
                    slot.store(0, Ordering::SeqCst);
                }
                match h {
                    crate::rdr2_natives::PLAYER_PED_ID => RET[0].store(77, Ordering::SeqCst),
                    crate::rdr2_natives::GET_ENTITY_MODEL => {
                        RET[0].store(MODEL.load(Ordering::SeqCst), Ordering::SeqCst);
                    }
                    crate::rdr2_natives::DOES_ENTITY_EXIST => {
                        RET[0].store(1 - listed(&GONE), Ordering::SeqCst);
                    }
                    crate::rdr2_natives::IS_PED_IN_COMBAT => {
                        RET[0].store(listed(&COMBAT), Ordering::SeqCst);
                    }
                    crate::rdr2_natives::IS_PED_RAGDOLL => {
                        RET[0].store(listed(&RAGDOLL), Ordering::SeqCst);
                    }
                    crate::rdr2_natives::GET_FRAME_TIME => {
                        RET[0].store(u64::from((1.0f32 / 60.0).to_bits()), Ordering::SeqCst);
                    }
                    _ => {}
                }
                RET.as_ptr() as *mut u64
            }
            unsafe extern "C" fn get_all_peds(buf: *mut i32, cap: i32) -> i32 {
                let peds = PEDS.lock().unwrap();
                let n = peds.len().min(cap.max(0) as usize);
                for (i, &p) in peds.iter().take(n).enumerate() {
                    unsafe { *buf.add(i) = p };
                }
                n as i32
            }
            fn make_ops() -> Win32Rage9Ops {
                CALL_LOG.lock().unwrap().clear();
                let mut sh = crate::scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
                    sh_reg, sh_unreg, sh_wait, sh_init, sh_push, sh_call,
                );
                sh.world_get_all_peds = Some(get_all_peds);
                Win32Rage9Ops::from_scripthook(sh)
            }
            #[allow(dead_code)]
            fn calls_for(hash: u64, ped: i32) -> Vec<Vec<u64>> {
                CALL_LOG
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(h, a)| {
                        *h == hash && a.first() == Some(&crate::scripthook_rdr2::arg_i32(ped))
                    })
                    .map(|(_, a)| a.clone())
                    .collect()
            }
        };
    }

    fn cached_test_skeleton(ops: &Win32Rage9Ops, ped: i32, tick: TickId) -> CachedLiveSkeleton {
        let snap = build_rdr2_a_pose_full_62_plus_facial_snapshot(ped, true);
        build_cached_live_skeleton_from_snapshot(
            &snap,
            &ops.bone_map,
            &ops.retarget_profile,
            tick,
            &[],
            0,
            0,
        )
    }

    fn test_body_fit() -> [BonePoseOverride; 5] {
        use backlot_bridge::bones::*;
        [
            SKEL_SPINE3,
            SKEL_L_UPPER_ARM,
            SKEL_R_UPPER_ARM,
            SKEL_L_THIGH,
            SKEL_R_THIGH,
        ]
        .map(|bone_id| BonePoseOverride {
            bone_id,
            local_translation: None,
            local_rotation: None,
            local_scale: Some([1.03; 3]),
            weight: 1.0,
        })
    }

    #[test]
    fn body_fit_receipt_requires_current_binding_generation_and_all_five_scales() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let actor = EntityHandle::new(77, 1);
        let mut cached = cached_test_skeleton(&ops, 77, 1);
        let mut locals = vec![RageTransformV::IDENTITY; cached.total_bones as usize];
        cached.transforms_ptr = locals.as_ptr() as usize;
        let id = cached.identity();
        ops.live_skeleton_cache.insert(77, cached);
        let queue = Arc::clone(&ops.skeleton_queue);
        let apply = |ops: &mut Win32Rage9Ops, scale: f32| {
            let mut fit = test_body_fit();
            for bone in &mut fit {
                bone.local_scale = Some([scale; 3]);
            }
            let _ = ops.apply_bone_pose_overrides(
                actor,
                BODY_LAYER.0,
                BODY_LAYER.1,
                false,
                1.0,
                &fit,
            );
            ops.active_skeleton_actors[&actor].layers[&BODY_LAYER]
                .fit
                .clone()
                .unwrap()
        };
        let run = |buf: &mut [RageTransformV]| {
            queue.try_apply_stage2_for_transform_v_skeleton(id.skeleton, id.count, true, buf)
        };
        // A sibling scene can write the same number of bones without satisfying the fit.
        let _ = ops.apply_bone_pose_overrides(actor, 3, 4, false, 1.0, &test_body_fit());
        let first = apply(&mut ops, 1.03);
        assert!(!first.confirmed(Some(id), &queue));
        let stale = queue.acquire_snapshot();
        assert!(run(&mut locals).matched);
        assert!(first.confirmed(Some(id), &queue));
        assert!(!first.confirmed(None, &queue));
        let mut rebound = id;
        rebound.signature ^= 1;
        assert!(!first.confirmed(Some(rebound), &queue));

        let next = apply(&mut ops, 1.05);
        assert!(!first.confirmed(Some(id), &queue));
        assert!(!next.confirmed(Some(id), &queue));
        assert!(run(&mut locals).matched);
        assert!(next.confirmed(Some(id), &queue));
        let applied = locals.clone();
        assert_eq!(applied.iter().filter(|tf| tf.scale[..3] == [1.05; 3]).count(), 5);
        let old = stale.apply_stage2_pre_skin_for_transform_v_skeleton(
            id.skeleton, id.count, true, &mut locals,
        );
        assert!(!old.matched);
        assert_eq!(locals, applied);
        assert!(next.confirmed(Some(id), &queue));
        drop(stale);
        assert!(
            !queue
                .try_apply_stage2_for_transform_v_skeleton(
                    id.skeleton,
                    id.count - 1,
                    true,
                    &mut locals,
                )
                .matched
        );
        assert!(!next.confirmed(Some(id), &queue));
        let mut other = vec![RageTransformV::IDENTITY; locals.len()];
        assert!(!run(&mut other).matched);
        assert!(other.iter().all(|tf| *tf == RageTransformV::IDENTITY));
        assert!(!next.confirmed(Some(id), &queue));
        locals.fill(RageTransformV::IDENTITY);
        // A later scene layer overwrites just one of the five intended scales.
        let mut conflict = test_body_fit();
        conflict[0].local_scale = Some([0.97; 3]);
        let _ = ops.apply_bone_pose_overrides(actor, 5, 6, true, 1.0, &conflict[..1]);
        assert!(run(&mut locals).matched);
        assert!(!next.confirmed(Some(id), &queue));
        let _ = ops.apply_bone_pose_overrides(actor, 5, 6, true, 0.0, &[]);
        assert!(run(&mut locals).matched);
        assert!(next.confirmed(Some(id), &queue));
        let _ = ops.apply_bone_pose_overrides(actor, BODY_LAYER.0, BODY_LAYER.1, false, 0.0, &[]);
        assert!(!next.confirmed(Some(id), &queue));
        assert!(ops.active_skeleton_actors[&actor]
            .layers
            .contains_key(&(3, 4)));
    }

    #[test]
    fn body_fit_stage2_rejects_pinned_stale_writes_and_retries_after_release() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let actor = EntityHandle::new(77, 1);
        let mut cached = cached_test_skeleton(&ops, 77, 1);
        let native = RageTransformV {
            translation: [0.3, -0.5, 1.2, 0.0],
            rotation: [0.0, 0.6, 0.0, 0.8],
            ..RageTransformV::IDENTITY
        };
        let mut locals = vec![native; cached.total_bones as usize];
        cached.transforms_ptr = locals.as_ptr() as usize;
        let id = cached.identity();
        ops.live_skeleton_cache.insert(77, cached);
        let _ = ops.apply_bone_pose_overrides(
            actor, BODY_LAYER.0, BODY_LAYER.1, false, 1.0, &test_body_fit(),
        );
        let queue = Arc::clone(&ops.skeleton_queue);
        let applied = queue.try_apply_stage2_for_transform_v_skeleton(
            id.skeleton, id.count, true, &mut locals,
        );
        assert!(applied.matched && applied.self_collision.is_none());
        let writes = &ops.active_skeleton_actors[&actor].layers[&BODY_LAYER].resolved_layers[0].writes;
        for (i, tf) in locals.iter().enumerate() {
            assert_eq!(tf.rotation, native.rotation);
            assert_eq!(tf.translation, native.translation);
            let scale = if writes.iter().any(|w| usize::from(w.bone_index) == i) {
                1.03
            } else {
                1.0
            };
            assert_eq!(tf.scale, [scale, scale, scale, 1.0]);
        }

        let mut pins = Vec::new();
        for tick in 2..64 {
            pins.push(queue.acquire_snapshot());
            ops.publish_active_skeleton_actors(tick);
            if ops.skeleton_state_dirty {
                break;
            }
        }
        assert!(ops.skeleton_state_dirty);
        let last = ops.last_published_skeleton_tick;
        assert!(!queue.has_active_overrides());
        let _ = ops.apply_bone_pose_overrides(actor, BODY_LAYER.0, BODY_LAYER.1, false, 0.0, &[]);
        assert!(ops.skeleton_state_dirty);
        assert_eq!(ops.last_published_skeleton_tick, last);
        locals.fill(native);
        assert!(!pins.last().unwrap().apply_stage2_pre_skin_for_transform_v_skeleton(
            id.skeleton, id.count, true, &mut locals,
        ).matched);
        assert!(locals.iter().all(|tf| tf.scale == native.scale));
        drop(pins);
        ops.begin_command_batch(100);
        ops.end_command_batch(100);
        assert!(!ops.skeleton_state_dirty);
        assert_eq!(ops.last_published_skeleton_tick, 100);
        assert!(queue.acquire_snapshot().frame().actors.is_empty());
    }

    #[test]
    fn rig_replacement_or_transform_pointer_reuse_revokes_all_resolved_writes() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let actor = EntityHandle::new(77, 1);
        let cached = cached_test_skeleton(&ops, 77, 1);
        let id = cached.identity();
        ops.live_skeleton_cache.insert(77, cached);
        let apply = |ops: &mut Win32Rage9Ops, layer: (u64, u64)| {
            let _ = ops.apply_bone_pose_overrides(
                actor, layer.0, layer.1, false, 1.0, &test_body_fit(),
            );
        };
        use cr_skeleton_hook::SkeletonIdentity;
        for changed in [
            SkeletonIdentity { skeleton: id.skeleton + 1, ..id },
            SkeletonIdentity { transforms: id.transforms + 1, ..id },
            SkeletonIdentity { count: id.count + 1, ..id },
            // Same CPed, skeleton, transform allocation and count, different bone map.
            SkeletonIdentity { signature: id.signature ^ 1, ..id },
        ] {
            ops.live_skeleton_cache.insert(77, cached_test_skeleton(&ops, 77, 1));
            apply(&mut ops, (3, 4));
            apply(&mut ops, BODY_LAYER);
            ops.invalidate_replaced_rig(77, Some(id));
            assert!(ops.active_skeleton_actors[&actor].layers.contains_key(&BODY_LAYER));
            ops.invalidate_replaced_rig(77, Some(changed));
            assert!(!ops.active_skeleton_actors.contains_key(&actor));
            assert!(!ops.skeleton_queue.has_active_overrides());
            assert_eq!(ops.cached_owner(77), Some(id.entity));
        }
        ops.live_skeleton_cache.insert(77, cached_test_skeleton(&ops, 77, 1));
        apply(&mut ops, (3, 4));
        apply(&mut ops, BODY_LAYER);
        assert!(ops.flush_ped_variation(77));
        assert!(!ops.active_skeleton_actors.contains_key(&actor));
        assert!(!ops.skeleton_queue.has_active_overrides());
        assert!(!ops.live_skeleton_cache.contains_key(&77));
    }

    #[test]
    fn body_fit_is_scale_only_atomic_persistent_and_independent_per_actor() {
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let a = EntityHandle::new(77, 1);
        let b = EntityHandle::new(88, 1);
        let mut fit = test_body_fit();
        let apply = |ops: &mut Win32Rage9Ops, actor, writes: &[BonePoseOverride]| {
            let _ = ops.apply_bone_pose_overrides(
                actor,
                BODY_LAYER.0,
                BODY_LAYER.1,
                false,
                if writes.is_empty() { 0.0 } else { 1.0 },
                writes,
            );
        };
        apply(&mut ops, a, &fit);
        assert!(ops.active_skeleton_actors.is_empty());
        for actor in [a, b] {
            let ped = Win32Rage9Ops::resolve_entity_id(actor);
            let cached = cached_test_skeleton(&ops, ped, 1);
            ops.live_skeleton_cache.insert(ped, cached);
            apply(&mut ops, actor, &fit);
            let state = &ops.active_skeleton_actors[&actor];
            assert!(!state.has_scene_work());
            assert_eq!(state.self_collision.blend_weight, 0.0);
            let layer = &state.layers[&BODY_LAYER];
            assert!(layer.batch.post_anim_pre_skinning.is_empty());
            assert_eq!(layer.resolved_layers[0].writes.len(), 5);
        }
        let published = ops.last_published_skeleton_tick;
        ops.begin_command_batch(100);
        ops.end_command_batch(100);
        assert_eq!(ops.last_published_skeleton_tick, published);
        let _ = ops.apply_bone_pose_overrides(a, 100, 200, false, 0.5, &fit);
        assert_eq!(
            ops.active_skeleton_actors[&a].self_collision.blend_weight,
            0.5
        );
        ops.stop_layered_clip(a, 0, 0.0);
        assert!(!ops.active_skeleton_actors[&a].has_scene_work());
        fit[0].local_scale = Some([0.97; 3]);
        let cached = ops.live_skeleton_cache.get_mut(&77).unwrap();
        cached.bones_by_resolved_id.clear();
        cached.bones_by_engine_id.clear();
        apply(&mut ops, a, &fit);
        assert_eq!(
            ops.active_skeleton_actors[&a].layers[&BODY_LAYER].resolved_layers[0].writes[0]
                .local_scale,
            Some([1.03; 3])
        );
        apply(&mut ops, a, &[]);
        assert!(!ops.active_skeleton_actors.contains_key(&a));
        assert!(ops.active_skeleton_actors.contains_key(&b));
        ops.forget_scene_ped(88);
        assert!(ops.active_skeleton_actors.is_empty());
    }

    #[test]
    fn shared_origin_preserves_pair_metres_and_native_child_lengths_in_both_workers() {
        use backlot_bridge::bones::{SKEL_PELVIS, SKEL_SPINE0};
        let mut ops = Win32Rage9Ops::new_stub_fallback();
        let actor = EntityHandle::new(42, 1);
        let mask = hash_canonical_str("shared_origin_full_body");
        let pose = [SKEL_PELVIS, SKEL_SPINE0].map(|bone_id| BonePoseOverride {
            bone_id,
            local_rotation: Some(glam::Quat::from_rotation_x(0.3).to_array()),
            local_translation: Some(if bone_id == SKEL_PELVIS {
                [0.0, -0.3, 0.0]
            } else {
                [0.0, 0.0, 0.15]
            }),
            local_scale: None,
            weight: 1.0,
        });
        ops.apply_bone_pose_overrides(actor, 901, mask, false, 1.0, &pose);
        assert!(!ops.active_skeleton_actors.contains_key(&actor));

        let mut skel = cached_test_skeleton(&ops, 42, 0);
        skel.skel_scale = 1.2;
        ops.live_skeleton_cache.insert(42, skel);
        ops.apply_bone_pose_overrides(actor, 901, mask, false, 1.0, &pose);
        let frame = ops.skeleton_queue().consume_latest(|f, _| f.clone()).unwrap();
        let a = &frame.actors[0];
        assert!(a.batch.post_anim_pre_skinning.is_empty());
        let pass = CrSkeletonPassOrder::PostAnimPreSkinning;
        let mut locals = [RageTransformV::IDENTITY; 3];
        locals[2].translation[2] = 0.10;
        apply_resolved_pose_layers_to_transform_v(
            &a.resolved_layers, pass, a.skel_scale, false, &mut locals,
        );
        assert!((locals[0].translation[1] - 0.3).abs() < 1e-5);
        assert_eq!(locals[2].translation[2], 0.10);
        assert!(locals[2].rotation_quat().angle_between(glam::Quat::IDENTITY) > 0.2);

        // Stage 1 uses separate read/write slots for position and rotation.
        let layout = CrFrameLayoutSpec::rdr2_rage8();
        let mut entries = vec![0u8; 3 * layout.pose_entry_stride];
        let mut buf = [0u8; 0x80];
        for (i, entry) in entries.chunks_mut(layout.pose_entry_stride).enumerate() {
            let t = i as u16 * 0x20;
            for (slot, off) in [t, t + 16, 0x60, t, t + 16, 0x60].iter().enumerate() {
                entry[slot * 2..slot * 2 + 2].copy_from_slice(&off.to_le_bytes());
            }
            buf[i * 32 + 28..i * 32 + 32].copy_from_slice(&1f32.to_le_bytes());
        }
        buf[0x48..0x4c].copy_from_slice(&0.10f32.to_le_bytes());
        let mut rotations = [0; cr_skeleton::STAGE1_BONE_MASK_WORDS];
        let mut translations = [0; cr_skeleton::STAGE1_BONE_MASK_WORDS];
        apply_resolved_pose_layers_to_cr_frame_buffer(
            &a.resolved_layers, a.skel_scale, false, false, &layout, &mut buf,
            Some(&entries), None, 0, &mut rotations, &mut translations,
        );
        assert_eq!(translations[0], 1);
        assert_ne!(rotations[0] & 4, 0);
        assert!((f32::from_le_bytes(buf[4..8].try_into().unwrap()) - 0.3).abs() < 1e-5);
        assert_eq!(&buf[0x48..0x4c], &0.10f32.to_le_bytes());
    }

    /// Put `actor` into the state a running scene leaves it in: shell on, AI locked and held,
    /// right hand pinned by IK.
    fn engage_scene_actor(ops: &mut Win32Rage9Ops, actor: EntityHandle) {
        let ped = Win32Rage9Ops::resolve_entity_id(actor);
        let cached = cached_test_skeleton(ops, ped, 0);
        ops.live_skeleton_cache.insert(ped, cached);
        ops.set_kinematic_scene_shell(actor, true, true);
        ops.set_ambient_ai_lock(actor, true);
        let _ = ops.set_two_bone_ik_pin(
            actor,
            LimbSlot::RightHand,
            [0.0, 0.3, 1.2],
            [0.0, 0.5, 1.0],
            1.0,
        );
        assert!(ops.kinematic_shell_peds.contains(&ped));
        assert!(ops.scene_holds.iter().any(|h| h.ped == ped));
        assert!(ops.active_skeleton_actors.contains_key(&actor));
    }

    #[test]
    fn native_bridge_forwards_release_commands_for_an_actor_missing_from_the_snapshot() {
        let mut ops = StubNativeOps::default();
        let actor = ops.spawn_actor(
            10,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );
        // No snapshot has listed the actor (as when it falls out of the snapshot's ped cap),
        // but it still exists in the game.
        let mut bridge = Rage9Bridge::new(ops);
        let mask = backlot_bridge::hash_canonical_str("upper");
        let releases = [
            stamp(SceneCommand::StopLayeredClip {
                actor,
                bone_mask: mask,
                blend_out_sec: 0.3,
            }),
            stamp(SceneCommand::SetTwoBoneIkPin {
                actor,
                limb: LimbSlot::RightHand,
                target_world: [0.0; 3],
                pole_world: [0.0; 3],
                weight: 0.0,
            }),
            stamp(SceneCommand::SetSixDofEffector {
                actor,
                source_bone_id: backlot_bridge::bones::SKEL_R_HAND,
                source_offset_local: [0.0; 3],
                source_rot_local: [0.0, 0.0, 0.0, 1.0],
                target_world: [0.0; 3],
                target_rot: None,
                position_weight: 0.0,
                orientation_weight: 0.0,
                align_mode: 0,
            }),
            stamp(SceneCommand::SetPelvisOffset {
                actor,
                delta_world: [0.0; 3],
                weight: 0.0,
            }),
            stamp(SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash: 7,
                bone_mask: mask,
                additive: false,
                weight: 0.0,
                overrides: Vec::new(),
            }),
            stamp(SceneCommand::SetPedIkControl {
                actor,
                disable_leg_ik: false,
                disable_torso_ik: false,
                disable_head_ik: false,
            }),
            stamp(SceneCommand::SetKinematicSceneShell {
                actor,
                enabled: false,
                disable_native_ik: false,
            }),
            stamp(SceneCommand::SetAmbientAiLock {
                actor,
                locked: false,
            }),
        ];
        assert_eq!(bridge.execute_commands(1, &releases), 0);
        assert_eq!(bridge.ops().recorded_calls().len(), releases.len());

        // Commands that engage something still need the actor in the snapshot.
        let engages = [
            stamp(SceneCommand::SetKinematicSceneShell {
                actor,
                enabled: true,
                disable_native_ik: true,
            }),
            stamp(SceneCommand::SetAmbientAiLock {
                actor,
                locked: true,
            }),
            stamp(SceneCommand::SetPedIkControl {
                actor,
                disable_leg_ik: true,
                disable_torso_ik: false,
                disable_head_ik: false,
            }),
        ];
        assert_eq!(bridge.execute_commands(2, &engages), 3);
        assert_eq!(bridge.ops().recorded_calls().len(), releases.len());

        // An actor that no longer exists is not released in the game.
        let gone = EntityHandle::new(99, 1);
        let dropped = bridge.execute_commands(
            3,
            &[stamp(SceneCommand::SetAmbientAiLock {
                actor: gone,
                locked: false,
            })],
        );
        assert_eq!(dropped, 1);
        assert_eq!(bridge.ops().recorded_calls().len(), releases.len());
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_releases_scene_peds_that_left_the_snapshot_or_the_game() {
        scene_ped_mock!();
        let deleted = EntityHandle::new(3000, 1);
        let unlisted = EntityHandle::new(4000, 1);
        *PEDS.lock().unwrap() = vec![77];

        let mut bridge = Rage9Bridge::new(make_ops());
        bridge.capture_snapshot(1, &mut WorldSnapshot::default());
        engage_scene_actor(bridge.ops_mut(), deleted);
        engage_scene_actor(bridge.ops_mut(), unlisted);

        // Ped 3000 is deleted by the game; ped 4000 still exists but the pool walk does not
        // list it. Tracked actors are still sampled by handle.
        GONE.lock().unwrap().push(3000);
        CALL_LOG.lock().unwrap().clear();
        let mut snap = WorldSnapshot::default();
        bridge.capture_snapshot(2, &mut snap);
        assert!(snap.actors.iter().all(|a| a.handle != deleted));
        assert!(snap.actors.iter().any(|a| a.handle == unlisted));
        // Simulate a later snapshot dropping the actor at the hard cap.
        bridge.known_generations.remove(&unlisted.raw);
        bridge.ops_mut().test_owner = Some((4000, 0x10000));
        let ops = bridge.ops();
        assert!(!ops.kinematic_shell_peds.contains(&3000));
        assert!(!ops.scene_holds.iter().any(|h| h.ped == 3000));
        assert!(!ops.active_skeleton_actors.contains_key(&deleted));
        assert!(calls_for(crate::rdr2_natives::FREEZE_ENTITY_POSITION, 3000).is_empty());
        assert!(ops.kinematic_shell_peds.contains(&4000), "an existing ped is not pruned");

        // The runner aborts 4000's scene because it left the snapshot: the release reaches
        // the game instead of being dropped, leaving the ped unfrozen, untasked and unposed.
        let releases = [
            stamp(SceneCommand::SetTwoBoneIkPin {
                actor: unlisted,
                limb: LimbSlot::RightHand,
                target_world: [0.0; 3],
                pole_world: [0.0; 3],
                weight: 0.0,
            }),
            stamp(SceneCommand::SetKinematicSceneShell {
                actor: unlisted,
                enabled: false,
                disable_native_ik: false,
            }),
            stamp(SceneCommand::SetAmbientAiLock {
                actor: unlisted,
                locked: false,
            }),
        ];
        assert_eq!(bridge.execute_commands(3, &releases), 0);
        let ops = bridge.ops();
        assert!(!ops.kinematic_shell_peds.contains(&4000));
        assert!(!ops.scene_holds.iter().any(|h| h.ped == 4000));
        assert!(!ops.active_skeleton_actors.contains_key(&unlisted));
        let unfreeze = calls_for(crate::rdr2_natives::FREEZE_ENTITY_POSITION, 4000);
        assert_eq!(unfreeze.last().map(|a| a[1]), Some(0), "ped 4000 unfrozen");

        // A release for the deleted ped touches no native and counts as dropped.
        CALL_LOG.lock().unwrap().clear();
        let dropped = bridge.execute_commands(
            4,
            &[stamp(SceneCommand::SetKinematicSceneShell {
                actor: deleted,
                enabled: false,
                disable_native_ik: false,
            })],
        );
        assert_eq!(dropped, 1);
        assert!(calls_for(crate::rdr2_natives::FREEZE_ENTITY_POSITION, 3000).is_empty());
    }

    #[test]
    #[allow(unsafe_code)]
    fn recycled_owner_drops_scene_and_fit_without_releasing_replacement() {
        scene_ped_mock!();
        let mut ops = make_ops();
        let actor = EntityHandle::new(77, 1);
        engage_scene_actor(&mut ops, actor);
        let id = ops.live_skeleton_cache[&77].identity();
        let _ = ops.apply_bone_pose_overrides(
            actor, BODY_LAYER.0, BODY_LAYER.1, false, 1.0, &test_body_fit(),
        );
        ops.last_six_dof_swivels.insert((actor, 0), 1.0);
        CALL_LOG.lock().unwrap().clear();
        ops.invalidate_replaced_rig(77, Some(cr_skeleton_hook::SkeletonIdentity {
            entity: id.entity + 1, ..id
        }));
        assert!(!ops.is_scene_ped(77));
        assert!(!ops.is_entity_valid(actor));
        assert!(ops.resolve_actor_native_binding(actor).is_none());
        assert!(ops.last_six_dof_swivels.is_empty());
        assert!(!ops.skeleton_queue.has_active_overrides());
        assert!(CALL_LOG.lock().unwrap().is_empty());
    }

    #[test]
    #[allow(unsafe_code)]
    fn ordinary_scene_releases_wait_for_the_original_model_and_owner() {
        scene_ped_mock!();
        let actor = EntityHandle::new(3100, 1);
        *PEDS.lock().unwrap() = vec![77, 3100];
        for (lost_owner, recovered_model, recovered_owner) in [
            (false, 123, 0x10000),
            (false, 456, 0x10000),
            (true, 123, 0x10000),
            (true, 123, 0x20000),
        ] {
            let original = recovered_model == 123 && recovered_owner == 0x10000;
            MODEL.store(123, Ordering::SeqCst);
            let mut bridge = Rage9Bridge::new(make_ops());
            let mut snap = WorldSnapshot::default();
            bridge.capture_snapshot(1, &mut snap);
            engage_scene_actor(bridge.ops_mut(), actor);
            bridge.ops_mut().test_owner = Some((3100, 0x10000));
            assert_eq!(bridge.execute_commands(1, &[stamp(
                SceneCommand::SnapshotActorAppearance { actor, scene: 8 },
            )]), 0);
            assert_eq!(bridge.active_outfit_count(), 0);
            assert_eq!(bridge.read_only_outfit_count(), 1);
            assert_eq!(bridge.execute_commands(1, &[stamp(SceneCommand::SwapVariation {
                actor, slot: 1, drawable: 2, texture: 0,
            })]), 1);
            assert_eq!(bridge.execute_commands(1, &[stamp(SceneCommand::ApplyGarmentAction {
                actor,
                slot_id: 3,
                state_id: 2,
                action: GarmentActionKind::RemoveCategory {
                    category_hash: rdr2_natives::PED_CATEGORY_COATS,
                    drop_as_prop: false,
                },
                thickness_mm: 0.0,
            })]), 1);
            let report = bridge.take_op_report();
            assert!(report.is_unsupported(BridgeOp::OutfitCaptureUnavailable));
            assert!(!report.is_unsupported(BridgeOp::GarmentUncategorizedSlot));
            let stop = stamp(SceneCommand::RestoreActorAppearance { actor, scene: 8 });
            assert_eq!(bridge.execute_commands(1, &[stop.clone(), stop]), 0);
            assert_eq!(bridge.read_only_outfit_count(), 0);
            // Seed an orphaned handle to exercise deferred cleanup without a native capture.
            let orphan = bridge.ops_mut().inner.alloc_outfit_snapshot(actor, 8).unwrap();
            bridge.outfit_pool.insert((actor, 8), Some(orphan));
            if lost_owner {
                bridge.ops_mut().test_owner = Some((9999, 0x10000));
            } else {
                MODEL.store(0, Ordering::SeqCst);
            }
            CALL_LOG.lock().unwrap().clear();
            bridge.capture_snapshot(2, &mut snap);
            assert_eq!(bridge.ops().model_unavailable(3100), !lost_owner);
            bridge.ops_mut().forget_vanished_actor(actor);
            assert!(bridge.ops().kinematic_shell_peds.contains(&3100));
            assert!(bridge.ops().scene_holds.iter().any(|h| h.ped == 3100));
            let releases = [
                stamp(SceneCommand::SetKinematicSceneShell { actor, enabled: false, disable_native_ik: false }),
                stamp(SceneCommand::SetAmbientAiLock { actor, locked: false }),
                stamp(SceneCommand::RestoreActorAppearance { actor, scene: 8 }),
            ];
            assert_eq!(bridge.execute_commands(2, &releases), 0);
            bridge.capture_snapshot(3, &mut snap);
            assert!(calls_for(rdr2_natives::FREEZE_ENTITY_POSITION, 3100).is_empty());
            assert!(calls_for(rdr2_natives::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, 3100).is_empty());
            assert_eq!(bridge.ops().inner.active_outfits().len(), 1);
            assert!(bridge.ops().is_scene_ped(3100));
            assert_eq!(bridge.ops().pending_releases.len(), 3);
            assert!(bridge.has_pending_scene_releases());
            MODEL.store(recovered_model, Ordering::SeqCst);
            bridge.ops_mut().test_owner = Some((3100, recovered_owner));
            bridge.capture_snapshot(4, &mut snap);
            bridge.capture_snapshot(5, &mut snap);
            assert!(bridge.take_op_report().is_failed(BridgeOp::OutfitRestore));
            assert!(bridge.take_op_report().is_empty());
            for hash in [rdr2_natives::FREEZE_ENTITY_POSITION, rdr2_natives::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS] {
                let calls = calls_for(hash, 3100);
                assert_eq!(calls.len(), usize::from(original));
                assert!(calls.iter().all(|args| args[1] == 0));
            }
            assert!(bridge.ops().inner.recorded_calls().iter().any(|call|
                matches!(call, RecordedNativeCall::FreeOutfitSnapshot(_))));
            assert!(!bridge.ops().inner.recorded_calls().iter().any(|call|
                matches!(call, RecordedNativeCall::RestoreOutfitSnapshot(_))));
            assert!(bridge.ops().inner.active_outfits().is_empty());
            assert!(bridge.ops().pending_releases.is_empty());
            assert!(!bridge.has_pending_scene_releases());
            assert!(!bridge.ops().is_scene_ped(3100));
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn ped_model_loss_blocks_drains_and_holds_until_recovery_or_reuse() {
        scene_ped_mock!();
        let actor = EntityHandle::new(3100, 1);
        *PEDS.lock().unwrap() = vec![77, 3100];
        for recovered in [123, 456] {
            MODEL.store(123, Ordering::SeqCst);
            let mut ops = make_ops();
            let mut snap = WorldSnapshot::default();
            ops.capture_snapshot(1, &mut snap);
            engage_scene_actor(&mut ops, actor);
            ops.test_owner = Some((3100, 0x10000));
            ops.kinematic_shell_peds.remove(&3100);
            ops.pending_anim_plays.push(PendingAnimPlay {
                    ped: 3100, dict: "scene".into(), clip: "idle".into(),
                    blend_in_speed: 1.0, blend_out_speed: 1.0, flags: 0, phase: 0.0, retries: 1,
                });
                ops.pending_prop_attaches.push(PendingPropAttach {
                    actor, scene: 1, prop_model_hash: 2, model_joaat: 3, bone_id: 4,
                    offset_local: [0.0; 3], rotation_local_euler_deg: [0.0; 3], retries: 1,
                });
            for (tick, model) in [(2, 0), (3, recovered)] {
                MODEL.store(model, Ordering::SeqCst);
                CALL_LOG.lock().unwrap().clear();
                ops.capture_snapshot(tick, &mut snap);
                assert_eq!(calls_for(rdr2_natives::GET_ENTITY_MODEL, 3100).len(), 1);
                let observed = snap.actors.iter().find(|a| a.handle == actor).unwrap();
                assert_eq!(observed.archetype_hash, model);
                if model != 123 {
                    assert!(!CALL_LOG.lock().unwrap().iter().any(|(hash, _)|
                        matches!(*hash, rdr2_natives::HAS_ANIM_DICT_LOADED | rdr2_natives::HAS_MODEL_LOADED)));
                    assert!(!ops.is_entity_valid(actor));
                    assert!(!ops.skeleton_queue.has_active_overrides());
                }
                match model {
                    0 => {
                        assert_eq!(ops.pending_anim_plays.len(), 1);
                        assert_eq!(ops.pending_prop_attaches.len(), 1);
                        assert_eq!(ops.actor_owner_matches(actor, 0x10000), None);
                        assert_eq!(ops.scene_hold_mut(3100).unwrap().quiet_ticks, 0);
                        ops.forget_vanished_actor(actor);
                        assert!(ops.is_scene_ped(3100));
                    }
                    123 => {
                        assert!(ops.pending_anim_plays.is_empty());
                        assert!(ops.pending_prop_attaches.is_empty());
                        assert!(CALL_LOG.lock().unwrap().iter().any(|(h, _)| *h == rdr2_natives::HAS_ANIM_DICT_LOADED));
                        assert!(CALL_LOG.lock().unwrap().iter().any(|(h, _)| *h == rdr2_natives::HAS_MODEL_LOADED));
                        assert_eq!(ops.actor_owner_matches(actor, 0x10000), Some(true));
                        assert_eq!(ops.scene_hold_mut(3100).unwrap().quiet_ticks, 1);
                    }
                    _ => {
                        assert_eq!(ops.actor_owner_matches(actor, 0x10000), Some(false));
                        assert!(!ops.is_scene_ped(3100));
                    }
                }
            }
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn recycled_preview_owner_is_pruned_before_queued_animation() {
        scene_ped_mock!();
        let mut ops = make_ops();
        let actor = EntityHandle::new(3100, 1);
        engage_scene_actor(&mut ops, actor);
        ops.pending_anim_plays.push(PendingAnimPlay {
            ped: 3100,
            dict: "scene".into(),
            clip: "idle".into(),
            blend_in_speed: 1.0,
            blend_out_speed: 1.0,
            flags: 0,
            phase: 0.0,
            retries: 0,
        });
        ops.test_owner = Some((3100, 0x20000));
        CALL_LOG.lock().unwrap().clear();
        ops.capture_snapshot(1, &mut WorldSnapshot::default());
        assert!(!ops.is_scene_ped(3100));
        assert!(ops.pending_anim_plays.is_empty());
        assert!(!ops.is_entity_valid(actor));
        assert!(calls_for(rdr2_natives::FREEZE_ENTITY_POSITION, 3100).is_empty());
        assert!(calls_for(rdr2_natives::TASK_PLAY_ANIM, 3100).is_empty());
    }

    #[test]
    #[allow(unsafe_code)]
    fn omitted_actor_keeps_owner_during_rig_loss_and_cannot_transfer_shell() {
        scene_ped_mock!();
        *PEDS.lock().unwrap() = vec![77];
        let mut ops = make_ops();
        let actor = EntityHandle::new(3100, 1);
        engage_scene_actor(&mut ops, actor);
        ops.invalidate_replaced_rig(3100, None);
        assert!(!ops.skeleton_queue.has_active_overrides());
        assert_eq!(ops.cached_owner(3100), Some(0x10000));
        let mut snap = WorldSnapshot::default();
        ops.capture_snapshot(1, &mut snap);
        assert!(snap.actors.iter().any(|a| a.handle == actor));
        assert!(ops.is_scene_ped(3100));
        ops.test_owner = Some((3100, 0x20000));
        CALL_LOG.lock().unwrap().clear();
        ops.capture_snapshot(2, &mut snap);
        assert!(!ops.is_scene_ped(3100));
        assert!(ops.cached_owner(3100).is_none());
        assert!(calls_for(rdr2_natives::FREEZE_ENTITY_POSITION, 3100).is_empty());
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_forgets_a_deleted_kinematic_shell_ped_without_a_release() {
        scene_ped_mock!();
        *PEDS.lock().unwrap() = vec![77];
        let mut ops = make_ops();
        let actor = EntityHandle::new(3100, 1);
        ops.capture_snapshot(1, &mut WorldSnapshot::default());
        engage_scene_actor(&mut ops, actor);
        // The hold pass skips kinematic-shell peds; the deleted ped must be dropped anyway.
        GONE.lock().unwrap().push(3100);
        ops.capture_snapshot(2, &mut WorldSnapshot::default());
        assert!(ops.scene_holds.is_empty());
        assert!(ops.kinematic_shell_peds.is_empty());
        assert!(ops.active_skeleton_actors.is_empty());
        assert!(!ops.skeleton_queue.has_active_overrides());
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_ai_release_keeps_the_task_of_a_fighting_or_ragdolling_ped() {
        scene_ped_mock!();
        *PEDS.lock().unwrap() = vec![77];
        let mut ops = make_ops();
        ops.capture_snapshot(1, &mut WorldSnapshot::default());
        let calm = EntityHandle::new(6000, 1);
        let fighting = EntityHandle::new(6001, 1);
        let falling = EntityHandle::new(6002, 1);
        for actor in [calm, fighting, falling] {
            ops.set_ambient_ai_lock(actor, true);
        }
        COMBAT.lock().unwrap().push(6001);
        RAGDOLL.lock().unwrap().push(6002);
        CALL_LOG.lock().unwrap().clear();
        for actor in [calm, fighting, falling] {
            ops.set_ambient_ai_lock(actor, false);
        }
        assert_eq!(calls_for(crate::rdr2_natives::CLEAR_PED_TASKS, 6000).len(), 1);
        assert_eq!(calls_for(crate::rdr2_natives::CLEAR_PED_SECONDARY_TASK, 6000).len(), 1);
        for ped in [6001, 6002] {
            assert!(
                calls_for(crate::rdr2_natives::CLEAR_PED_TASKS, ped).is_empty()
                    && calls_for(crate::rdr2_natives::CLEAR_PED_SECONDARY_TASK, ped).is_empty(),
                "ped {ped}: the combat / ragdoll task the game gave it must survive the release"
            );
            assert!(calls_for(crate::rdr2_natives::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, ped)
                .iter()
                .any(|a| a[1] == 0));
        }
        assert!(ops.scene_holds.is_empty());
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_keeps_scene_actors_inside_the_snapshot_ped_cap() {
        scene_ped_mock!();
        // 100 ambient peds come first in pool order; the scene ped is listed last.
        let mut pool: Vec<i32> = (1000..1100).collect();
        pool.push(5000);
        *PEDS.lock().unwrap() = pool;
        let mut ops = make_ops();
        let scene_ped = EntityHandle::new(5000, 1);
        ops.kinematic_shell_peds.insert(5000);

        let mut snap = WorldSnapshot::default();
        ops.capture_snapshot(1, &mut snap);
        assert_eq!(snap.actors.len(), 64);
        assert_eq!(snap.actors[0].handle, EntityHandle::new(77, 1), "player first");
        assert!(
            snap.actors.iter().any(|a| a.handle == scene_ped),
            "a scene actor must never fall out of the snapshot because of pool order"
        );
        // Everyone else keeps pool order.
        let ambient: Vec<u32> = snap
            .actors
            .iter()
            .map(|a| a.handle.raw)
            .filter(|&r| (1000..1100).contains(&r))
            .collect();
        assert!(ambient.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(ambient.first(), Some(&1000));
    }

    #[test]
    #[allow(unsafe_code)]
    fn win32_rage9_ops_samples_the_live_skeleton_of_every_scene_actor() {
        scene_ped_mock!();
        // The player and 12 held scene peds fill the first 12 snapshot slots; ped 5000, also a
        // scene actor, comes after them.
        let held: Vec<i32> = (2000..2012).collect();
        let mut pool = vec![77];
        pool.extend(&held);
        pool.extend(1000..1010);
        pool.push(5000);
        *PEDS.lock().unwrap() = pool;
        let mut ops = make_ops();
        ops.test_owner = Some((5000, 0x10000));
        for &ped in &held {
            ops.scene_holds.push(SceneHold {
                ped,
                navigating: true,
                quiet_ticks: 0,
                anchor: None,
                native_anim_task: false,
                standing: false,
                repins: 0,
            });
        }
        ops.kinematic_shell_peds.insert(5000);
        let mut cached = cached_test_skeleton(&ops, 5000, 1);
        cached.rest_metrics.pelvis_height_mm = 1234;
        cached.rest_metrics.recompute_hash();
        let measured = cached.rest_metrics;
        ops.live_skeleton_cache.insert(5000, cached);

        let mut snap = WorldSnapshot::default();
        ops.capture_snapshot(1, &mut snap);
        let index = snap
            .actors
            .iter()
            .position(|a| a.handle.raw == 5000)
            .expect("scene ped in snapshot");
        assert!(index >= 12, "the test needs ped 5000 past the 12-actor sampling budget");
        assert_ne!(measured, SkeletonMetrics::preset_average());
        assert_eq!(
            snap.actors[index].skeleton, measured,
            "a scene actor's measured skeleton is used, not the default preset"
        );
    }
}
