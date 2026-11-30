//! Isolated RAGE 8/9 FFI backend (strictly bound to the host RAGE script fiber).
//! All Windows-specific hooking lives behind `#[cfg(target_os = "windows")]`.

pub mod basis;
pub mod bone_map;
pub mod cr_skeleton;
pub mod detour;
pub mod dumpers;
pub mod intercept;
pub mod native_invoker;

pub use basis::{
    backlot_heading_rad_to_rage_deg, backlot_to_rage_transform, euler_xyz_deg_to_rage_yxz_deg,
    ground_root_to_rage_entity_coords, rage_entity_coords_to_ground_root,
    rage_heading_deg_to_backlot_rad, rage_to_backlot_transform, rage_yxz_deg_to_euler_xyz_deg,
};
pub use bone_map::{BoneIdMap, CanonicalBoneId, EngineBoneId, SkeletonBoneIndex};
pub use cr_skeleton::{
    derive_skeleton_metrics_from_cr_skeleton, is_post_facial_or_helper_bone,
    rebuild_object_matrices, reconcile_root_motion_with_entity_matrix,
    should_preserve_physics_bone, ClothColliderCapsule, CrBoneMatrix3x4, CrSkeletonHookContract,
    CrSkeletonPassOrder, CrSkeletonPoseView, CrSkeletonWriteBatch, EuphoriaHandoffPayload,
    RageMat34V,
};
pub use detour::{
    analyze_x64_prologue, build_abs_jmp_detour, encode_abs_jmp, DecodedInsn, DetourError,
    DetourPatch, X64_ABS_JMP_LEN,
};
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
pub use native_invoker::{
    NativeHandlerTable, NativeStringArena, SafeNativeHandler, ScrNativeCallContext, ScrVector3,
    ScriptFiberToken, DEFAULT_STRING_ARENA_CHUNK_BYTES, MAX_NATIVE_ARGS, MAX_NATIVE_RESULTS,
};

use std::{
    collections::{BTreeMap, BTreeSet},
    thread::ThreadId,
};

use backlot_bridge::{
    default_biped_bones, ActorSnapshot, ActorStateFlags, AnimClipHash, AnimDictHash,
    AnimDictStatus, BonePoseOverride, BridgeCapabilities, EntityHandle, GameBridge, InternedId,
    LimbSlot, SceneCommand, SceneInstanceId, SkeletonMetrics, SpatialClearance, StampedCommand,
    SurfaceHit, TickId, TransformPod, WearableFlags, WorldSnapshot,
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
];

/// Placeholder AoB signature table for the optional RDR2 (RAGE 8) testbed profile.
/// Every offset must pass `SignatureChain::resolve` (unique match) before any hook activates.
pub const RDR2_TESTBED_SIGNATURE_CHAINS: &[SignatureChain] = &[
    SignatureChain {
        symbol: "rdr2_script_fiber_tick",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_native_registration_table",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rdr2_cr_skeleton_update",
        patterns: &[],
    },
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
];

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
}

impl StubNativeOps {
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
            && self
                .actors
                .get(&handle.raw)
                .is_some_and(|a| a.handle.gen == handle.gen)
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
}

/// Windows RAGE 9 native ops adapter; delegates safely to `StubNativeOps` until launch-day
/// PC offsets pass `SignatureChain::resolve`.
#[cfg(target_os = "windows")]
#[derive(Debug, Default)]
pub struct Win32Rage9Ops {
    inner: StubNativeOps,
}

#[cfg(target_os = "windows")]
impl Rage9NativeOps for Win32Rage9Ops {
    fn capabilities(&self) -> BridgeCapabilities {
        self.inner.capabilities()
    }

