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
pub mod intercept;
pub mod native_invoker;
pub mod overlay_tessellator;
pub mod rdr2_natives;
pub mod scripthook_rdr2;
pub mod seh;
pub mod triple_buffer;

pub use basis::{
    backlot_heading_rad_to_rage_deg, backlot_to_rage_transform, euler_xyz_deg_to_rage_yxz_deg,
    ground_root_to_rage_entity_coords, rage_entity_coords_to_ground_root,
    rage_heading_deg_to_backlot_rad, rage_to_backlot_transform, rage_yxz_deg_to_euler_xyz_deg,
};
pub use bone_map::{BoneIdMap, CanonicalBoneId, EngineBoneId, SkeletonBoneIndex};
pub use cr_skeleton::{
    apply_resolved_pose_layers_to_transform_v, canonical_quat_to_rage_obj_delta,
    canonical_vec_to_rage_obj_delta, compute_live_rest_object_rotations,
    derive_skeleton_metrics_from_cr_skeleton, is_post_facial_or_helper_bone,
    rebuild_object_matrices, reconcile_root_motion_with_entity_matrix,
    resolve_arm_torso_self_collision, retarget_local_rotation, retarget_local_translation,
    should_preserve_physics_bone, ClothColliderCapsule, CrActorSkeletonOverride, CrBoneMatrix3x4,
    CrSkeletonFrame, CrSkeletonHookContract, CrSkeletonPassOrder, CrSkeletonPoseView,
    CrSkeletonWriteBatch, CrSkeletonWriteQueue, EuphoriaHandoffPayload, LiveRestBone,
    PoseLayerMode, PoseRetargetMode, RageMat34V, RageTransformV, ResolvedBoneWrite,
    ResolvedPoseLayer, SelfCollisionArmIndices, SkeletonLayoutSpec, SkeletonTransformFormat,
    MAX_SAFE_BONE_TRANSLATION_DELTA_M,
};
pub use cr_skeleton_hook::{
    cr_skeleton_hook_stats, discover_cr_skeleton_symbols_from_pe,
    discover_live_cr_skeleton_symbols, read_live_entity_skeleton, sample_live_world_bones_fast,
    set_cr_skeleton_has_active_overrides, set_cr_skeleton_hook_write_enabled, CrSkeletonHookStats,
    CrSkeletonUpdateDetour, DiscoveredCrSkeletonSymbols, LiveEntitySkeletonSnapshot,
    RDR2_CR_FRAME_FAST_POSE_SIG, RDR2_CR_SKELETON_UPDATE_SIG,
};
pub use detour::{
    analyze_x64_prologue, build_abs_jmp_detour, disassemble_x64_slice, encode_abs_jmp,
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
pub use dx12_overlay::{
    global_overlay_queue, poll_xinput_gamepad_to_queue, project_world_to_screen,
    push_world_axes_3d, push_world_box_3d, push_world_line_3d, rasterize_draw_list_rgba,
    CameraProjection, OverlayColor, OverlayCommand, OverlayDrawList, OverlayFrameQueue,
    OverlayKeyEvent, OverlayPointerEvent, OverlayPointerKind, VK_GAMEPAD_A, VK_GAMEPAD_B,
    VK_GAMEPAD_DPAD_DOWN, VK_GAMEPAD_DPAD_LEFT, VK_GAMEPAD_DPAD_RIGHT, VK_GAMEPAD_DPAD_UP,
    VK_GAMEPAD_LEFT_SHOULDER, VK_GAMEPAD_RIGHT_SHOULDER, VK_GAMEPAD_X, VK_GAMEPAD_Y,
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

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, RwLock},
    thread::ThreadId,
};

use backlot_bridge::{
    bones::bone_id_to_name, default_biped_bones, ActorSnapshot, ActorStateFlags, AnimClipHash,
    AnimCommand, AnimDictHash, AnimDictStatus, BonePoseOverride, BridgeCapabilities,
    CameraInputCommand, CommandDomain, EconomyCommand, EntityCommand, EntityHandle,
    EventsCommand, GameBridge, InternedId, LimbSlot, LiveNativeArg, LiveNativeCallResult,
    LiveNativeTraceEntry, LiveSkeletonBoneSample, LiveSkeletonInspectResult, MenuUiCommand,
    NativeCommand, PedCommand, ResourceStreamLedger,
    SceneCommand, SceneInstanceId, SkeletonMetrics, SpatialClearance, StampedCommand,
    StreamResourceKind, StreamResourceStatus, SurfaceHit, TickId, TransformPod, VehicleCommand,
    VehicleSnapshot, WearableFlags, WorldFxCommand, WorldSnapshot,
};
pub use backlot_scan::{AddressLib, AddressLibHeader, NativeCrossmap, SignatureChain};

/// Data-driven engine target profile separating game-specific AddressLib and NativeCrossmap
/// tables from the core engine. Defaults to GTA VI (`rage9`), with an optional RDR2 (`rage8`)
/// testbed constructor for validating hooks ahead of GTA VI PC launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameTargetProfile {
    pub game_id: String,
    pub engine_gen: String,
    pub module_name: String,
    pub address_lib: Option<AddressLib>,
    pub crossmap: Option<NativeCrossmap>,
    pub bone_map: BoneIdMap,
    pub skeleton_layout: SkeletonLayoutSpec,
}