    fn is_entity_valid(&self, handle: EntityHandle) -> bool {
        self.inner.is_entity_valid(handle)
    }

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
        self.inner.capture_snapshot(tick, out);
    }

    fn request_anim_dict(&mut self, dict: AnimDictHash) {
        self.inner.request_anim_dict(dict);
    }

    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
        self.inner.anim_dict_status(dict)
    }

    fn release_anim_dict(&mut self, dict: AnimDictHash) {
        self.inner.release_anim_dict(dict);
    }

    fn alloc_outfit_snapshot(
        &mut self,
        actor: EntityHandle,
        scene: SceneInstanceId,
    ) -> Option<OutfitPoolHandle> {
        self.inner.alloc_outfit_snapshot(actor, scene)
    }

    fn restore_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool {
        self.inner.restore_outfit_snapshot(handle)
    }

    fn free_outfit_snapshot(&mut self, handle: OutfitPoolHandle) -> bool {
        self.inner.free_outfit_snapshot(handle)
    }

    fn set_pairwise_no_collision(&mut self, a: EntityHandle, b: EntityHandle, suppress: bool) {
        self.inner.set_pairwise_no_collision(a, b, suppress);
    }

    fn set_ambient_ai_lock(&mut self, actor: EntityHandle, locked: bool) {
        self.inner.set_ambient_ai_lock(actor, locked);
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
        self.inner
            .navigate_to_anchor(actor, target_world, heading_rad, stop_radius_m, speed_mps);
    }

    fn cancel_navigation(&mut self, actor: EntityHandle) {
        self.inner.cancel_navigation(actor);
    }

    fn play_layered_clip(&mut self, params: LayeredClipParams) {
        self.inner.play_layered_clip(params);
    }

    fn stop_layered_clip(&mut self, actor: EntityHandle, bone_mask: InternedId, blend_out_sec: f32) {
        self.inner.stop_layered_clip(actor, bone_mask, blend_out_sec);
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
        self.inner.set_gaze_target(actor, target_world, weight);
    }

    fn set_facial_expression(
        &mut self,
        actor: EntityHandle,
        expression: InternedId,
        weight: f32,
    ) {
        self.inner
            .set_facial_expression(actor, expression, weight);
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
        self.inner.apply_bone_pose_overrides(
            actor,
            clip_hash,
            bone_mask,
            additive,
            weight,
            overrides,
        );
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
        self.inner.set_cinematic_camera(params);
    }

    fn clear_cinematic_camera(&mut self, scene: SceneInstanceId, blend_out_sec: f32) {
        self.inner.clear_cinematic_camera(scene, blend_out_sec);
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
        self.inner
            .set_actor_root_transform(actor, position, rotation, no_offset);
    }

    fn suppress_game_controls(&mut self, all: bool, action_hashes: &[u32]) {
        self.inner.suppress_game_controls(all, action_hashes);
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
    }

    fn remove_native_prompt(&mut self, prompt_id: u64) {
        self.inner.remove_native_prompt(prompt_id);
    }

    fn raycast_surface(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        ignore: &[EntityHandle],
    ) -> Option<SurfaceHit> {
        self.inner.raycast_surface(origin, dir, max_dist, ignore)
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
        }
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

    fn execute_commands(&mut self, _tick: TickId, cmds: &[StampedCommand]) -> u32 {
        if !self.enforce_fiber_affinity() {
            return u32::try_from(cmds.len()).unwrap_or(u32::MAX);
        }

        let mut dropped = 0u32;

        for stamped in cmds {
            match &stamped.command {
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
                SceneCommand::SnapshotActorAppearance { actor, scene } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                    }
                }
                SceneCommand::SetPairwiseNoCollision { a, b, suppress } => {
                    let pair = Self::canonical_pair(*a, *b);
                    if !*suppress {
                        self.pairwise_no_collision.remove(&pair);
                    }
                    if !self.is_valid_entity(*a) || !self.is_valid_entity(*b) {
                        dropped += 1;
                        continue;
                    }
                    if *suppress {
                        self.pairwise_no_collision.insert(pair);
                    }
                    self.ops.set_pairwise_no_collision(*a, *b, *suppress);
                }
                SceneCommand::SetAmbientAiLock { actor, locked } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
                    }
                    self.ops.set_ambient_ai_lock(*actor, *locked);
                }
                SceneCommand::ReserveAnchor { anchor_id, scene } => {
                    if !self.ops.reserve_anchor(*anchor_id, *scene) {
                        dropped += 1;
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
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
                    }
                    self.ops.cancel_navigation(*actor);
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
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
                    }
                    self.ops
                        .stop_layered_clip(*actor, *bone_mask, *blend_out_sec);
                }
                SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world,
                    pole_world,
                    weight,
                } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
                    }
                    self.ops.set_gaze_target(*actor, *target_world, *weight);
                }
                SceneCommand::SetFacialExpression {
                    actor,
                    expression,
                    weight,
                } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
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
                SceneCommand::AttachProp {
                    actor,
                    scene,
                    prop_model_hash,
                    bone_id,
                    offset_local,
                    rotation_local_euler_deg,
                } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
                    }
                    self.ops.detach_prop(*actor, *scene, *prop_model_hash);
                }
                SceneCommand::TriggerNativeWitnessAlert {
                    witness,
                    subject,
                    tag,
                } => {
                    if !self.is_valid_entity(*witness) || !self.is_valid_entity(*subject) {
                        dropped += 1;
                        continue;
                    }
                    self.ops.trigger_witness_alert(*witness, *subject, *tag);
                }
                SceneCommand::TriggerAudioCue { actor, cue, volume } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
                    }
                    self.ops.trigger_audio_cue(*actor, *cue, *volume);
                }
                SceneCommand::SwapVariation {
                    actor,
                    slot,
                    drawable,
                    texture,
                } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
                    }
                    self.ops
                        .swap_variation(*actor, *slot, *drawable, *texture);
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
                        dropped += 1;
                        continue;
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
                    if !self.is_valid_entity(*target_actor) || !self.is_valid_entity(*source_actor)
                    {
                        dropped += 1;
                        continue;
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
                SceneCommand::SetEuphoriaVelocityHandoff {
                    actor,
                    stiffness,
                    bone_velocities,
                } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
                    }
                    self.ops
                        .set_euphoria_velocity_handoff(*actor, *stiffness, bone_velocities);
                }
                SceneCommand::SetWearableProp {
                    actor,
                    wearable,
                    equipped,
                    prop_hash,
                } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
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
                        dropped += 1;
                        continue;
                    }
                    self.ops
                        .set_bidirectional_pacify(*a, *b, *pacified, *clear_combat);
                }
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
                        .is_some_and(|&cleared_tick| stamped.issued_tick <= cleared_tick)
                    {
                        dropped += 1;
                        continue;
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
                        .and_modify(|prev| *prev = (*prev).max(stamped.issued_tick))
                        .or_insert(stamped.issued_tick);
                    self.ops.clear_cinematic_camera(*scene, *blend_out_sec);
                }
                SceneCommand::SetFirstPersonHeadVisibility {
                    actor,
                    visible,
                    near_clip_m,
                } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
                    }
                    self.ops
                        .set_first_person_head_visibility(*actor, *visible, *near_clip_m);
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
                        dropped += 1;
                        continue;
                    }
                    self.ops.inject_game_event(
                        *event_hash,
                        *source_actor,
                        *target_actor,
                        *world_pos,
                        *radius_m,
                    );
                }
                SceneCommand::SetActorRootTransform {
                    actor,
                    position,
                    rotation,
                    no_offset,
                } => {
                    if !self.is_valid_entity(*actor) {
                        dropped += 1;
                        continue;
                    }
                    self.ops
                        .set_actor_root_transform(*actor, *position, *rotation, *no_offset);
                }
                SceneCommand::SuppressGameControls { all, action_hashes } => {
                    self.ops.suppress_game_controls(*all, action_hashes);
                }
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
                        dropped += 1;
                        continue;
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

        assert_eq!(RDR2_TESTBED_SIGNATURE_CHAINS.len(), 9);
        assert_eq!(RAGE9_SIGNATURE_CHAINS.len(), 13);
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
}