impl GameTargetProfile {
    pub fn gta6_default() -> Self {
        Self {
            game_id: "gta6".into(),
            engine_gen: "rage9".into(),
            module_name: "GTA6.exe".into(),
            address_lib: None,
            crossmap: None,
            bone_map: BoneIdMap::gta5_canonical(),
            skeleton_layout: SkeletonLayoutSpec::gta6_rage9_unverified(),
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
            skeleton_layout: SkeletonLayoutSpec::rdr2_rage8(),
        }
    }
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
    SignatureChain {
        symbol: "rdr2_ped_pool",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_vehicle_pool",
        patterns: &[],
    },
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
pub const fn planned_rage9_capabilities() -> BridgeCapabilities {
    BridgeCapabilities {
        supports_additive_bone_masks: true,
        supports_two_bone_ik: true,
        supports_continuous_euphoria: true,
        supports_scaleform_hud: true,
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
pub trait Rage9NativeOps: Send + std::fmt::Debug + 'static {
    fn capabilities(&self) -> BridgeCapabilities {
        planned_rage9_capabilities()
    }

    fn is_entity_valid(&self, handle: EntityHandle) -> bool;

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot);

    fn request_anim_dict(&mut self, dict: AnimDictHash);
    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus;
    fn release_anim_dict(&mut self, dict: AnimDictHash);

    fn alloc_outfit_snapshot(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
    ) -> Option<OutfitPoolHandle>;
    fn restore_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool;
    fn free_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool;

    fn set_pairwise_no_collision(&mut self, a: EntityHandle, b: EntityHandle, suppress: bool);
    fn set_ambient_ai_lock(&mut self, actor: EntityHandle, locked: bool);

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
    );
    fn set_six_dof_effector(&mut self, params: SixDofEffectorParams);
    fn set_pelvis_offset(&mut self, actor: EntityHandle, delta_world: [f32; 3], weight: f32);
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
    );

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
    );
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

    fn is_online_session_active(&mut self) -> bool {
        false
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

    fn register_anim_names(
        &mut self,
        _dict_names: &[(AnimDictHash, String)],
        _clip_names: &[(AnimClipHash, String)],
    ) {
    }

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

/// 100% safe, cross-platform stub implementation of `Rage9NativeOps` for deterministic CI
/// on macOS and Windows.
#[derive(Debug, Default)]
pub struct StubNativeOps {
    next_raw_id: u32,
    next_outfit_id: u64,
    actors: BTreeMap<u32, ActorSnapshot>,
    player_handle: EntityHandle,
    dicts: BTreeMap<AnimDictHash, (u32, AnimDictStatus)>,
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
}

impl StubNativeOps {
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
            },
        );
        handle
    }

    pub fn despawn_actor(&mut self, handle: EntityHandle) -> bool {
        if let Some(existing) = self.actors.get(&handle.raw) {
            if existing.handle.gen == handle.gen {
                self.actors.remove(&handle.raw);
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
        for (&dict, &(_refs, status)) in &self.dicts {
            if status == AnimDictStatus::Loaded {
                out.loaded_anim_dicts.push(dict);
            }
        }
    }

    fn request_anim_dict(&mut self, dict: AnimDictHash) {
        let entry = self
            .dicts
            .entry(dict)
            .or_insert((0, AnimDictStatus::Loaded));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = AnimDictStatus::Loaded;
        self.recorded_calls
            .push(RecordedNativeCall::RequestAnimDict(dict));
    }

    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
        self.dicts
            .get(&dict)
            .map(|(_, status)| *status)
            .unwrap_or(AnimDictStatus::Unloaded)
    }

    fn release_anim_dict(&mut self, dict: AnimDictHash) {
        if let Some((refs, _)) = self.dicts.get_mut(&dict) {
            *refs = refs.saturating_sub(1);
            if *refs == 0 {
                self.dicts.remove(&dict);
            }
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
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetTwoBoneIkPin {
                actor,
                limb,
                target_world,
                pole_world,
                weight,
            });
    }

    fn set_six_dof_effector(&mut self, params: SixDofEffectorParams) {
        self.recorded_calls
            .push(RecordedNativeCall::SetSixDofEffector(params));
    }

    fn set_pelvis_offset(&mut self, actor: EntityHandle, delta_world: [f32; 3], weight: f32) {
        self.recorded_calls
            .push(RecordedNativeCall::SetPelvisOffset {
                actor,
                delta_world,
                weight,
            });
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
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight,
                overrides: overrides.to_vec(),
            });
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
    ) {
        self.recorded_calls
            .push(RecordedNativeCall::SetGarmentState {
                actor,
                slot,
                state,
                drawable,
                texture,
                thickness_mm,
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

    fn is_online_session_active(&mut self) -> bool {
        self.online_session_active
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

    fn request_stream_asset(&mut self, kind: StreamResourceKind, hash: u64, name: Option<&str>) {
        if kind == StreamResourceKind::AnimDict {
            self.request_anim_dict(hash);
        }
        let _ = self.stream_ledger.request(kind, hash, name, 0);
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
        }
        let _ = self.stream_ledger.release(kind, hash);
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

#[derive(Debug, Clone)]
struct CachedLiveSkeleton {
    cr_skeleton_ptr: usize,
    total_bones: u32,
    skel_scale: f32,
    bones_by_engine_id: BTreeMap<u16, LiveRestBone>,
    /// Root bone (`SKEL_ROOT`, idx 0) used for translation-only whole-body sway so holsters,
    /// gunbelts, coats, and composite sub-skeletons never detach or float.
    root_bone: Option<LiveRestBone>,
    /// Sibling `SKEL_Spine_Root` bone (RAGE 8 splits `Pelvis` and `Spine_Root` under `SKEL_ROOT`).
    spine_root_bone: Option<LiveRestBone>,
    /// Pre-resolved bone indices for real-time arm-vs-torso/coat/gunbelt self-collision pushout.
    self_collision: SelfCollisionArmIndices,
    /// Pre-resolved `(canonical_bone_id, live_bone_index, rest_obj_rot)` tuples for fast per-tick `WorldSnapshot`.
    canonical_bone_indices: Vec<(u16, u16, [f32; 4])>,
    cached_at_tick: TickId,
}

/// RAGE 8/9 native ops adapter supporting `ScriptHookRdr2`, `DirectRage`, and deterministic
/// `StubFallback` execution. All live native calls execute inside MSVC SEH + script-fiber guards.
#[derive(Debug)]
pub struct Win32Rage9Ops {
    mode: LiveBackendMode,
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
    anim_dict_refcounts: BTreeMap<AnimDictHash, u32>,
    active_ped_clips: BTreeMap<(EntityHandle, InternedId), (AnimDictHash, AnimClipHash)>,
    stream_ledger: ResourceStreamLedger,
    active_cam_handles: BTreeMap<SceneInstanceId, i32>,
    freecam_handle: i32,
    registered_prompts: BTreeMap<u64, i32>,
    prompt_modes: BTreeMap<u64, u8>,
    databinding_containers: BTreeMap<String, u64>,
    known_bone_names: BTreeMap<u16, String>,
    skeleton_queue: Arc<CrSkeletonWriteQueue>,
    skeleton_layout: SkeletonLayoutSpec,
    bone_map: BoneIdMap,
    handle_to_entity_va: u64,
    live_skeleton_cache: BTreeMap<i32, CachedLiveSkeleton>,
    skeleton_tick: u64,
    pending_skeleton_actors: Vec<CrActorSkeletonOverride>,
    skeleton_overrides_written_this_tick: bool,
    /// Live meta-ped component snapshots backing `OutfitPoolHandle` (`handle_id -> (ped, hashes)`).
    live_outfit_snapshots: BTreeMap<u64, (i32, Vec<u32>)>,
    /// Queued vehicle spawns awaiting async `REQUEST_MODEL` / `HAS_MODEL_LOADED` completion.
    pending_vehicle_spawns: Vec<(u32, [f32; 3], f32, u8)>,
    /// Queued `TASK_PLAY_ANIM` calls awaiting async `REQUEST_ANIM_DICT` / `HAS_ANIM_DICT_LOADED`.
    pending_anim_plays: Vec<PendingAnimPlay>,
    /// Ring buffer of recent live native / animation / camera calls for `backlot-cli live trace`.
    native_trace: VecDeque<LiveNativeTraceEntry>,
    native_trace_seq: u64,
    last_trace_tick: TickId,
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
            anim_dict_refcounts: BTreeMap::new(),
            active_ped_clips: BTreeMap::new(),
            stream_ledger: ResourceStreamLedger::new(),
            active_cam_handles: BTreeMap::new(),
            freecam_handle: 0,
            registered_prompts: BTreeMap::new(),
            prompt_modes: BTreeMap::new(),
            databinding_containers: BTreeMap::new(),
            known_bone_names,
            skeleton_queue: Arc::new(CrSkeletonWriteQueue::new()),
            skeleton_layout: SkeletonLayoutSpec::rdr2_rage8(),
            bone_map: BoneIdMap::rdr2_rage8(),
            handle_to_entity_va: 0,
            live_skeleton_cache: BTreeMap::new(),
            skeleton_tick: 0,
            pending_skeleton_actors: Vec::new(),
            skeleton_overrides_written_this_tick: false,
            live_outfit_snapshots: BTreeMap::new(),
            pending_vehicle_spawns: Vec::new(),
            pending_anim_plays: Vec::new(),
            native_trace: VecDeque::with_capacity(128),
            native_trace_seq: 0,
            last_trace_tick: 0,
        }
    }

    /// Attempt to connect to an already-loaded `ScriptHookRDR2.dll`, falling back cleanly to
    /// `StubFallback` when running offline or without `ScriptHookRDR2.dll`.
    pub fn auto_connected() -> Self {
        let mut ops = Self::new_stub_fallback();
        let _ = ops.auto_connect();
        ops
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

    fn record_native_trace(&mut self, op: &str, detail: String, ok: bool) {
        self.native_trace_seq = self.native_trace_seq.saturating_add(1);
        if self.native_trace.len() >= 128 {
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

    fn resolve_or_refresh_cached_skeleton(&mut self, entity_id: i32) -> Option<CachedLiveSkeleton> {
        if entity_id == 0 || self.handle_to_entity_va == 0 || !self.skeleton_layout.is_verified() {
            return None;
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
        let mut bones_by_engine_id = BTreeMap::new();
        for bone in &snap.rest_bones {
            bones_by_engine_id
                .entry(bone.engine_bone_id)
                .or_insert(*bone);
        }

        // Dynamically discover sibling `SKEL_Spine_Root` (e.g. idx 81 in RDR2) whenever
        // `SKEL_Spine0`'s parent is distinct from `SKEL_Pelvis`.
        let pel_eng = self
            .bone_map
            .to_engine(CanonicalBoneId(backlot_bridge::bones::SKEL_PELVIS))
            .0;
        let sp0_eng = self
            .bone_map
            .to_engine(CanonicalBoneId(backlot_bridge::bones::SKEL_SPINE0))
            .0;
        let spine_root_bone = match (
            bones_by_engine_id.get(&pel_eng),
            bones_by_engine_id.get(&sp0_eng),
        ) {
            (Some(pel), Some(sp0))
                if sp0.parent_index >= 0
                    && sp0.parent_index as u16 != pel.bone_index
                    && (sp0.parent_index as usize) < snap.rest_bones.len() =>
            {
                Some(snap.rest_bones[sp0.parent_index as usize])
            }
            _ => None,
        };

        // Pre-resolve arm-vs-torso/coat/gunbelt self-collision & foot-floor clamp indices.
        let root_bone = snap.rest_bones.first().copied();
        let lookup_canon = |canon_id: u16| -> Option<LiveRestBone> {
            let eng = self.bone_map.to_engine(CanonicalBoneId(canon_id)).0;
            bones_by_engine_id.get(&eng).copied()
        };
        let l_foot = lookup_canon(backlot_bridge::bones::SKEL_L_FOOT);
        let r_foot = lookup_canon(backlot_bridge::bones::SKEL_R_FOOT);
        let prev_cached = self.live_skeleton_cache.get(&entity_id).cloned();
        let has_active_override_for_ped = self.skeleton_queue.has_active_overrides()
            && self
                .pending_skeleton_actors
                .iter()
                .any(|e| Self::resolve_entity_id(e.actor) == entity_id);
        let (l_foot_idx, r_foot_idx, foot_floor_z, foot_floor_clamp_enabled) =
            match (l_foot, r_foot) {
                (Some(lf), Some(rf)) => {
                    // Freeze `foot_floor_z` while overrides are active on this ped so the 30-tick
                    // refresh never ratchets the standing floor up from a mid-bounce pose!
                    if let Some(ref prev) = prev_cached {
                        if has_active_override_for_ped
                            && prev.self_collision.foot_floor_clamp_enabled
                            && prev.self_collision.foot_floor_z.is_finite()
                        {
                            (
                                lf.bone_index,
                                rf.bone_index,
                                prev.self_collision.foot_floor_z,
                                true,
                            )
                        } else {
                            let lf_z = snap
                                .object_positions
                                .get(lf.bone_index as usize)
                                .map(|p| p[2])
                                .unwrap_or(-0.90);
                            let rf_z = snap
                                .object_positions
                                .get(rf.bone_index as usize)
                                .map(|p| p[2])
                                .unwrap_or(-0.90);
                            let floor_z = if lf_z.is_finite() && rf_z.is_finite() {
                                lf_z.min(rf_z).clamp(-1.35, -0.45)
                            } else {
                                -0.90
                            };
                            (lf.bone_index, rf.bone_index, floor_z, true)
                        }
                    } else {
                        let lf_z = snap
                            .object_positions
                            .get(lf.bone_index as usize)
                            .map(|p| p[2])
                            .unwrap_or(-0.90);
                        let rf_z = snap
                            .object_positions
                            .get(rf.bone_index as usize)
                            .map(|p| p[2])
                            .unwrap_or(-0.90);
                        let floor_z = if lf_z.is_finite() && rf_z.is_finite() {
                            lf_z.min(rf_z).clamp(-1.35, -0.45)
                        } else {
                            -0.90
                        };
                        (lf.bone_index, rf.bone_index, floor_z, true)
                    }
                }
                _ => (0, 0, -0.90, false),
            };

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
                // Derive torso & arm collision capsule radii directly from the actor's live
                // shoulder-to-shoulder width (scales automatically across ped sizes/builds).
                let shoulder_width = match (
                    snap.object_positions.get(lu.bone_index as usize),
                    snap.object_positions.get(ru.bone_index as usize),
                ) {
                    (Some(lp), Some(rp)) => {
                        let dx = lp[0] - rp[0];
                        let dy = lp[1] - rp[1];
                        let dz = lp[2] - rp[2];
                        let d = (dx * dx + dy * dy + dz * dz).sqrt();
                        if d.is_finite() && d > 0.15 && d < 1.2 {
                            d
                        } else {
                            0.38
                        }
                    }
                    _ => 0.38,
                };
                let torso_radius_m = (shoulder_width * 0.40).clamp(0.11, 0.24);
                let arm_radius_m = (shoulder_width * 0.11).clamp(0.03, 0.065);
                SelfCollisionArmIndices {
                    enabled: true,
                    root_idx: root_bone.map_or(0, |b| b.bone_index),
                    pelvis_idx: pel.bone_index,
                    chest_idx: ch.bone_index,
                    l_shoulder_parent_idx: lu.parent_index,
                    l_upper_arm_idx: lu.bone_index,
                    l_forearm_idx: lf.bone_index,
                    l_hand_idx: lh.bone_index,
                    r_shoulder_parent_idx: ru.parent_index,
                    r_upper_arm_idx: ru.bone_index,
                    r_forearm_idx: rf.bone_index,
                    r_hand_idx: rh.bone_index,
                    l_foot_idx,
                    r_foot_idx,
                    foot_floor_z,
                    foot_floor_clamp_enabled,
                    torso_radius_m,
                    arm_radius_m,
                    blend_weight: 0.0,
                }
            }
            _ => SelfCollisionArmIndices::default(),
        };

        // Pre-resolve the 22 canonical biped bone indices + rest object rotations for fast per-tick `WorldSnapshot` reads.
        let mut canonical_bone_indices = Vec::with_capacity(backlot_bridge::RAGE9_BIPED_V1_BONES.len());
        for &(_, canon_id) in backlot_bridge::RAGE9_BIPED_V1_BONES {
            if let Some(b) = lookup_canon(canon_id) {
                canonical_bone_indices.push((canon_id, b.bone_index, b.rest_obj_rot));
            }
        }

        let cached = CachedLiveSkeleton {
            cr_skeleton_ptr: snap.cr_skeleton_ptr,
            total_bones: snap.total_bones,
            skel_scale: snap.skel_scale,
            bones_by_engine_id,
            root_bone,
            spine_root_bone,
            self_collision,
            canonical_bone_indices,
            cached_at_tick: cur_tick,
        };
        self.live_skeleton_cache.insert(entity_id, cached.clone());
        Some(cached)
    }

    pub fn register_anim_dict_name(&mut self, dict: AnimDictHash, name: impl Into<String>) {
        self.anim_dicts_by_hash.insert(dict, name.into());
    }

    pub fn register_clip_name(&mut self, clip: AnimClipHash, name: impl Into<String>) {
        self.clip_names_by_hash.insert(clip, name.into());
    }

    pub fn register_bone_name(&mut self, bone_id: u16, name: impl Into<String>) {
        self.known_bone_names.insert(bone_id, name.into());
    }

    #[inline]
    fn resolve_entity_id(handle: EntityHandle) -> i32 {
        (handle.raw & 0x7FFF_FFFF) as i32
    }

    /// Snapshot all equipped meta-ped shop component hashes on `ped` via RDR2's verified
    /// `GET_NUM_COMPONENTS_IN_PED` + `GET_SHOP_PED_COMPONENT_AT_INDEX` natives.
    #[allow(unsafe_code)]
    fn snapshot_ped_shop_components(&self, ped: i32) -> Vec<u32> {
        if self.mode == LiveBackendMode::StubFallback || ped == 0 {
            return Vec::new();
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};
        let count = self
            .call_native_readonly(rdr2_natives::GET_NUM_COMPONENTS_IN_PED, &[arg_i32(ped)])
            .map(|r| r[0] as i32)
            .unwrap_or(0);
        if count <= 0 || count > 128 {
            return Vec::new();
        }
        let mut hashes = Vec::with_capacity(count as usize);
        for idx in 0..count {
            let mut out_flag = [0u64; 16];
            let mut out_slot = [0u64; 16];
            // Retail RDR2 `0x77BA37622E22023B` returns the shop component hash directly in `eax`
            // (`r[0] as u32`), while `arg3` receives a boolean flag and `arg4` receives slot metadata.
            let comp_hash = self
                .call_native_readonly(
                    rdr2_natives::GET_SHOP_PED_COMPONENT_AT_INDEX,
                    &[
                        arg_i32(ped),
                        arg_i32(idx),
                        arg_bool(false),
                        out_flag.as_mut_ptr() as u64,
                        out_slot.as_mut_ptr() as u64,
                    ],
                )
                .map(|r| r[0] as u32)
                .unwrap_or(0);
            if comp_hash != 0 && !hashes.contains(&comp_hash) {
                hashes.push(comp_hash);
            }
        }
        hashes
    }

    /// Re-apply a previously snapshotted list of meta-ped shop component hashes onto `ped` and
    /// flush the visual variation rebuild cleanly.
    fn restore_ped_shop_components(&mut self, ped: i32, components: &[u32]) -> bool {
        if self.mode == LiveBackendMode::StubFallback || ped == 0 || components.is_empty() {
            return false;
        }
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_bool, arg_i32};
        let exists = self
            .call_native_readonly(rdr2_natives::DOES_ENTITY_EXIST, &[arg_i32(ped)])
            .is_some_and(|r| (r[0] & 1) != 0);
        if !exists {
            return false;
        }
        for &comp_hash in components {
            let _ = self.call_native_readonly(
                rdr2_natives::APPLY_SHOP_ITEM_TO_PED,
                &[
                    arg_i32(ped),
                    u64::from(comp_hash),
                    arg_bool(true),
                    arg_bool(false),
                    arg_bool(true),
                ],
            );
        }
        let ok = self
            .call_native_readonly(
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
            .is_some();
        self.record_native_trace(
            "RESTORE_PED_COMPONENTS",
            format!("ped={ped} restored={} ok={ok}", components.len()),
            ok,
        );
        ok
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

    #[allow(unsafe_code)]
    fn call_native_readonly(&self, canonical_hash: u64, args: &[u64]) -> Option<[u64; 3]> {
        match self.mode {
            LiveBackendMode::StubFallback => None,
            LiveBackendMode::ScriptHookRdr2 => {
                let sh = self.scripthook.as_ref()?;
                let hash = self.translate_hash(canonical_hash);
                // SAFETY: Caller (`Rage9Bridge`) enforces execution strictly on the RAGE script fiber,
                // and `invoke_raw_slots` executes inside `crate::seh::try_seh`.
                unsafe { sh.invoke_raw_slots(hash, args) }.ok()
            }
            LiveBackendMode::DirectRage => {
                let mut ctx = ScrNativeCallContext::new();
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

    fn push_cstr_ptr(&mut self, s: &str) -> u64 {
        self.string_arena.push_cstr(s) as usize as u64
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

        let mut target: i32 = 0;
        let out_ptr = (&mut target as *mut i32) as usize as u64;
        let mut found = self
            .call_native_readonly(
                rdr2_natives::GET_PLAYER_INTERACTION_TARGET_ENTITY,
                &[arg_i32(player_id), out_ptr, arg_bool(true), arg_bool(true)],
            )
            .is_some_and(|r| (r[0] & 1) != 0)
            && target > 0;

        if !found {
            target = 0;
            let out_ptr2 = (&mut target as *mut i32) as usize as u64;
            found = self
                .call_native_readonly(
                    rdr2_natives::GET_PLAYER_TARGET_ENTITY,
                    &[arg_i32(player_id), out_ptr2],
                )
                .is_some_and(|r| (r[0] & 1) != 0)
                && target > 0;
        }
        if !found || target == player_ped {
            return 0;
        }
        let is_ped = self
            .call_native_readonly(rdr2_natives::IS_ENTITY_A_PED, &[arg_i32(target)])
            .is_some_and(|r| (r[0] & 1) != 0);
        if is_ped { target } else { 0 }
    }

    #[allow(unsafe_code)]
    fn query_live_peds_and_vehicles(&self, player_ped: i32) -> (Vec<i32>, Vec<i32>, i32) {
        let mut peds = match (&self.mode, &self.scripthook) {
            (LiveBackendMode::ScriptHookRdr2, Some(sh)) => {
                // SAFETY: Executed on active RAGE script fiber with SEH inside `world_get_all_peds`.
                unsafe { sh.world_get_all_peds(128) }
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

impl Rage9NativeOps for Win32Rage9Ops {
    fn capabilities(&self) -> BridgeCapabilities {
        self.inner.capabilities()
    }

    fn is_entity_valid(&self, handle: EntityHandle) -> bool {
        if self.mode == LiveBackendMode::StubFallback {
            return self.inner.is_entity_valid(handle);
        }
        let ent = Self::resolve_entity_id(handle);
        if ent == 0 {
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
        for hash in [
            crate::rdr2_natives::NETWORK_IS_SESSION_STARTED,
            crate::rdr2_natives::NETWORK_IS_IN_SESSION,
            crate::rdr2_natives::NETWORK_IS_GAME_IN_PROGRESS,
        ] {
            if self
                .call_native_readonly(hash, &[])
                .is_some_and(|r| (r[0] & 0xFFFF_FFFF) != 0)
            {
                return true;
            }
        }
        false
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
                self.record_native_trace(
                    "CALL_NATIVE",
                    format!("{name}(argc={}) -> i32={ret_i32} f32={ret_f32:.3} raw=0x{:x}", raw_args.len(), ret[0]),
                    true,
                );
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
        let cap = if limit == 0 { 64 } else { limit.min(128) };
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
        out.cached_foot_floor_z = self
            .live_skeleton_cache
            .get(&entity_id)
            .filter(|c| c.self_collision.foot_floor_clamp_enabled)
            .map(|c| c.self_collision.foot_floor_z);
        if let Some(active) = self
            .pending_skeleton_actors
            .iter()
            .find(|e| Self::resolve_entity_id(e.actor) == entity_id)
        {
            for layer in &active.resolved_layers {
                for w in &layer.writes {
                    if !out.active_layer_bone_indices.contains(&w.bone_index) {
                        out.active_layer_bone_indices.push(w.bone_index);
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
        out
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

        // Clear skeleton overrides cleanly if the previous tick emitted zero overrides
        // (e.g., player toggled off a custom `.bclip` emote), then reset per-tick scratch.
        self.skeleton_tick = tick;
        if !self.skeleton_overrides_written_this_tick && self.skeleton_queue.has_active_overrides()
        {
            self.skeleton_queue.clear(tick);
            set_cr_skeleton_has_active_overrides(false);
        }
        self.pending_skeleton_actors.clear();
        self.skeleton_overrides_written_this_tick = false;

        out.clear_in_place();
        out.tick = tick;
        self.last_trace_tick = tick;
        self.string_arena.reset();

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

        // Drain any queued animations once their streamed anim dict finishes loading.
        if !self.pending_anim_plays.is_empty() {
            let pending = core::mem::take(&mut self.pending_anim_plays);
            for mut item in pending {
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
                    self.pending_anim_plays.push(item);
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
            }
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
            out.player_handle = EntityHandle::new(player_ped as u32, 1);
        }

        let (peds, vehicles, focused_ped) = self.query_live_peds_and_vehicles(player_ped);
        if focused_ped != 0 {
            out.lock_on_target = Some(EntityHandle::new(focused_ped as u32, 1));
        }
        let default_skel = SkeletonMetrics::preset_average();

        for ped_id in peds.into_iter().take(64) {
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
            let model_hash = self
                .call_native_readonly(rdr2_natives::GET_ENTITY_MODEL, &[ped_arg])
                .map(|r| r[0] & 0xFFFF_FFFF)
                .unwrap_or(0);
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

            let ground_pos = rage_entity_coords_to_ground_root(rage_coords, 0.9);
            let yaw_rad = rage_heading_deg_to_backlot_rad(heading_deg);
            let root = TransformPod::from_glam(
                glam::Vec3::from_array(ground_pos),
                glam::Quat::from_rotation_z(yaw_rad),
            );
            // Sample live `crSkeleton` world bones (< 2 us/ped) for the player, focused ped, and
            // up to 10 nearby NPCs so runtime IK, anti-clipping, and paired alignment see live poses.
            let live_bones = if (ped_id == player_ped
                || ped_id == focused_ped
                || out.actors.len() < 12)
                && self.handle_to_entity_va != 0
            {
                self.resolve_or_refresh_cached_skeleton(ped_id)
                    .and_then(|cached| {
                        sample_live_world_bones_fast(
                            self.handle_to_entity_va,
                            ped_id,
                            &self.skeleton_layout,
                            &cached.canonical_bone_indices,
                        )
                    })
            } else {
                None
            };
            let (bones, skel_metrics) = if let Some(lb) = live_bones {
                let metrics = SkeletonMetrics::from_live_world_bones(root, &lb);
                (lb, metrics)
            } else {
                (default_biped_bones(root, default_skel), default_skel)
            };
            let start = out.bones.len() as u32;
            let len = bones.len() as u16;
            out.bones.extend(bones);

            out.actors.push(ActorSnapshot {
                handle: EntityHandle::new(ped_id as u32, 1),
                actor_seed: ped_id as u64,
                archetype_hash: model_hash,
                root,
                velocity,
                ground_normal: [0.0, 0.0, 1.0],
                skeleton: skel_metrics,
                bone_slice: (start, len),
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
    }

    fn request_anim_dict(&mut self, dict: AnimDictHash) {
        let prev = self.anim_dict_refcounts.get(&dict).copied().unwrap_or(0);
        self.anim_dict_refcounts.insert(dict, prev.saturating_add(1));
        let known_name = self.anim_dicts_by_hash.get(&dict).cloned();
        let _ = self.stream_ledger.request(
            StreamResourceKind::AnimDict,
            dict,
            known_name.as_deref(),
            0,
        );
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.request_anim_dict(dict);
            return;
        }
        if prev == 0 {
            if let Some(name) = known_name {
                if let Some(live_name) = Self::resolve_live_anim_dict(&name) {
                    let live_owned = live_name.to_string();
                    let ptr = self.push_cstr_ptr(&live_owned);
                    let ok = self
                        .call_native_readonly(crate::rdr2_natives::REQUEST_ANIM_DICT, &[ptr])
                        .is_some();
                    self.record_native_trace(
                        "REQUEST_ANIM_DICT",
                        format!("req=`{name}` live=`{live_owned}` ok={ok}"),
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
        let should_unload = match self.anim_dict_refcounts.get_mut(&dict) {
            Some(refs) => {
                *refs = refs.saturating_sub(1);
                if *refs == 0 {
                    self.anim_dict_refcounts.remove(&dict);
                    true
                } else {
                    false
                }
            }
            None => true,
        };
        let _ = self.stream_ledger.release(StreamResourceKind::AnimDict, dict);
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.release_anim_dict(dict);
            return;
        }
        if should_unload {
            if let Some(name) = self.anim_dicts_by_hash.get(&dict).cloned() {
                if let Some(live_name) = Self::resolve_live_anim_dict(&name) {
                    let ptr = self.push_cstr_ptr(live_name);
                    let _ =
                        self.call_native_readonly(crate::rdr2_natives::REMOVE_ANIM_DICT, &[ptr]);
                }
            } else {
                self.inner.release_anim_dict(dict);
            }
        }
    }

    fn alloc_outfit_snapshot(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
    ) -> Option<OutfitPoolHandle> {
        let handle = self.inner.alloc_outfit_snapshot(actor, scene)?;
        if self.mode != LiveBackendMode::StubFallback {
            let ped = Self::resolve_entity_id(actor);
            let saved = self.snapshot_ped_shop_components(ped);
            if !saved.is_empty() {
                self.live_outfit_snapshots.insert(handle.0, (ped, saved));
            }
        }
        Some(handle)
    }

    fn restore_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool {
        if let Some((ped, saved)) = self.live_outfit_snapshots.remove(&handle.0) {
            let _ = self.restore_ped_shop_components(ped, &saved);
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
            let _ = self.call_native_readonly(
                crate::rdr2_natives::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                &[
                    crate::scripthook_rdr2::arg_i32(ped),
                    crate::scripthook_rdr2::arg_bool(locked),
                ],
            );
        }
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
            use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32};
            let _ = self.call_native_readonly(
                crate::rdr2_natives::TASK_GO_TO_COORD_ANY_MEANS,
                &[
                    arg_i32(ped),
                    arg_f32(target_world[0]),
                    arg_f32(target_world[1]),
                    arg_f32(target_world[2]),
                    arg_f32(speed_mps.max(0.5)),
                    0,
                    arg_bool(false),
                    arg_i32(786_603),
                    arg_f32(stop_radius_m.max(0.0)),
                ],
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
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.stop_layered_clip(actor, bone_mask, blend_out_sec);
            return;
        }
        let ped = Self::resolve_entity_id(actor);
        if ped != 0 {
            self.pending_anim_plays.retain(|p| p.ped != ped);
            let before_len = self.pending_skeleton_actors.len();
            self.pending_skeleton_actors.retain(|e| e.actor != actor);
            if self.pending_skeleton_actors.len() != before_len
                || (bone_mask == 0 && self.skeleton_queue.has_active_overrides())
            {
                self.skeleton_tick = self.skeleton_tick.saturating_add(1);
                let tick = self.skeleton_tick;
                if self.pending_skeleton_actors.is_empty() {
                    self.skeleton_queue.clear(tick);
                    set_cr_skeleton_has_active_overrides(false);
                } else {
                    let _ = self.skeleton_queue.publish_tick(tick, |dst| {
                        dst.extend(self.pending_skeleton_actors.iter().cloned());
                    });
                }
            }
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
            if !stopped_any_task && bone_mask == 0 {
                let _ = self.call_native_readonly(
                    crate::rdr2_natives::CLEAR_PED_TASKS,
                    &[
                        crate::scripthook_rdr2::arg_i32(ped),
                        crate::scripthook_rdr2::arg_bool(false),
                        crate::scripthook_rdr2::arg_bool(false),
                    ],
                );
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
    ) {
        self.inner
            .set_two_bone_ik_pin(actor, limb, target_world, pole_world, weight);
    }

    fn set_six_dof_effector(&mut self, params: SixDofEffectorParams) {
        self.inner.set_six_dof_effector(params);
    }

    fn set_pelvis_offset(&mut self, actor: EntityHandle, delta_world: [f32; 3], weight: f32) {
        self.inner.set_pelvis_offset(actor, delta_world, weight);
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
    ) {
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
        if overrides.is_empty() || !weight.is_finite() || weight <= 0.0 {
            self.pending_skeleton_actors.retain(|e| e.actor != actor);
            self.skeleton_tick = self.skeleton_tick.saturating_add(1);
            let tick = self.skeleton_tick;
            if self.pending_skeleton_actors.is_empty() {
                self.skeleton_queue.clear(tick);
                set_cr_skeleton_has_active_overrides(false);
            } else {
                let _ = self.skeleton_queue.publish_tick(tick, |dst| {
                    dst.extend(self.pending_skeleton_actors.iter().cloned());
                });
            }
            return;
        }

        // Pre-resolve live `crSkeleton*`, composite bone indices, and rest-pose orientations on
        // the script fiber so worker-thread `crSkeleton::Update` performs zero allocations/lookups.
        // Note: We do NOT strip Arthur's equipment components automatically here (re-applying all
        // 22 components out of draw order disturbs undershirt/jacket layering); native gear
        // animation is tracked in Epic #13 (Pre-Expression `crFrame` Injection).
        let ped = Self::resolve_entity_id(actor);
        let cached_skel = if self.mode != LiveBackendMode::StubFallback && ped != 0 {
            self.resolve_or_refresh_cached_skeleton(ped)
        } else {
            None
        };

        let mut root_additive_writes = Vec::new();
        let mut pre_skin_writes = Vec::new();
        let mut post_facial_writes = Vec::new();
        if let Some(ref skel) = cached_skel {
            for ov in overrides {
                let eng_id = self.bone_map.to_engine(CanonicalBoneId(ov.bone_id)).0;
                // Dynamic discovery: try mapped engine bone ID first, then raw ID for custom `.yft`
                // extra bones (tails, wings, custom props, NSFW bones).
                let live_bone = skel
                    .bones_by_engine_id
                    .get(&eng_id)
                    .or_else(|| skel.bones_by_engine_id.get(&ov.bone_id));
                let Some(live_bone) = live_bone else {
                    continue;
                };
                let bone_name = self
                    .known_bone_names
                    .get(&ov.bone_id)
                    .map(String::as_str)
                    .or_else(|| bone_id_to_name(ov.bone_id));

                // Convert canonical absolute standing pelvis translation (~0.95m) into a rest-pose
                // delta when overriding SKEL_Pelvis, preserving live ped height cleanly.
                let adjusted_translation = ov.local_translation.map(|t| {
                    if !additive
                        && ov.bone_id == backlot_bridge::bones::SKEL_PELVIS
                        && t[2].is_finite()
                        && t[2] > 0.4
                        && t[2] < 1.5
                    {
                        [t[0], t[1], t[2] - 0.95]
                    } else {
                        t
                    }
                });

                // Route `SKEL_Pelvis` translation onto `SKEL_ROOT` (translation-only, NEVER
                // touching `SKEL_ROOT` rotation!) so all 1,050 bones move together.
                let route_pelvis_trans_to_root = ov.bone_id == backlot_bridge::bones::SKEL_PELVIS
                    && adjusted_translation.is_some()
                    && skel.root_bone.is_some();

                // For upright standing clips (`pelvis_delta < 60°`, `|w| > cos(30°) ≈ 0.866`),
                // apply `SKEL_Pelvis` and sibling `SKEL_Spine_Root` rotation additively onto the
                // live gameplay upright pose so RAGE's `m_DefaultRotation` axis convention can
                // never trigger a 180° upside-down slerp flip or 90° yaw snap during `blend_in`.
                let upright_pelvis_additive = ov.bone_id == backlot_bridge::bones::SKEL_PELVIS
                    && ov.local_rotation.is_none_or(|q| q[3].abs() > 0.866);

                let entry = ResolvedBoneWrite {
                    bone_index: live_bone.bone_index,
                    engine_bone_id: live_bone.engine_bone_id,
                    local_rotation: ov.local_rotation,
                    local_translation: if route_pelvis_trans_to_root {
                        None
                    } else {
                        adjusted_translation
                    },
                    local_scale: None,
                    rest_local_rot: live_bone.default_rot,
                    rest_local_pos: live_bone.default_pos,
                    parent_rest_obj_rot: live_bone.parent_rest_obj_rot,
                    weight: ov.weight,
                    apply_translation: !route_pelvis_trans_to_root
                        && adjusted_translation.is_some(),
                };
                if upright_pelvis_additive {
                    root_additive_writes.push(entry);
                } else if bone_name.is_some_and(is_post_facial_or_helper_bone) {
                    post_facial_writes.push(entry);
                } else {
                    pre_skin_writes.push(entry);
                }

                if route_pelvis_trans_to_root {
                    if let Some(rb) = skel.root_bone {
                        // Always apply `SKEL_ROOT` translation as ADDITIVE onto the live RAGE
                        // `anim_local_pos` so we NEVER wipe out RDR2's live ground-seating offset
                        // (overwriting `SKEL_ROOT` with `rest_local_pos` lifts peds ~10 cm off the
                        // ground and shocks cloth/foot-IK on frame 1!).
                        root_additive_writes.push(ResolvedBoneWrite {
                            bone_index: rb.bone_index,
                            engine_bone_id: rb.engine_bone_id,
                            local_rotation: None,
                            local_translation: adjusted_translation,
                            local_scale: None,
                            rest_local_rot: rb.default_rot,
                            rest_local_pos: rb.default_pos,
                            parent_rest_obj_rot: rb.parent_rest_obj_rot,
                            weight: ov.weight,
                            apply_translation: true,
                        });
                    }
                }

                // RAGE 8 split-pelvis bridge: when `SKEL_Spine_Root` is a sibling of `SKEL_Pelvis`
                // under `SKEL_ROOT`, propagate `SKEL_Pelvis`'s rotation onto `SKEL_Spine_Root` so
                // upper torso and waist stay aligned.
                if ov.bone_id == backlot_bridge::bones::SKEL_PELVIS {
                    if let Some(sr) = skel.spine_root_bone {
                        let already_driven = overrides
                            .iter()
                            .any(|o| o.bone_id == sr.engine_bone_id);
                        if !already_driven {
                            let sr_write = ResolvedBoneWrite {
                                bone_index: sr.bone_index,
                                engine_bone_id: sr.engine_bone_id,
                                local_rotation: ov.local_rotation,
                                local_translation: None,
                                local_scale: None,
                                rest_local_rot: sr.default_rot,
                                rest_local_pos: sr.default_pos,
                                parent_rest_obj_rot: sr.parent_rest_obj_rot,
                                weight: ov.weight,
                                apply_translation: false,
                            };
                            if upright_pelvis_additive {
                                root_additive_writes.push(sr_write);
                            } else {
                                pre_skin_writes.push(sr_write);
                            }
                        }
                    }
                }
            }
        }

        let mode = if additive {
            PoseLayerMode::Additive
        } else {
            PoseLayerMode::Override
        };
        let layer_id = clip_hash ^ bone_mask;
        let priority = if additive { 20 } else { 10 };

        let target_entry = if let Some(existing) = self
            .pending_skeleton_actors
            .iter_mut()
            .find(|e| e.actor == actor)
        {
            existing
        } else {
            self.pending_skeleton_actors.push(CrActorSkeletonOverride {
                actor,
                cr_skeleton_ptr: cached_skel.as_ref().map_or(0, |s| s.cr_skeleton_ptr),
                expected_bone_count: cached_skel.as_ref().map_or(0, |s| s.total_bones as u16),
                skel_scale: cached_skel.as_ref().map_or(1.0, |s| s.skel_scale),
                batch: CrSkeletonWriteBatch::new(),
                resolved_layers: Vec::new(),
                self_collision: cached_skel
                    .as_ref()
                    .map_or_else(SelfCollisionArmIndices::default, |s| s.self_collision),
            });
            self.pending_skeleton_actors.last_mut().expect("just pushed")
        };

        if let Some(ref skel) = cached_skel {
            target_entry.cr_skeleton_ptr = skel.cr_skeleton_ptr;
            target_entry.expected_bone_count = skel.total_bones as u16;
            target_entry.skel_scale = skel.skel_scale;
            let prev_w = target_entry.self_collision.blend_weight;
            target_entry.self_collision = skel.self_collision;
            target_entry.self_collision.blend_weight = prev_w.max(weight.clamp(0.0, 1.0));
        }
        for ov in overrides {
            let mat = CrBoneMatrix3x4::from_transform_pod(TransformPod {
                position: ov.local_translation.unwrap_or([0.0, 0.0, 0.0]),
                rotation: ov.local_rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
            });
            let bone_name = self
                .known_bone_names
                .get(&ov.bone_id)
                .map(String::as_str)
                .or_else(|| bone_id_to_name(ov.bone_id));
            target_entry.batch.push(ov.bone_id, bone_name, mat);
        }
        if !root_additive_writes.is_empty() {
            target_entry.resolved_layers.push(ResolvedPoseLayer {
                layer_id: layer_id ^ 0x524F_4F54_u64,
                priority: 5,
                mode: PoseLayerMode::Additive,
                retarget: PoseRetargetMode::CanonicalDelta,
                pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                weight,
                writes: root_additive_writes,
            });
        }
        if !pre_skin_writes.is_empty() {
            target_entry.resolved_layers.push(ResolvedPoseLayer {
                layer_id,
                priority,
                mode,
                retarget: PoseRetargetMode::CanonicalDelta,
                pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                weight,
                writes: pre_skin_writes,
            });
        }
        if !post_facial_writes.is_empty() {
            target_entry.resolved_layers.push(ResolvedPoseLayer {
                layer_id,
                priority,
                mode,
                retarget: PoseRetargetMode::CanonicalDelta,
                pass: CrSkeletonPassOrder::PostFacialAndHelper,
                weight,
                writes: post_facial_writes,
            });
        }
        target_entry
            .resolved_layers
            .sort_by_key(|layer| layer.priority);

        self.skeleton_overrides_written_this_tick = true;
        self.skeleton_tick = self.skeleton_tick.saturating_add(1);
        let tick = self.skeleton_tick;
        let has_any = !self.pending_skeleton_actors.is_empty();
        let _ = self.skeleton_queue.publish_tick(tick, |dst| {
            dst.extend(self.pending_skeleton_actors.iter().cloned());
        });
        set_cr_skeleton_has_active_overrides(has_any);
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
    }

    fn detach_prop(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
    ) {
        self.inner.detach_prop(actor, scene, prop_model_hash);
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
    ) {
        self.inner
            .set_garment_state(actor, slot, state, drawable, texture, thickness_mm);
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
            let tf = TransformPod { position, rotation };
            let (yaw_z, _, _) = tf.rotation_quat().to_euler(glam::EulerRot::ZXY);
            let heading_deg = backlot_heading_rad_to_rage_deg(yaw_z);
            let rage_pos = ground_root_to_rage_entity_coords(position, 0.9);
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
        use crate::rdr2_natives;
        use crate::scripthook_rdr2::{arg_f32, arg_i32};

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

        let sh_handle = self
            .call_native_readonly(
                rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
                &[
                    arg_f32(origin[0]),
                    arg_f32(origin[1]),
                    arg_f32(origin[2]),
                    arg_f32(end[0]),
                    arg_f32(end[1]),
                    arg_f32(end[2]),
                    arg_i32(-1),
                    arg_i32(ignore_ent),
                    arg_i32(7),
                ],
            )
            .map(|r| r[0] as i32)
            .unwrap_or(0);
        if sh_handle == 0 {
            return None;
        }

        let mut hit: i32 = 0;
        let mut end_coords = ScrVector3::default();
        let mut surface_normal = ScrVector3::default();
        let mut entity_hit: i32 = 0;
        let ok = self
            .call_native_readonly(
                rdr2_natives::GET_SHAPE_TEST_RESULT,
                &[
                    arg_i32(sh_handle),
                    (&raw mut hit) as usize as u64,
                    (&raw mut end_coords) as usize as u64,
                    (&raw mut surface_normal) as usize as u64,
                    (&raw mut entity_hit) as usize as u64,
                ],
            )
            .is_some();
        if !ok || hit == 0 {
            return None;
        }
        let hit_pos = [end_coords.x, end_coords.y, end_coords.z];
        let dx = hit_pos[0] - origin[0];
        let dy = hit_pos[1] - origin[1];
        let dz = hit_pos[2] - origin[2];
        let hit_dist = (dx * dx + dy * dy + dz * dz).sqrt();
        Some(SurfaceHit {
            position: hit_pos,
            normal: [surface_normal.x, surface_normal.y, surface_normal.z],
            distance: hit_dist,
            hit_entity: (entity_hit != 0).then(|| EntityHandle::new(entity_hit as u32, 1)),
        })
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

    fn request_stream_asset(&mut self, kind: StreamResourceKind, hash: u64, name: Option<&str>) {
        if kind == StreamResourceKind::AnimDict {
            if let Some(n) = name {
                self.anim_dicts_by_hash.insert(hash, n.to_string());
            }
            self.request_anim_dict(hash);
            return;
        }
        let newly = self.stream_ledger.request(kind, hash, name, 0);
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.request_stream_asset(kind, hash, name);
            return;
        }
        if newly {
            match kind {
                StreamResourceKind::Model => {
                    let _ = self.call_native_readonly(
                        crate::rdr2_natives::REQUEST_MODEL,
                        &[hash, crate::scripthook_rdr2::arg_bool(false)],
                    );
                }
                StreamResourceKind::PtfxAsset => {
                    if let Some(n) = name.map(str::to_string).or_else(|| {
                        self.stream_ledger
                            .name(StreamResourceKind::PtfxAsset, hash)
                            .map(str::to_string)
                    }) {
                        let ptr = self.push_cstr_ptr(&n);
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
        let unloaded = self.stream_ledger.release_taking_name(kind, hash);
        if self.mode == LiveBackendMode::StubFallback {
            self.inner.release_stream_asset(kind, hash);
            return;
        }
        if let Some(name_opt) = unloaded {
            match kind {
                StreamResourceKind::Model => {
                    let _ = self.call_native_readonly(
                        crate::rdr2_natives::SET_MODEL_AS_NO_LONGER_NEEDED,
                        &[hash],
                    );
                }
                StreamResourceKind::PtfxAsset => {
                    if let Some(n) = name_opt {
                        let ptr = self.push_cstr_ptr(&n);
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
        let mut ent = Self::resolve_entity_id(entity);
        if ent != 0 {
            let ptr = (&raw mut ent) as usize as u64;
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
            let _ = self.call_native_readonly(
                crate::rdr2_natives::CLEAR_PED_TASKS,
                &[
                    crate::scripthook_rdr2::arg_i32(ent),
                    crate::scripthook_rdr2::arg_bool(immediately),
                    crate::scripthook_rdr2::arg_bool(false),
                ],
            );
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
                    rdr2_natives::SET_CAM_ACTIVE,
                    &[arg_i32(cam), arg_bool(false)],
                );
                let _ = self.call_native_readonly(
                    rdr2_natives::DESTROY_CAM,
                    &[arg_i32(cam), arg_bool(false)],
                );
            }
            return;
        }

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
            let _ = self.call_native_readonly(rdr2_natives::SET_CAM_ACTIVE, &[c, arg_bool(true)]);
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

        let (container_key, field_key) = path
            .rsplit_once('.')
            .unwrap_or(("backlot_mcm", path));
        let container_handle = if let Some(&h) = self.databinding_containers.get(container_key) {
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
            }
            h
        };
        let key_ptr = self.push_cstr_ptr(field_key);
        let full_ptr = self.push_cstr_ptr(path);
        match op {
            "add_container" => {
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_CONTAINER,
                    &[container_handle, key_ptr],
                );
            }
            "add_string" => {
                let v_ptr = self.push_cstr_ptr(value_str);
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_STRING,
                    &[container_handle, key_ptr, v_ptr],
                );
            }
            "write_string" => {
                let v_ptr = self.push_cstr_ptr(value_str);
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_WRITE_DATA_STRING,
                    &[full_ptr, v_ptr],
                );
            }
            "add_bool" => {
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_BOOL,
                    &[container_handle, key_ptr, arg_bool(value_bool)],
                );
            }
            "write_bool" => {
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_WRITE_DATA_BOOL,
                    &[full_ptr, arg_bool(value_bool)],
                );
            }
            "add_int" => {
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_INT,
                    &[container_handle, key_ptr, arg_i32(value_i32)],
                );
            }
            "write_int" => {
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_WRITE_DATA_INT,
                    &[full_ptr, arg_i32(value_i32)],
                );
            }
            "add_hash" => {
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_DATA_HASH,
                    &[container_handle, key_ptr, arg_i32(value_i32)],
                );
            }
            "add_ui_item_list" => {
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_ADD_UI_ITEM_LIST,
                    &[container_handle, key_ptr],
                );
            }
            "insert_ui_item" => {
                let alias_ptr = self.push_cstr_ptr(value_str);
                let item_h = self.databinding_containers.get(field_key).copied().unwrap_or(0);
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_INSERT_UI_ITEM_TO_LIST_FROM_CONTEXT_STRING_ALIAS,
                    &[container_handle, arg_i32(value_i32), alias_ptr, item_h],
                );
            }
            "remove_entry" => {
                let _ = self.call_native_readonly(
                    rdr2_natives::DATABINDING_REMOVE_DATA_ENTRY,
                    &[container_handle],
                );
            }
            _ => {}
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
    outfit_pool: BTreeMap<(EntityHandle, SceneInstanceId), OutfitPoolHandle>,
    dict_states: BTreeMap<AnimDictHash, AnimDictStatus>,
    active_cameras: BTreeSet<SceneInstanceId>,
    cleared_camera_ticks: BTreeMap<SceneInstanceId, TickId>,
    pairwise_no_collision: BTreeSet<(EntityHandle, EntityHandle)>,
    interception_pipeline: EventInterceptionPipeline,
    inbound_events: Vec<InterceptedGameEvent>,
    vfs_interceptor: VfsDeviceInterceptor,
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
            pairwise_no_collision: BTreeSet::new(),
            interception_pipeline: EventInterceptionPipeline::default(),
            inbound_events: Vec::new(),
            vfs_interceptor: VfsDeviceInterceptor::new(),
        }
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
        self.outfit_pool.len()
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
        if !self.enforce_fiber_affinity() {
            return;
        }
        let pairs: Vec<(EntityHandle, EntityHandle)> =
            self.pairwise_no_collision.iter().copied().collect();
        for (a, b) in pairs {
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
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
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
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops
                    .set_two_bone_ik_pin(*actor, *limb, *target_world, *pole_world, *weight);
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
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.set_six_dof_effector(SixDofEffectorParams {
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
            }
            SceneCommand::SetPelvisOffset {
                actor,
                delta_world,
                weight,
            } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.set_pelvis_offset(*actor, *delta_world, *weight);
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
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.apply_bone_pose_overrides(
                    *actor,
                    *clip_hash,
                    *bone_mask,
                    *additive,
                    *weight,
                    overrides,
                );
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
        match cmd {
            SceneCommand::SnapshotActorAppearance { actor, scene } => {
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                let key = (*actor, *scene);
                if !self.outfit_pool.contains_key(&key) {
                    if let Some(pool_handle) = self.ops.alloc_outfit_snapshot(*actor, *scene) {
                        self.outfit_pool.insert(key, pool_handle);
                    }
                }
            }
            SceneCommand::RestoreActorAppearance { actor, scene } => {
                let pool_handle = self.outfit_pool.remove(&(*actor, *scene));
                if self.is_valid_entity(*actor) {
                    if let Some(pool_handle) = pool_handle {
                        let _ = self.ops.restore_outfit_snapshot(pool_handle);
                    }
                } else {
                    if let Some(pool_handle) = pool_handle {
                        let _ = self.ops.free_outfit_snapshot(pool_handle);
                    }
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
                if !self.is_valid_entity(*actor) {
                    *dropped += 1;
                    return;
                }
                self.ops.set_ambient_ai_lock(*actor, *locked);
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
                    *dropped += 1;
                    return;
                }
                self.ops.set_garment_state(
                    *actor,
                    *slot,
                    *state,
                    *drawable,
                    *texture,
                    *thickness_mm,
                );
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
        if let SceneCommand::Economy(EconomyCommand::AdjustCashCents { delta_cents }) = cmd {
            let _ = self.ops.adjust_cash_cents(*delta_cents);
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
                    self.ops
                        .set_freecam(*enabled, *position, *rotation_deg, *fov_deg);
                }
                CameraInputCommand::UpdateFreeCamPose {
                    position,
                    rotation_deg,
                    fov_deg,
                } => {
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

impl<O: Rage9NativeOps> GameBridge for Rage9Bridge<O> {
    fn capabilities(&self) -> BridgeCapabilities {
        self.ops.capabilities()
    }

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
        if !self.enforce_fiber_affinity() {
            out.clear_in_place();
            return;
        }
        self.ops.capture_snapshot(tick, out);
        self.known_generations.clear();
        for actor in &out.actors {
            self.known_generations
                .insert(actor.handle.raw, actor.handle.gen);
        }
        for vehicle in &out.vehicles {
            self.known_generations
                .insert(vehicle.handle.raw, vehicle.handle.gen);
        }
        for (&dict, status) in &mut self.dict_states {
            *status = self.ops.anim_dict_status(dict);
        }
    }

    fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32 {
        if !self.enforce_fiber_affinity() {
            return u32::try_from(cmds.len()).unwrap_or(u32::MAX);
        }

        let mut dropped = 0u32;

        for stamped in cmds {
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
        static ARGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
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
            match h {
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
        assert!((snap.actors[0].root.position[2] - 2.1).abs() < 1e-3);
        assert_eq!(ops.adjust_cash_cents(500), 12_500);

        ONLINE_MOCK.store(false, Ordering::SeqCst);
        assert!(!ops.is_online_session_active());
        ONLINE_MOCK.store(true, Ordering::SeqCst);
        assert!(ops.is_online_session_active());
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
        assert_eq!(
            CALL_LOG
                .lock()
                .unwrap()
                .iter()
                .filter(|(h, _)| *h == crate::rdr2_natives::REMOVE_ANIM_DICT)
                .count(),
            1
        );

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
}
