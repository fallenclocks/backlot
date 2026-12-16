use std::collections::{BTreeMap, BTreeSet};

use crate::{
    bones::{
        bone_id_to_name, default_biped_bones, solve_fk_world_bones_layered, BIPED_V1_PARENTS,
        PH_L_HAND, PH_R_HAND, SKEL_L_CALF, SKEL_L_FOOT, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_FOOT,
    },
    bridge::{
        AnimDictStatus, BenchStageAnchor, BridgeCapabilities, ExactOutfit, GameBridge,
        TestActorCommand, TestActorPreset, TestActorStatus,
    },
    calibration::{
        CalibratedBone, CalibratedPropSocket, CalibratedSubSkeleton, PropGeometry, RigCalibration,
        SemanticLandmark, RIG_CALIBRATION_SCHEMA_VERSION,
    },
    capability::{BridgeOp, Capability, CapabilitySet, OpOutcome, OpReport},
    command_queue::{SceneCommand, StampedCommand},
    commands::{
        AnimCommand, CameraInputCommand, CommandDomain, EconomyCommand, EntityCommand,
        EventsCommand, MenuUiCommand, NativeCommand, PedCommand, VehicleCommand, WorldFxCommand,
    },
    intercept::{
        EventInterceptionDecision, EventInterceptionPipeline, EventSource, InterceptedGameEvent,
    },
    streaming::{
        ResourceStreamLedger, StreamResourceKey, StreamResourceKind, StreamResourceStatus,
    },
    perception::{
        ActorTerrainPerception, ObstacleKind, PerceivedActorDimensions, PerceivedAffordance,
        TerrainContactSample, WorldObstacle, WorldPerceptionSnapshot,
    },
    trace::{TraceFrame, TraceRecorder},
    types::{
        joaat, ActorSnapshot, ActorStateFlags, AnatomyIdentityKey, AnchorSnapshot, AnimClipHash,
        AnimDictHash, BonePoseOverride, EntityHandle, GarmentActionKind, InternedId,
        PoliceBoloSnapshot, ProbeEntityKind, SceneInstanceId, SkeletonMetrics, SurfaceHit, TickId,
        TransformPod, VehicleSnapshot, WearableFlags, WitnessEvent, WorldProbeHit, WorldProbeMask,
        WorldProbeRequest, WorldProbeShape, WorldSnapshot,
    },
};

/// Active 6-DoF effector state recorded on a `MockActor` for test inspection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MockSixDofEffector {
    pub source_offset_local: [f32; 3],
    pub source_rot_local: [f32; 4],
    pub target_world: [f32; 3],
    pub target_rot: Option<[f32; 4]>,
    pub position_weight: f32,
    pub orientation_weight: f32,
    pub align_mode: u8,
}

#[derive(Debug, Clone)]
struct MockAppearanceSnapshot {
    wearables: WearableFlags,
    outfit_hash: u64,
    garment_states: BTreeMap<u8, (u8, i32, i32, f32)>,
    garment_actions: BTreeMap<u8, (u8, GarmentActionKind, f32)>,
}

/// Deterministic mock surface volume for `MockBridge` raycast and `probe_world_batch` tests
/// (e.g. stairs, uneven terrain steps, ramps, vehicles, or moving platforms).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MockProbeSurface {
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Optional explicit surface normal override; `[0.0, 0.0, 0.0]` uses the hit AABB face normal.
    pub normal: [f32; 3],
    pub entity: Option<EntityHandle>,
    pub entity_kind: ProbeEntityKind,
    pub entity_transform: Option<TransformPod>,
    pub material_hash: u32,
}

impl MockProbeSurface {
    /// Construct a static axis-aligned surface volume (floor step, stair tread, ledge, or wall).
    pub const fn flat_box(min: [f32; 3], max: [f32; 3]) -> Self {
        Self {
            min,
            max,
            normal: [0.0, 0.0, 0.0],
            entity: None,
            entity_kind: ProbeEntityKind::StaticWorld,
            entity_transform: None,
            material_hash: 0,
        }
    }
}

/// Axis-aligned world obstacle (wall, boulder, table, crate, pillar) registered on [`MockBridge`].
///
/// Obstacles are both probe-able geometry (`raycast_surface` / `probe_world_batch`) and are
/// reported verbatim in `WorldSnapshot::world_perception.obstacles` / `.affordances`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MockObstacle {
    pub entity: Option<EntityHandle>,
    pub kind: ObstacleKind,
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
}

impl MockObstacle {
    pub const fn new(kind: ObstacleKind, center: [f32; 3], half_extents: [f32; 3]) -> Self {
        Self {
            entity: None,
            kind,
            center,
            half_extents,
        }
    }

    pub const fn with_entity(mut self, entity: EntityHandle) -> Self {
        self.entity = Some(entity);
        self
    }

    fn probe_surface(&self) -> MockProbeSurface {
        let c = glam::Vec3::from_array(self.center);
        let h = glam::Vec3::from_array(self.half_extents).abs();
        MockProbeSurface {
            min: (c - h).to_array(),
            max: (c + h).to_array(),
            normal: [0.0, 0.0, 0.0],
            entity: self.entity,
            entity_kind: match self.kind {
                ObstacleKind::Vehicle => ProbeEntityKind::Vehicle,
                ObstacleKind::Ped => ProbeEntityKind::Ped,
                ObstacleKind::Prop | ObstacleKind::Furniture => ProbeEntityKind::Object,
                ObstacleKind::StaticWorld
                | ObstacleKind::Wall
                | ObstacleKind::Hazard
                | ObstacleKind::Unknown => ProbeEntityKind::StaticWorld,
            },
            entity_transform: self
                .entity
                .map(|_| TransformPod::from_glam(c, glam::Quat::IDENTITY)),
            material_hash: 0,
        }
    }
}

/// Maximum scene actors sampled by mock world perception (matches the RAGE 8 scanner).
const MOCK_PERCEPTION_MAX_ACTORS: usize = 4;
const MOCK_PERCEPTION_MAX_OBSTACLES: usize = 32;
const MOCK_PERCEPTION_MAX_AFFORDANCES: usize = 16;
const MOCK_PERCEPTION_NEARBY_M: f32 = 5.0;

pub type ClothCapsuleTuple = ([f32; 3], [f32; 3], f32);
pub type EuphoriaBoneVelocityTuple = (u16, [f32; 3], [f32; 3]);
pub type EuphoriaHandoffTuple = (f32, Vec<EuphoriaBoneVelocityTuple>);
pub type MockInjectedEventTuple = (u32, Option<EntityHandle>, Option<EntityHandle>, [f32; 3], f32);
pub type MockNativePromptTuple = (String, bool, bool, Option<EntityHandle>);
pub type MockPoseOverrideLayerMap = BTreeMap<InternedId, (bool, f32, Vec<BonePoseOverride>)>;

#[derive(Debug, Clone)]
struct MockActor {
    exact_outfit: Option<(u64, ExactOutfit)>,
    restore_failures: u8,
    snapshot: ActorSnapshot,
    bones: Vec<(u16, TransformPod)>,
    pre_ik_bones: Vec<(u16, TransformPod)>,
    six_dof_effectors: BTreeMap<u16, MockSixDofEffector>,
    garment_states: BTreeMap<u8, (u8, i32, i32, f32)>,
    garment_actions: BTreeMap<u8, (u8, GarmentActionKind, f32)>,
    cloth_reset_count: u64,
    ik_control: (bool, bool, bool),
    cloth_colliders: Option<Vec<ClothCapsuleTuple>>,
    euphoria_handoff: Option<EuphoriaHandoffTuple>,
    pose_override_layers: MockPoseOverrideLayerMap,
    pose_override_layer_clips: BTreeMap<InternedId, InternedId>,
    head_visibility: Option<(bool, f32)>,
}

#[derive(Debug, Clone, Copy)]
struct NavGoal {
    target_world: [f32; 3],
    stop_radius_m: f32,
    speed_mps: f32,
}

/// Recorded map blip registered on [`MockBridge`].
#[derive(Debug, Clone, PartialEq)]
pub struct MockBlip {
    pub blip_id: InternedId,
    pub position: [f32; 3],
    pub target_entity: Option<EntityHandle>,
    pub sprite: u32,
    pub color: u32,
    pub label: String,
}

/// Active AI package task recorded on [`MockBridge`].
#[derive(Debug, Clone, PartialEq)]
pub enum MockAiPackageTask {
    FollowEntity {
        target: EntityHandle,
        min_dist_m: f32,
        max_dist_m: f32,
    },
    GuardPosition {
        anchor_pos: [f32; 3],
        radius_m: f32,
        engage_hostiles: bool,
    },
    SandboxScenario {
        anchor_pos: [f32; 3],
        radius_m: f32,
        scenario_hash: u64,
    },
}

/// Deterministic headless `GameBridge` implementation for CI, macOS development,
/// IK proportion-delta stress testing, and streaming-budget leak verification.
#[derive(Debug)]
pub struct MockBridge {
    fixed_dt_sec: f32,
    next_raw_id: u32,
    actors: BTreeMap<u32, MockActor>,
    vehicles: BTreeMap<u32, VehicleSnapshot>,
    anchors: BTreeMap<u64, AnchorSnapshot>,
    player_handle: EntityHandle,
    test_actor: Option<(EntityHandle, u64, u64)>,
    test_actor_outfit: Option<i32>,
    bench_stage_anchor: Option<BenchStageAnchor>,
    game_clock_sec: f64,
    lethal_intercept_actors: BTreeMap<EntityHandle, f32>,
    pacified_pairs: BTreeSet<(EntityHandle, EntityHandle)>,
    /// Streaming dict ledger: dict -> (refcount, ticks_until_loaded)
    dict_streaming: BTreeMap<AnimDictHash, (u32, u8)>,
    streaming_delay_ticks: u8,
    /// Active appearance snapshots: (actor_handle, scene_id) -> captured state
    active_appearance_snapshots: BTreeMap<(EntityHandle, SceneInstanceId), MockAppearanceSnapshot>,
    /// Suppressed pairwise collisions (canonical sorted pair)
    suppressed_collisions: BTreeSet<(EntityHandle, EntityHandle)>,
    /// Actors with ambient AI locked
    ai_locked_actors: BTreeSet<EntityHandle>,
    /// Actors currently held under Epic #34 Layer-1 `SetKinematicSceneShell` (`Candidate B1`)
    kinematic_shell_actors: BTreeSet<EntityHandle>,
    /// Count of scenario extractions executed per actor (for deterministic staging tests)
    scenario_extractions: BTreeMap<EntityHandle, u32>,
    /// Active Stage 1 locomotion goals simulated deterministically per tick
    active_nav: BTreeMap<EntityHandle, NavGoal>,
    /// Active cinematic cameras keyed by scene instance
    active_cameras: BTreeSet<SceneInstanceId>,
    /// High-water clear tick per scene instance to guard against out-of-order stale camera sets
    cleared_camera_ticks: BTreeMap<SceneInstanceId, TickId>,
    /// Attached props keyed by `(actor_handle, scene_id, prop_model_hash)`
    active_props: BTreeSet<(EntityHandle, SceneInstanceId, InternedId)>,
    /// Total number of non-empty positive-weight pose override batches applied
    pose_override_apply_count: u64,
    /// Last applied pose overrides per actor
    last_pose_overrides: BTreeMap<EntityHandle, Vec<BonePoseOverride>>,
    ground_z: f32,
    ground_normal: [f32; 3],
    ground_material_hash: u32,
    probe_surfaces: Vec<MockProbeSurface>,
    /// `true` when `set_terrain_slope_deg` made the base ground plane a tilted plane through
    /// `(0, 0, ground_z)` (otherwise the ground stays horizontal at `ground_z`).
    terrain_slope_active: bool,
    mock_obstacles: Vec<MockObstacle>,
    mock_affordances: Vec<PerceivedAffordance>,
    world_perception_enabled: bool,
    wanted_level: u8,
    lock_on_target: Option<EntityHandle>,
    weather_hash: InternedId,
    time_of_day_sec: u32,
    police_bolo: PoliceBoloSnapshot,
    pending_witnesses: Vec<WitnessEvent>,
    injected_events: Vec<MockInjectedEventTuple>,
    active_native_prompts: BTreeMap<u64, MockNativePromptTuple>,
    last_control_suppression: Option<(bool, Vec<u32>)>,
    recorder: Option<TraceRecorder>,
    last_snapshot_hash: u64,
    pub online_session_active: bool,
    /// When set, [`GameBridge::probe_session`] returns this instead of deriving it from
    /// `online_session_active` (lets tests model a backend that cannot tell).
    pub session_probe_override: Option<crate::SessionProbe>,
    /// Total commands ever handed to `execute_commands` (lets tests prove nothing was sent).
    pub executed_command_total: u64,
    /// Simulate a backend retaining scene releases until ownership is confirmed.
    pub pending_scene_releases: bool,
    stream_ledger: ResourceStreamLedger,
    stream_countdowns: BTreeMap<StreamResourceKey, u8>,
    interception_pipeline: EventInterceptionPipeline,
    inbound_events: Vec<InterceptedGameEvent>,
    completed_prompts: Vec<u64>,
    player_cash_cents: i32,
    ped_weapons: BTreeMap<EntityHandle, Vec<(u32, i32)>>,
    invincible_entities: BTreeSet<EntityHandle>,
    frozen_entities: BTreeSet<EntityHandle>,
    invisible_entities: BTreeSet<EntityHandle>,
    core_meters: BTreeMap<(EntityHandle, u8), f32>,
    freecam_state: Option<(bool, [f32; 3], [f32; 3], f32)>,
    time_scale: f32,
    active_screen_effects: BTreeMap<String, (i32, bool)>,
    anim_dict_names: BTreeMap<AnimDictHash, String>,
    anim_clip_names: BTreeMap<AnimClipHash, String>,
    raw_native_calls: Vec<(u64, Vec<u64>)>,
    databinding_log: Vec<(String, String, String, bool, i32)>,
    direct_clips: BTreeMap<EntityHandle, (AnimDictHash, AnimClipHash, f32, bool)>,
    active_blips: BTreeMap<InternedId, MockBlip>,
    door_locks: BTreeMap<u64, bool>,
    active_ai_packages: BTreeMap<EntityHandle, MockAiPackageTask>,
    tpose_clip_hashes: BTreeSet<InternedId>,
    environment: crate::types::EnvironmentTelemetrySnapshot,
    applied_impulses: Vec<(EntityHandle, [f32; 3], Option<u16>)>,
    emitted_shocking_events: Vec<(InternedId, [f32; 3], f32, Option<EntityHandle>)>,
    instructed_reactions: Vec<(EntityHandle, InternedId, Option<EntityHandle>)>,
    native_bindings: BTreeMap<u32, (u64, u64)>,
    world_reputation: i32,
    /// What this mock claims to support. Tests switch entries off with `set_capability`.
    live_caps: CapabilitySet,
    /// Ops refused since the last `take_op_report` because their capability was off.
    op_report: OpReport,
}

impl Default for MockBridge {
    fn default() -> Self {
        Self::new(1.0 / 60.0)
    }
}

impl MockBridge {
    pub fn new(fixed_dt_sec: f32) -> Self {
        Self {
            fixed_dt_sec,
            next_raw_id: 1,
            actors: BTreeMap::new(),
            vehicles: BTreeMap::new(),
            anchors: BTreeMap::new(),
            player_handle: EntityHandle::INVALID,
            test_actor: None,
            test_actor_outfit: None,
            bench_stage_anchor: None,
            game_clock_sec: 10_000.0,
            lethal_intercept_actors: BTreeMap::new(),
            pacified_pairs: BTreeSet::new(),
            dict_streaming: BTreeMap::new(),
            streaming_delay_ticks: 1,
            active_appearance_snapshots: BTreeMap::new(),
            suppressed_collisions: BTreeSet::new(),
            ai_locked_actors: BTreeSet::new(),
            kinematic_shell_actors: BTreeSet::new(),
            scenario_extractions: BTreeMap::new(),
            active_nav: BTreeMap::new(),
            active_cameras: BTreeSet::new(),
            cleared_camera_ticks: BTreeMap::new(),
            active_props: BTreeSet::new(),
            pose_override_apply_count: 0,
            last_pose_overrides: BTreeMap::new(),
            ground_z: 0.0,
            ground_normal: [0.0, 0.0, 1.0],
            ground_material_hash: 0,
            probe_surfaces: Vec::new(),
            terrain_slope_active: false,
            mock_obstacles: Vec::new(),
            mock_affordances: Vec::new(),
            world_perception_enabled: true,
            wanted_level: 0,
            lock_on_target: None,
            weather_hash: 0,
            time_of_day_sec: 43_200,
            police_bolo: PoliceBoloSnapshot::default(),
            pending_witnesses: Vec::new(),
            injected_events: Vec::new(),
            active_native_prompts: BTreeMap::new(),
            last_control_suppression: None,
            recorder: None,
            last_snapshot_hash: 0,
            online_session_active: false,
            session_probe_override: None,
            executed_command_total: 0,
            pending_scene_releases: false,
            stream_ledger: ResourceStreamLedger::new(),
            stream_countdowns: BTreeMap::new(),
            interception_pipeline: EventInterceptionPipeline::default(),
            inbound_events: Vec::new(),
            completed_prompts: Vec::new(),
            player_cash_cents: 0,
            ped_weapons: BTreeMap::new(),
            invincible_entities: BTreeSet::new(),
            frozen_entities: BTreeSet::new(),
            invisible_entities: BTreeSet::new(),
            core_meters: BTreeMap::new(),
            freecam_state: None,
            time_scale: 1.0,
            active_screen_effects: BTreeMap::new(),
            anim_dict_names: BTreeMap::new(),
            anim_clip_names: BTreeMap::new(),
            raw_native_calls: Vec::new(),
            databinding_log: Vec::new(),
            direct_clips: BTreeMap::new(),
            active_blips: BTreeMap::new(),
            door_locks: BTreeMap::new(),
            active_ai_packages: BTreeMap::new(),
            tpose_clip_hashes: BTreeSet::new(),
            environment: crate::types::EnvironmentTelemetrySnapshot::default(),
            applied_impulses: Vec::new(),
            emitted_shocking_events: Vec::new(),
            instructed_reactions: Vec::new(),
            native_bindings: BTreeMap::new(),
            world_reputation: 0,
            live_caps: Self::SIMULATED_CAPABILITIES,
            op_report: OpReport::EMPTY,
        }
    }

    /// What the mock really simulates: everything except drawing a custom body, for which it
    /// has no renderer.
    pub const SIMULATED_CAPABILITIES: CapabilitySet =
        CapabilitySet::ALL.without(Capability::CustomBodyDraw);

    /// Test hook: switches one capability on or off.
    ///
    /// While a capability is off the mock behaves like a backend that lacks it: the matching
    /// commands are not simulated and are reported as [`OpOutcome::Unsupported`], probes miss
    /// and native prompts are not shown. [`Capability::GameCommands`] is the base every other
    /// capability stands on, so switching it off switches everything off, like a backend that
    /// is not attached to a game.
    pub fn set_capability(&mut self, cap: Capability, on: bool) {
        self.live_caps = if cap == Capability::GameCommands && !on {
            CapabilitySet::EMPTY
        } else {
            self.live_caps.with_if(cap, on)
        };
    }

    /// The capabilities the mock currently claims.
    pub fn live_capabilities(&self) -> CapabilitySet {
        self.live_caps
    }

    pub fn world_reputation(&self) -> i32 {
        self.world_reputation
    }

    pub fn set_world_reputation(&mut self, val: i32) {
        self.world_reputation = val.clamp(-320, 320);
    }

    pub fn set_actor_native_binding(
        &mut self,
        actor: EntityHandle,
        actor_entity_ptr: u64,
        skeleton_signature: u64,
    ) {
        self.native_bindings
            .insert(actor.raw, (actor_entity_ptr, skeleton_signature));
    }

    pub fn set_environment(&mut self, env: crate::types::EnvironmentTelemetrySnapshot) {
        self.environment = env;
        self.weather_hash = env.weather_hash;
        self.time_of_day_sec = env.time_of_day_sec;
        self.ground_material_hash = (env.ground_material_hash & 0xFFFF_FFFF) as u32;
    }

    pub fn applied_impulses(&self) -> &[(EntityHandle, [f32; 3], Option<u16>)] {
        &self.applied_impulses
    }

    pub fn emitted_shocking_events(
        &self,
    ) -> &[(InternedId, [f32; 3], f32, Option<EntityHandle>)] {
        &self.emitted_shocking_events
    }

    pub fn instructed_reactions(
        &self,
    ) -> &[(EntityHandle, InternedId, Option<EntityHandle>)] {
        &self.instructed_reactions
    }

    pub fn wanted_level(&self) -> u8 {
        self.wanted_level
    }

    pub fn enable_trace_recording(&mut self) {
        self.recorder = Some(TraceRecorder::new());
    }

    pub fn trace_recorder(&self) -> Option<&TraceRecorder> {
        self.recorder.as_ref()
    }

    pub fn set_streaming_delay_ticks(&mut self, ticks: u8) {
        self.streaming_delay_ticks = ticks;
    }

    pub fn set_time_of_day_sec(&mut self, sec: u32) {
        self.time_of_day_sec = sec % 86_400;
    }

    pub fn set_actor_interior(&mut self, actor: EntityHandle, interior_id: u32) {
        if let Some(a) = self.actors.get_mut(&actor.raw) {
            if a.snapshot.handle.gen == actor.gen {
                a.snapshot.interior_id = interior_id;
            }
        }
    }

    pub fn set_actor_weapon(&mut self, actor: EntityHandle, weapon_hash: u32) {
        if let Some(a) = self.actors.get_mut(&actor.raw) {
            if a.snapshot.handle.gen == actor.gen {
                a.snapshot.active_weapon_hash = weapon_hash;
            }
        }
    }

    pub fn active_blips(&self) -> &BTreeMap<InternedId, MockBlip> {
        &self.active_blips
    }

    pub fn door_locks(&self) -> &BTreeMap<u64, bool> {
        &self.door_locks
    }

    pub fn active_ai_packages(&self) -> &BTreeMap<EntityHandle, MockAiPackageTask> {
        &self.active_ai_packages
    }

    /// Set a simulated terrain normal for slope-clearance testing.
    pub fn set_ground_normal(&mut self, normal: [f32; 3]) {
        let len = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if len > 1e-5 {
            self.ground_normal = [normal[0] / len, normal[1] / len, normal[2] / len];
            for actor in self.actors.values_mut() {
                actor.snapshot.ground_normal = self.ground_normal;
            }
        }
    }

    /// Set the base floor elevation (`z`, meters) returned by mock ground probes.
    pub fn set_ground_z(&mut self, ground_z: f32) {
        if ground_z.is_finite() {
            self.ground_z = ground_z;
        }
    }

    /// Set the material hash reported for hits against the base ground plane.
    pub fn set_ground_material_hash(&mut self, material_hash: u32) {
        self.ground_material_hash = material_hash;
    }

    /// Register an additional mock surface volume (step, stair, ledge, ramp, vehicle, platform)
    /// queried by `raycast_surface` and `probe_world_batch`.
    pub fn add_probe_surface(&mut self, surface: MockProbeSurface) {
        self.probe_surfaces.push(surface);
    }

    /// Remove all registered mock probe surface volumes.
    pub fn clear_probe_surfaces(&mut self) {
        self.probe_surfaces.clear();
    }

    /// Tilt the base ground into a plane rising along `+X` by `slope_deg` through
    /// `(0, 0, ground_z)`. Probes then report sloped heights and a matching surface normal.
    /// `0.0` restores a horizontal floor.
    pub fn set_terrain_slope_deg(&mut self, slope_deg: f32) {
        self.set_terrain_slope_deg_toward(slope_deg, 0.0);
    }

    /// Tilt the base ground so it rises toward world heading `uphill_azimuth_deg`
    /// (`0° = +X`, `90° = +Y`) at `slope_deg` through `(0, 0, ground_z)`.
    pub fn set_terrain_slope_deg_toward(&mut self, slope_deg: f32, uphill_azimuth_deg: f32) {
        if !slope_deg.is_finite() || !uphill_azimuth_deg.is_finite() {
            return;
        }
        let slope = slope_deg.clamp(0.0, 80.0).to_radians();
        let az = uphill_azimuth_deg.to_radians();
        self.terrain_slope_active = slope > 1e-6;
        self.set_ground_normal([-slope.sin() * az.cos(), -slope.sin() * az.sin(), slope.cos()]);
    }

    /// Terrain surface height (`z`) at world `(x, y)` for the configured ground plane.
    pub fn terrain_height_at(&self, x: f32, y: f32) -> f32 {
        if self.terrain_slope_active {
            let n = glam::Vec3::from_array(self.ground_normal);
            self.ground_z - (n.x * x + n.y * y) / n.z.max(1e-4)
        } else {
            self.ground_z
        }
    }

    /// Replace all mock world obstacles (also probe-able geometry).
    pub fn set_mock_obstacles(&mut self, obstacles: Vec<MockObstacle>) {
        self.mock_obstacles = obstacles;
    }

    /// Register one mock world obstacle (also probe-able geometry).
    pub fn add_mock_obstacle(&mut self, obstacle: MockObstacle) {
        self.mock_obstacles.push(obstacle);
    }

    /// Replace explicit mock affordances reported in addition to those derived from obstacles.
    pub fn set_mock_affordances(&mut self, affordances: Vec<PerceivedAffordance>) {
        self.mock_affordances = affordances;
    }

    /// Toggle population of `WorldSnapshot::world_perception` in `capture_snapshot` (default on).
    pub fn set_world_perception_enabled(&mut self, enabled: bool) {
        self.world_perception_enabled = enabled;
    }

    /// Spawn a deterministic mock actor with explicit `SkeletonMetrics` (e.g., 5'0" or 6'5").
    pub fn spawn_actor(
        &mut self,
        actor_seed: u64,
        root: TransformPod,
        skeleton: SkeletonMetrics,
        is_player: bool,
    ) -> EntityHandle {
        let raw = self.next_raw_id;
        self.next_raw_id += 1;
        let handle = EntityHandle::new(raw, 1);

        let flags = if is_player {
            self.player_handle = handle;
            ActorStateFlags::IS_PLAYER
        } else {
            ActorStateFlags::empty()
        };

        let snapshot = ActorSnapshot {
            handle,
            actor_seed,
            archetype_hash: 0x1000,
            root,
            velocity: [0.0, 0.0, 0.0],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton,
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags,
            wearables: WearableFlags::empty(),
            outfit_hash: actor_seed ^ 0x5A5A,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: AnatomyIdentityKey::default(),
        };

        self.actors.insert(
            raw,
            MockActor {
                exact_outfit: None,
                restore_failures: 0,
                snapshot,
                bones: default_biped_bones(root, skeleton),
                pre_ik_bones: default_biped_bones(root, skeleton),
                six_dof_effectors: BTreeMap::new(),
                garment_states: BTreeMap::new(),
                garment_actions: BTreeMap::new(),
                cloth_reset_count: 0,
                ik_control: (false, false, false),
                cloth_colliders: None,
                euphoria_handoff: None,
                pose_override_layers: BTreeMap::new(),
                pose_override_layer_clips: BTreeMap::new(),
                head_visibility: None,
            },
        );
        handle
    }

    /// Override an actor's `AnatomyIdentityKey` at runtime (debug test hook).
    pub fn set_actor_anatomy_key(
        &mut self,
        handle: EntityHandle,
        anatomy_key: AnatomyIdentityKey,
    ) -> bool {
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.snapshot.anatomy_key = anatomy_key;
                return true;
            }
        }
        false
    }

    /// Override an actor's bone transforms at runtime (debug test hook).
    pub fn set_actor_bones(
        &mut self,
        handle: EntityHandle,
        bones: Vec<(u16, TransformPod)>,
    ) -> bool {
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.pre_ik_bones = bones.clone();
                actor.bones = bones;
                return true;
            }
        }
        false
    }

    /// Override an actor's live skeleton proportions at runtime (debug test hook).
    pub fn override_skeleton(&mut self, handle: EntityHandle, skeleton: SkeletonMetrics) -> bool {
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.snapshot.skeleton = skeleton;
                return true;
            }
        }
        false
    }

    /// Override an actor's state flags at runtime (debug test hook).
    pub fn set_actor_flags(&mut self, handle: EntityHandle, flags: ActorStateFlags) -> bool {
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.snapshot.flags = flags;
                return true;
            }
        }
        false
    }

    /// Opt in to a simulated exact wardrobe. Category 1 denotes the removable coat.
    pub fn set_exact_outfit(&mut self, handle: EntityHandle, value: Option<(u64, ExactOutfit)>, failures: u8) {
        if let Some(actor) = self.actors.get_mut(&handle.raw).filter(|a| a.snapshot.handle == handle) {
            actor.exact_outfit = value;
            actor.restore_failures = failures;
        }
    }

    /// Override an actor's worn RAGE 9 wearables (`HAT`, `GLASSES`, `MASK`, etc.) and update
    /// `ActorStateFlags::MASKED` + active police BOLO recognition confidence.
    pub fn set_actor_wearables(&mut self, handle: EntityHandle, wearables: WearableFlags) -> bool {
        let mut updated = false;
        let mut new_outfit = 0u64;
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.snapshot.wearables = wearables;
                actor
                    .snapshot
                    .flags
                    .set(ActorStateFlags::MASKED, wearables.contains(WearableFlags::MASK));
                new_outfit = actor.snapshot.outfit_hash;
                updated = true;
            }
        }
        if updated && handle == self.player_handle && self.police_bolo.active {
            self.police_bolo.recognition_confidence =
                self.police_bolo.compute_recognition_match(wearables, new_outfit);
        }
        updated
    }

    pub fn set_actor_outfit_hash(&mut self, handle: EntityHandle, outfit_hash: u64) -> bool {
        let mut updated = false;
        let mut cur_wearables = WearableFlags::empty();
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.snapshot.outfit_hash = outfit_hash;
                cur_wearables = actor.snapshot.wearables;
                updated = true;
            }
        }
        if updated && handle == self.player_handle && self.police_bolo.active {
            self.police_bolo.recognition_confidence =
                self.police_bolo.compute_recognition_match(cur_wearables, outfit_hash);
        }
        updated
    }

    pub fn set_weather_hash(&mut self, weather_hash: InternedId) {
        self.weather_hash = weather_hash;
    }

    pub fn set_wanted_level(&mut self, level: u8) {
        self.wanted_level = level;
    }

    pub fn set_lock_on_target(&mut self, target: Option<EntityHandle>) {
        self.lock_on_target = target;
    }

    pub fn set_police_bolo(&mut self, bolo: PoliceBoloSnapshot) {
        self.police_bolo = bolo;
    }

    pub fn injected_events(&self) -> &[MockInjectedEventTuple] {
        &self.injected_events
    }

    pub fn active_native_prompt_count(&self) -> usize {
        self.active_native_prompts.len()
    }

    pub fn native_prompt_state(&self, prompt_id: u64) -> Option<&MockNativePromptTuple> {
        self.active_native_prompts.get(&prompt_id)
    }

    pub fn last_control_suppression(&self) -> Option<&(bool, Vec<u32>)> {
        self.last_control_suppression.as_ref()
    }

    /// Record a police visual sighting of `actor`, capturing their current wearables & outfit
    /// into the active `PoliceBoloSnapshot` (`recognition_confidence = 1.0`).
    pub fn record_police_sighting(&mut self, actor_handle: EntityHandle) -> bool {
        let Some(actor) = self.actors.get(&actor_handle.raw) else {
            return false;
        };
        if actor.snapshot.handle.gen != actor_handle.gen {
            return false;
        }
        let described_vehicle_hash = actor
            .snapshot
            .vehicle_handle
            .and_then(|vh| self.vehicles.get(&vh.raw))
            .map_or(0, |v| v.model_hash);
        self.police_bolo = PoliceBoloSnapshot {
            active: true,
            described_wearables: actor.snapshot.wearables,
            described_outfit_hash: actor.snapshot.outfit_hash,
            described_vehicle_hash,
            recognition_confidence: 1.0,
        };
        self.wanted_level = self.wanted_level.max(1);
        true
    }

    pub fn spawn_vehicle(
        &mut self,
        model_hash: u64,
        class_hash: InternedId,
        root: TransformPod,
        seat_count: u8,
    ) -> EntityHandle {
        let raw = self.next_raw_id;
        self.next_raw_id += 1;
        let handle = EntityHandle::new(raw, 1);
        self.vehicles.insert(
            raw,
            VehicleSnapshot {
                handle,
                model_hash,
                class_hash,
                root,
                velocity: [0.0; 3],
                bounds_half_extents: [1.0, 2.2, 0.8],
                seat_count: seat_count.max(1),
                occupants: Vec::new(),
                engine_running: true,
                locked: false,
                health_norm: 1.0,
                plate_hash: model_hash ^ (raw as u64),
            },
        );
        handle
    }

    pub fn despawn_vehicle(&mut self, handle: EntityHandle) -> bool {
        let Some(existing) = self.vehicles.get(&handle.raw) else {
            return false;
        };
        if existing.handle.gen != handle.gen {
            return false;
        }
        self.vehicles.remove(&handle.raw);
        for actor in self.actors.values_mut() {
            if actor.snapshot.vehicle_handle == Some(handle) {
                actor.snapshot.vehicle_handle = None;
                actor.snapshot.vehicle_seat = None;
                actor.snapshot.flags.remove(ActorStateFlags::IN_VEHICLE);
            }
        }
        true
    }

    pub fn set_actor_vehicle_seat(
        &mut self,
        actor_handle: EntityHandle,
        seat: Option<(EntityHandle, i8)>,
    ) -> bool {
        if !self.is_valid_actor(actor_handle) {
            return false;
        }
        for v in self.vehicles.values_mut() {
            v.occupants.retain(|(_, h)| *h != actor_handle);
        }
        if let Some((vh, seat_idx)) = seat {
            let Some(v) = self.vehicles.get_mut(&vh.raw) else {
                return false;
            };
            if v.handle.gen != vh.gen {
                return false;
            }
            v.occupants.push((seat_idx, actor_handle));
            if let Some(a) = self.actors.get_mut(&actor_handle.raw) {
                a.snapshot.vehicle_handle = Some(vh);
                a.snapshot.vehicle_seat = Some(seat_idx);
                a.snapshot.flags.insert(ActorStateFlags::IN_VEHICLE);
            }
        } else if let Some(a) = self.actors.get_mut(&actor_handle.raw) {
            a.snapshot.vehicle_handle = None;
            a.snapshot.vehicle_seat = None;
            a.snapshot.flags.remove(ActorStateFlags::IN_VEHICLE);
        }
        true
    }

    pub fn set_game_clock_sec(&mut self, game_clock_sec: f64) {
        if game_clock_sec.is_finite() && game_clock_sec >= 0.0 {
            self.game_clock_sec = game_clock_sec;
        }
    }

    pub fn advance_game_clock_sec(&mut self, delta_sec: f64) {
        if delta_sec.is_finite() && delta_sec > 0.0 {
            self.game_clock_sec += delta_sec;
        }
    }

    /// Apply normalized damage to `actor_handle`. If lethal interception is active, clamps
    /// health to the configured floor and sets `LETHAL_PENDING | DOWNED` instead of `DEAD`.
    pub fn apply_damage(&mut self, actor_handle: EntityHandle, dmg_norm: f32) -> bool {
        if !self.is_valid_actor(actor_handle) || !dmg_norm.is_finite() || dmg_norm < 0.0 {
            return false;
        }
        let intercept_floor = self.lethal_intercept_actors.get(&actor_handle).copied();
        let Some(a) = self.actors.get_mut(&actor_handle.raw) else {
            return false;
        };
        let next_hp = a.snapshot.health_norm - dmg_norm;
        if next_hp <= 0.0 {
            if let Some(floor_hp) = intercept_floor {
                a.snapshot.health_norm = floor_hp.clamp(0.01, 1.0);
                a.snapshot
                    .flags
                    .insert(ActorStateFlags::LETHAL_PENDING | ActorStateFlags::DOWNED);
                a.snapshot.flags.remove(ActorStateFlags::DEAD);
            } else {
                a.snapshot.health_norm = 0.0;
                a.snapshot.flags.insert(ActorStateFlags::DEAD);
                a.snapshot.flags.remove(ActorStateFlags::LETHAL_PENDING);
            }
        } else {
            a.snapshot.health_norm = next_hp;
        }
        true
    }

    pub fn is_pacified(&self, a: EntityHandle, b: EntityHandle) -> bool {
        self.pacified_pairs.contains(&Self::canonical_pair(a, b))
    }

    /// Queue a witness observation for the next captured snapshot.
    pub fn push_witness_event(&mut self, ev: WitnessEvent) {
        self.pending_witnesses.push(ev);
    }

    /// Despawn an actor, invalidating its generational handle so stale commands are rejected.
    pub fn despawn_actor(&mut self, handle: EntityHandle) -> bool {
        if let Some(actor) = self.actors.get(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                self.actors.remove(&handle.raw);
                self.ai_locked_actors.remove(&handle);
                self.kinematic_shell_actors.remove(&handle);
                self.scenario_extractions.remove(&handle);
                self.active_nav.remove(&handle);
                self.suppressed_collisions
                    .retain(|&(a, b)| a != handle && b != handle);
                self.active_props.retain(|&(actor, _, _)| actor != handle);
                self.last_pose_overrides.remove(&handle);
                self.lethal_intercept_actors.remove(&handle);
                self.pacified_pairs
                    .retain(|&(a, b)| a != handle && b != handle);
                for v in self.vehicles.values_mut() {
                    v.occupants.retain(|(_, h)| *h != handle);
                }
                return true;
            }
        }
        false
    }

    pub fn add_anchor(&mut self, anchor: AnchorSnapshot) {
        self.anchors.insert(anchor.anchor_id, anchor);
    }

    pub fn loaded_dict_count(&self) -> usize {
        self.dict_streaming.len()
    }

    pub fn unclosed_appearance_snapshots(&self) -> usize {
        self.active_appearance_snapshots.len()
    }

    pub fn active_collision_suppressions(&self) -> usize {
        self.suppressed_collisions.len()
    }

    pub fn ai_locked_count(&self) -> usize {
        self.ai_locked_actors.len()
    }

    pub fn is_kinematic_shell_active(&self, actor: EntityHandle) -> bool {
        self.kinematic_shell_actors.contains(&actor)
    }

    pub fn kinematic_shell_count(&self) -> usize {
        self.kinematic_shell_actors.len()
    }

    pub fn scenario_extraction_count(&self, actor: EntityHandle) -> u32 {
        self.scenario_extractions.get(&actor).copied().unwrap_or(0)
    }

    pub fn active_camera_count(&self) -> usize {
        self.active_cameras.len()
    }

    pub fn active_prop_count(&self) -> usize {
        self.active_props.len()
    }

    pub fn pose_override_apply_count(&self) -> u64 {
        self.pose_override_apply_count
    }

    pub fn last_pose_overrides(&self, handle: EntityHandle) -> Option<&[BonePoseOverride]> {
        self.last_pose_overrides.get(&handle).map(Vec::as_slice)
    }

    pub fn actor_root(&self, handle: EntityHandle) -> Option<TransformPod> {
        self.actors
            .get(&handle.raw)
            .filter(|a| a.snapshot.handle.gen == handle.gen)
            .map(|a| a.snapshot.root)
    }

    pub fn actor_bones(&self, handle: EntityHandle) -> Option<&[(u16, TransformPod)]> {
        self.actors
            .get(&handle.raw)
            .filter(|a| a.snapshot.handle.gen == handle.gen)
            .map(|a| a.bones.as_slice())
    }

    pub fn actor_pose_override_layers(
        &self,
        handle: EntityHandle,
    ) -> Option<&MockPoseOverrideLayerMap> {
        self.actors
            .get(&handle.raw)
            .filter(|a| a.snapshot.handle.gen == handle.gen)
            .map(|a| &a.pose_override_layers)
    }

    pub fn actor_six_dof_effectors(
        &self,
        handle: EntityHandle,
    ) -> Option<&BTreeMap<u16, MockSixDofEffector>> {
        self.actors
            .get(&handle.raw)
            .filter(|a| a.snapshot.handle.gen == handle.gen)
            .map(|a| &a.six_dof_effectors)
    }

    pub fn actor_garment_state(
        &self,
        actor: EntityHandle,
        slot: u8,
    ) -> Option<(u8, i32, i32, f32)> {
        self.actors
            .get(&actor.raw)
            .filter(|a| a.snapshot.handle.gen == actor.gen)
            .and_then(|a| a.garment_states.get(&slot).copied())
    }

    pub fn actor_garment_action(
        &self,
        actor: EntityHandle,
        slot_id: u8,
    ) -> Option<(u8, GarmentActionKind, f32)> {
        self.actors
            .get(&actor.raw)
            .filter(|a| a.snapshot.handle.gen == actor.gen)
            .and_then(|a| a.garment_actions.get(&slot_id).copied())
    }

    pub fn actor_cloth_reset_count(&self, actor: EntityHandle) -> u64 {
        self.actors
            .get(&actor.raw)
            .filter(|a| a.snapshot.handle.gen == actor.gen)
            .map_or(0, |a| a.cloth_reset_count)
    }

    pub fn actor_ik_control(&self, actor: EntityHandle) -> Option<(bool, bool, bool)> {
        self.actors
            .get(&actor.raw)
            .filter(|a| a.snapshot.handle.gen == actor.gen)
            .map(|a| a.ik_control)
    }

    pub fn injected_cloth_colliders(
        &self,
        target_actor: EntityHandle,
    ) -> Option<&Vec<ClothCapsuleTuple>> {
        self.actors
            .get(&target_actor.raw)
            .filter(|a| a.snapshot.handle.gen == target_actor.gen)
            .and_then(|a| a.cloth_colliders.as_ref())
    }

    pub fn last_euphoria_handoff(&self, actor: EntityHandle) -> Option<&EuphoriaHandoffTuple> {
        self.actors
            .get(&actor.raw)
            .filter(|a| a.snapshot.handle.gen == actor.gen)
            .and_then(|a| a.euphoria_handoff.as_ref())
    }

    pub fn actor_head_visibility(&self, actor: EntityHandle) -> Option<(bool, f32)> {
        self.actors
            .get(&actor.raw)
            .filter(|a| a.snapshot.handle.gen == actor.gen)
            .and_then(|a| a.head_visibility)
    }

    fn recompute_player_bolo_confidence(
        &mut self,
        actor: EntityHandle,
        wearables: WearableFlags,
        outfit_hash: u64,
    ) {
        if actor == self.player_handle && self.police_bolo.active {
            self.police_bolo.recognition_confidence = self
                .police_bolo
                .compute_recognition_match(wearables, outfit_hash);
        }
    }

    fn is_valid_actor(&self, handle: EntityHandle) -> bool {
        self.actors
            .get(&handle.raw)
            .map(|a| a.snapshot.handle.gen == handle.gen)
            .unwrap_or(false)
    }

    fn is_valid_vehicle(&self, handle: EntityHandle) -> bool {
        self.vehicles
            .get(&handle.raw)
            .map(|v| v.handle.gen == handle.gen)
            .unwrap_or(false)
    }

    fn is_valid_entity(&self, handle: EntityHandle) -> bool {
        self.is_valid_actor(handle) || self.is_valid_vehicle(handle)
    }

    pub fn push_inbound_event(&mut self, ev: InterceptedGameEvent) {
        self.inbound_events.push(ev);
    }

    pub fn trigger_prompt_completed(&mut self, prompt_id: u64) {
        self.completed_prompts.push(prompt_id);
    }

    pub fn stream_ledger(&self) -> &ResourceStreamLedger {
        &self.stream_ledger
    }

    pub fn interception_pipeline(&self) -> &EventInterceptionPipeline {
        &self.interception_pipeline
    }

    pub fn player_cash_cents(&self) -> i32 {
        self.player_cash_cents
    }

    pub fn set_player_cash_cents(&mut self, cents: i32) {
        self.player_cash_cents = cents;
    }

    pub fn ped_weapons(&self, ped: EntityHandle) -> &[(u32, i32)] {
        self.ped_weapons
            .get(&ped)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn freecam_state(&self) -> Option<(bool, [f32; 3], [f32; 3], f32)> {
        self.freecam_state
    }

    pub fn time_scale(&self) -> f32 {
        self.time_scale
    }

    pub fn databinding_log(&self) -> &[(String, String, String, bool, i32)] {
        &self.databinding_log
    }

    pub fn vehicle_count(&self) -> usize {
        self.vehicles.len()
    }

    pub fn direct_clip_state(
        &self,
        actor: EntityHandle,
    ) -> Option<(AnimDictHash, AnimClipHash, f32, bool)> {
        self.direct_clips.get(&actor).copied()
    }

    fn canonical_pair(a: EntityHandle, b: EntityHandle) -> (EntityHandle, EntityHandle) {
        if (a.raw, a.gen) <= (b.raw, b.gen) {
            (a, b)
        } else {
            (b, a)
        }
    }

    fn exec_anim_domain(&mut self, tick: TickId, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::RequestAnimDict { dict } => {
                let entry = self
                    .dict_streaming
                    .entry(*dict)
                    .or_insert((0, self.streaming_delay_ticks));
                entry.0 += 1;
                let _ = self
                    .stream_ledger
                    .request(StreamResourceKind::AnimDict, *dict, None, tick);
            }
            SceneCommand::ReleaseAnimDict { dict } => {
                if let Some((refs, _)) = self.dict_streaming.get_mut(dict) {
                    *refs = refs.saturating_sub(1);
                    if *refs == 0 {
                        self.dict_streaming.remove(dict);
                    }
                }
                let _ = self.stream_ledger.release(StreamResourceKind::AnimDict, *dict);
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
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    if *position_weight <= 1e-4 && *orientation_weight <= 1e-4 {
                        a.six_dof_effectors.remove(source_bone_id);
                    } else {
                        a.six_dof_effectors.insert(
                            *source_bone_id,
                            MockSixDofEffector {
                                source_offset_local: *source_offset_local,
                                source_rot_local: *source_rot_local,
                                target_world: *target_world,
                                target_rot: *target_rot,
                                position_weight: *position_weight,
                                orientation_weight: *orientation_weight,
                                align_mode: *align_mode,
                            },
                        );
                    }
                }
            }
            SceneCommand::PlayLayeredClip { actor, .. }
            | SceneCommand::StopLayeredClip { actor, .. }
            | SceneCommand::SetTwoBoneIkPin { actor, .. }
            | SceneCommand::SetPelvisOffset { actor, .. }
            | SceneCommand::SetEuphoriaStiffness { actor, .. }
            | SceneCommand::SetGazeTarget { actor, .. }
            | SceneCommand::SetFacialExpression { actor, .. }
            | SceneCommand::SetPlaybackRate { actor, .. } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                }
            }
            SceneCommand::SetEuphoriaVelocityHandoff {
                actor,
                stiffness,
                bone_velocities,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.euphoria_handoff = Some((*stiffness, bone_velocities.clone()));
                }
            }
            SceneCommand::SetPedIkControl {
                actor,
                disable_leg_ik,
                disable_torso_ik,
                disable_head_ik,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.ik_control = (*disable_leg_ik, *disable_torso_ik, *disable_head_ik);
                }
            }
            SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight,
                overrides,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if (*clip_hash, *bone_mask) == (crate::BODY_PROPORTION_CLIP_HASH, crate::BODY_PROPORTION_MASK) {
                    if let Some(a) = self.actors.get_mut(&actor.raw) {
                        let active = *weight > 0.0 && weight.is_finite() && !overrides.is_empty();
                        a.snapshot
                            .flags
                            .set(ActorStateFlags::BODY_FIT_ACTIVE, active);
                        // Mock FK runs synchronously. A partial scale request cannot confirm.
                        a.snapshot.flags.set(
                            ActorStateFlags::BODY_FIT_CONFIRMED,
                            !*additive
                                && *weight == 1.0
                                && overrides.len() == 5
                                && overrides
                                    .iter()
                                    .all(|o| o.weight == 1.0 && o.local_scale.is_some()),
                        );
                    }
                }
                if *weight <= 0.0 || !weight.is_finite() || overrides.is_empty() {
                    if let Some(a) = self.actors.get_mut(&actor.raw) {
                        a.pose_override_layers.remove(bone_mask);
                        a.pose_override_layer_clips.remove(bone_mask);
                        if a.pose_override_layers.is_empty() {
                            self.last_pose_overrides.remove(actor);
                            let rest = default_biped_bones(a.snapshot.root, a.snapshot.skeleton);
                            a.pre_ik_bones = rest.clone();
                            a.bones = rest;
                        } else {
                            a.bones = solve_mock_fk_bones(
                                a.snapshot.root,
                                a.snapshot.skeleton,
                                &a.pose_override_layers,
                            );
                            a.pre_ik_bones = solve_mock_pre_ik_fk_bones(
                                a.snapshot.root,
                                a.snapshot.skeleton,
                                &a.pose_override_layers,
                                &a.pose_override_layer_clips,
                            );
                        }
                    }
                } else {
                    self.pose_override_apply_count += 1;
                    self.last_pose_overrides.insert(*actor, overrides.clone());
                    let is_tpose = !*additive
                        && (self.tpose_clip_hashes.contains(clip_hash)
                            || crate::types::is_pre_expr_ik_clip_hash(*clip_hash));
                    if let Some(a) = self.actors.get_mut(&actor.raw) {
                        let mut stored = overrides.clone();
                        if is_tpose {
                            crate::bones::retarget_tpose_overrides_to_default_biped(
                                a.snapshot.skeleton,
                                &mut stored,
                            );
                        }
                        a.pose_override_layers
                            .insert(*bone_mask, (*additive, *weight, stored));
                        a.pose_override_layer_clips.insert(*bone_mask, *clip_hash);
                        a.bones = solve_mock_fk_bones(
                            a.snapshot.root,
                            a.snapshot.skeleton,
                            &a.pose_override_layers,
                        );
                        a.pre_ik_bones = solve_mock_pre_ik_fk_bones(
                            a.snapshot.root,
                            a.snapshot.skeleton,
                            &a.pose_override_layers,
                            &a.pose_override_layer_clips,
                        );
                    }
                }
            }
            SceneCommand::Anim(anim) => match anim {
                AnimCommand::PlayDirectClip {
                    actor,
                    dict,
                    clip,
                    rate,
                    looping,
                    ..
                } => {
                    if !self.is_valid_actor(*actor) {
                        *dropped += 1;
                        return;
                    }
                    self.direct_clips
                        .insert(*actor, (*dict, *clip, *rate, *looping));
                }
                AnimCommand::StopDirectClip { actor, .. } => {
                    if !self.is_valid_actor(*actor) {
                        *dropped += 1;
                        return;
                    }
                    self.direct_clips.remove(actor);
                }
            },
            _ => {}
        }
    }

    fn exec_ped_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::SnapshotActorAppearance { actor, scene } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get(&actor.raw) {
                    self.active_appearance_snapshots.insert(
                        (*actor, *scene),
                        MockAppearanceSnapshot {
                            wearables: a.snapshot.wearables,
                            outfit_hash: a.snapshot.outfit_hash,
                            garment_states: a.garment_states.clone(),
                            garment_actions: a.garment_actions.clone(),
                        },
                    );
                }
            }
            SceneCommand::RestoreActorAppearance { actor, scene } => {
                let snap = self.active_appearance_snapshots.remove(&(*actor, *scene));
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(snap) = snap {
                    let mut cur_wearables = WearableFlags::empty();
                    let mut cur_outfit = 0u64;
                    if let Some(a) = self.actors.get_mut(&actor.raw) {
                        a.snapshot.wearables = snap.wearables;
                        a.snapshot.outfit_hash = snap.outfit_hash;
                        a.snapshot.flags.set(
                            ActorStateFlags::MASKED,
                            snap.wearables.contains(WearableFlags::MASK),
                        );
                        a.garment_states = snap.garment_states;
                        a.garment_actions = snap.garment_actions;
                        cur_wearables = a.snapshot.wearables;
                        cur_outfit = a.snapshot.outfit_hash;
                    }
                    self.recompute_player_bolo_confidence(*actor, cur_wearables, cur_outfit);
                }
            }
            SceneCommand::SetPairwiseNoCollision { a, b, suppress } => {
                if !self.is_valid_actor(*a) || !self.is_valid_actor(*b) {
                    *dropped += 1;
                    return;
                }
                let pair = Self::canonical_pair(*a, *b);
                if *suppress {
                    self.suppressed_collisions.insert(pair);
                } else {
                    self.suppressed_collisions.remove(&pair);
                }
            }
            SceneCommand::SetAmbientAiLock { actor, locked } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if *locked {
                    self.ai_locked_actors.insert(*actor);
                } else {
                    self.ai_locked_actors.remove(actor);
                }
            }
            SceneCommand::SetKinematicSceneShell {
                actor,
                enabled,
                disable_native_ik,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if *enabled {
                    self.kinematic_shell_actors.insert(*actor);
                    if let Some(a) = self.actors.get_mut(&actor.raw) {
                        a.snapshot.velocity = [0.0; 3];
                        a.ik_control = (*disable_native_ik, *disable_native_ik, *disable_native_ik);
                    }
                } else {
                    self.kinematic_shell_actors.remove(actor);
                    if let Some(a) = self.actors.get_mut(&actor.raw) {
                        a.ik_control = (false, false, false);
                    }
                }
            }
            SceneCommand::ExtractFromScenario {
                actor,
                step_out_pos,
                heading_rad,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                *self.scenario_extractions.entry(*actor).or_insert(0) += 1;
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.snapshot.flags.remove(
                        ActorStateFlags::USING_SCENARIO | ActorStateFlags::ATTACHED_TO_PROP,
                    );
                    if let Some(pos) = step_out_pos {
                        a.snapshot.root.position = *pos;
                        let q = glam::Quat::from_rotation_z(*heading_rad).normalize();
                        a.snapshot.root.rotation = [q.x, q.y, q.z, q.w];
                    }
                }
            }
            SceneCommand::ReserveAnchor { anchor_id, scene } => {
                if let Some(anchor) = self.anchors.get_mut(anchor_id) {
                    anchor.reserved_by = *scene;
                } else {
                    *dropped += 1;
                }
            }
            SceneCommand::NavigateToAnchor {
                actor,
                target_world,
                stop_radius_m,
                speed_mps,
                ..
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                self.active_nav.insert(
                    *actor,
                    NavGoal {
                        target_world: *target_world,
                        stop_radius_m: *stop_radius_m,
                        speed_mps: *speed_mps,
                    },
                );
            }
            SceneCommand::CancelNavigation { actor } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                self.active_nav.remove(actor);
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.snapshot.velocity = [0.0, 0.0, 0.0];
                }
            }
            SceneCommand::SwapVariation {
                actor,
                slot,
                drawable,
                texture,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                let mut cur_wearables = WearableFlags::empty();
                let mut cur_outfit = 0u64;
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    let mix = ((*slot as u64) << 48)
                        ^ (((*drawable as u32) as u64) << 16)
                        ^ (*texture as u32) as u64;
                    a.snapshot.outfit_hash = a.snapshot.outfit_hash.rotate_left(7) ^ mix;
                    cur_wearables = a.snapshot.wearables;
                    cur_outfit = a.snapshot.outfit_hash;
                }
                self.recompute_player_bolo_confidence(*actor, cur_wearables, cur_outfit);
            }
            SceneCommand::SetGarmentState {
                actor,
                slot,
                state,
                drawable,
                texture,
                thickness_mm,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.garment_states
                        .insert(*slot, (*state, *drawable, *texture, *thickness_mm));
                }
            }
            SceneCommand::ApplyGarmentAction {
                actor,
                slot_id,
                state_id,
                action,
                thickness_mm,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.garment_actions
                        .insert(*slot_id, (*state_id, *action, *thickness_mm));
                    if let GarmentActionKind::ComponentSwap {
                        drawable_id,
                        texture_id,
                        ..
                    } = *action
                    {
                        a.garment_states.insert(
                            *slot_id,
                            (*state_id, drawable_id, texture_id, *thickness_mm),
                        );
                    }
                }
            }
            SceneCommand::ResetActorCloth { actor } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.cloth_reset_count = a.cloth_reset_count.saturating_add(1);
                }
            }
            SceneCommand::InjectClothColliders {
                target_actor,
                source_actor,
                capsules,
            } => {
                if !self.is_valid_actor(*target_actor) || !self.is_valid_actor(*source_actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&target_actor.raw) {
                    a.cloth_colliders = Some(capsules.clone());
                }
            }
            SceneCommand::SetWearableProp {
                actor,
                wearable,
                equipped,
                prop_hash,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                let mut cur_wearables = WearableFlags::empty();
                let mut cur_outfit = 0u64;
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    if *equipped {
                        a.snapshot.wearables.insert(*wearable);
                    } else {
                        a.snapshot.wearables.remove(*wearable);
                    }
                    if wearable.contains(WearableFlags::MASK) {
                        a.snapshot.flags.set(
                            ActorStateFlags::MASKED,
                            a.snapshot.wearables.contains(WearableFlags::MASK),
                        );
                    }
                    if *prop_hash != 0 {
                        a.snapshot.outfit_hash ^= *prop_hash;
                    }
                    cur_wearables = a.snapshot.wearables;
                    cur_outfit = a.snapshot.outfit_hash;
                }
                self.recompute_player_bolo_confidence(*actor, cur_wearables, cur_outfit);
            }
            SceneCommand::SetLethalInterception {
                actor,
                enabled,
                floor_health_norm,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if *enabled {
                    self.lethal_intercept_actors
                        .insert(*actor, floor_health_norm.clamp(0.01, 1.0));
                } else {
                    self.lethal_intercept_actors.remove(actor);
                }
            }
            SceneCommand::SetBidirectionalPacify {
                a,
                b,
                pacified,
                clear_combat,
            } => {
                if !self.is_valid_actor(*a) || !self.is_valid_actor(*b) {
                    *dropped += 1;
                    return;
                }
                let pair = Self::canonical_pair(*a, *b);
                if *pacified {
                    self.pacified_pairs.insert(pair);
                    if *clear_combat {
                        if let Some(act_a) = self.actors.get_mut(&a.raw) {
                            act_a.snapshot.flags.remove(ActorStateFlags::IN_COMBAT);
                        }
                        if let Some(act_b) = self.actors.get_mut(&b.raw) {
                            act_b.snapshot.flags.remove(ActorStateFlags::IN_COMBAT);
                        }
                    }
                } else {
                    self.pacified_pairs.remove(&pair);
                }
            }
            SceneCommand::Ped(ped_cmd) => match ped_cmd {
                PedCommand::GiveWeapon {
                    ped,
                    weapon_hash,
                    ammo,
                    equip_now,
                } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ped_weapons
                        .entry(*ped)
                        .or_default()
                        .push((*weapon_hash, (*ammo).max(0)));
                    if *equip_now {
                        if let Some(a) = self.actors.get_mut(&ped.raw) {
                            a.snapshot.active_weapon_hash = *weapon_hash;
                        }
                    }
                }
                PedCommand::RemoveAllWeapons { ped } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.ped_weapons.remove(ped);
                    if let Some(a) = self.actors.get_mut(&ped.raw) {
                        a.snapshot.active_weapon_hash = 0;
                    }
                }
                PedCommand::SetWantedLevel { level } => {
                    self.wanted_level = *level;
                }
                PedCommand::ClearPedTasks { ped, .. } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.active_nav.remove(ped);
                    self.direct_clips.remove(ped);
                }
                PedCommand::SetRagdoll { ped, duration_ms, .. } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    if let Some(a) = self.actors.get_mut(&ped.raw) {
                        a.snapshot
                            .flags
                            .set(ActorStateFlags::RAGDOLL, *duration_ms != 0);
                    }
                }
                PedCommand::SetCoreMeter {
                    ped,
                    core_index,
                    value,
                } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    let clamped = value.clamp(0.0, 1.0);
                    self.core_meters.insert((*ped, *core_index), clamped);
                    if let Some(a) = self.actors.get_mut(&ped.raw) {
                        if *core_index == 0 {
                            a.snapshot.health_norm = clamped;
                        } else if *core_index == 1 {
                            a.snapshot.stamina_norm = clamped;
                        }
                    }
                }
                PedCommand::FollowEntity {
                    ped,
                    target,
                    min_dist_m,
                    max_dist_m,
                } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.active_ai_packages.insert(
                        *ped,
                        MockAiPackageTask::FollowEntity {
                            target: *target,
                            min_dist_m: *min_dist_m,
                            max_dist_m: *max_dist_m,
                        },
                    );
                }
                PedCommand::GuardPosition {
                    ped,
                    anchor_pos,
                    radius_m,
                    engage_hostiles,
                } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.active_ai_packages.insert(
                        *ped,
                        MockAiPackageTask::GuardPosition {
                            anchor_pos: *anchor_pos,
                            radius_m: *radius_m,
                            engage_hostiles: *engage_hostiles,
                        },
                    );
                }
                PedCommand::SandboxScenario {
                    ped,
                    anchor_pos,
                    radius_m,
                    scenario_hash,
                } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    self.active_ai_packages.insert(
                        *ped,
                        MockAiPackageTask::SandboxScenario {
                            anchor_pos: *anchor_pos,
                            radius_m: *radius_m,
                            scenario_hash: *scenario_hash,
                        },
                    );
                }
                PedCommand::ExitVehicle { ped, vehicle, .. } => {
                    if !self.is_valid_actor(*ped) {
                        *dropped += 1;
                        return;
                    }
                    if let Some(a) = self.actors.get_mut(&ped.raw) {
                        a.snapshot.vehicle_handle = None;
                        a.snapshot.vehicle_seat = None;
                    }
                    if let Some(v) = self.vehicles.get_mut(&vehicle.raw) {
                        v.occupants.retain(|(_, h)| *h != *ped);
                    }
                }
                PedCommand::ApplyImpulse {
                    actor,
                    impulse_ns,
                    bone_id,
                } => {
                    if !self.is_valid_actor(*actor) {
                        *dropped += 1;
                        return;
                    }
                    self.applied_impulses.push((*actor, *impulse_ns, *bone_id));
                }
                PedCommand::EmitShockingEvent {
                    event_type_hash,
                    world_pos,
                    radius_m,
                    source_actor,
                } => {
                    self.emitted_shocking_events.push((
                        *event_type_hash,
                        *world_pos,
                        *radius_m,
                        *source_actor,
                    ));
                }
                PedCommand::InstructReaction {
                    actor,
                    reaction_hash,
                    target,
                } => {
                    if !self.is_valid_actor(*actor) {
                        *dropped += 1;
                        return;
                    }
                    self.instructed_reactions
                        .push((*actor, *reaction_hash, *target));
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
                ..
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                self.active_props.insert((*actor, *scene, *prop_model_hash));
            }
            SceneCommand::DetachProp {
                actor,
                scene,
                prop_model_hash,
            } => {
                self.active_props.remove(&(*actor, *scene, *prop_model_hash));
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                }
            }
            SceneCommand::SetActorRootTransform {
                actor,
                position,
                rotation,
                ..
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.snapshot.root = TransformPod {
                        position: *position,
                        rotation: *rotation,
                    };
                }
            }
            SceneCommand::Entity(ent_cmd) => match ent_cmd {
                EntityCommand::SetHealth { entity, health } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    let norm = (*health / 100.0).clamp(0.0, 1.0);
                    if let Some(a) = self.actors.get_mut(&entity.raw) {
                        a.snapshot.health_norm = norm;
                        a.snapshot.flags.set(ActorStateFlags::DEAD, norm <= 0.0);
                    } else if let Some(v) = self.vehicles.get_mut(&entity.raw) {
                        v.health_norm = norm;
                    }
                }
                EntityCommand::SetInvincible { entity, invincible } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    if *invincible {
                        self.invincible_entities.insert(*entity);
                    } else {
                        self.invincible_entities.remove(entity);
                    }
                }
                EntityCommand::SetFrozen { entity, frozen } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    if *frozen {
                        self.frozen_entities.insert(*entity);
                    } else {
                        self.frozen_entities.remove(entity);
                    }
                }
                EntityCommand::SetVisible {
                    entity, visible, ..
                } => {
                    if !self.is_valid_entity(*entity) {
                        *dropped += 1;
                        return;
                    }
                    if *visible {
                        self.invisible_entities.remove(entity);
                    } else {
                        self.invisible_entities.insert(*entity);
                    }
                }
                EntityCommand::DeleteEntity { entity } => {
                    if self.despawn_actor(*entity) {
                        self.ped_weapons.remove(entity);
                        self.direct_clips.remove(entity);
                        self.invincible_entities.remove(entity);
                        self.frozen_entities.remove(entity);
                        self.invisible_entities.remove(entity);
                    } else if self.is_valid_vehicle(*entity) {
                        self.vehicles.remove(&entity.raw);
                        self.invincible_entities.remove(entity);
                        self.frozen_entities.remove(entity);
                        self.invisible_entities.remove(entity);
                    } else {
                        *dropped += 1;
                    }
                }
            },
            _ => {}
        }
    }

    fn exec_vehicle_domain(&mut self, tick: TickId, cmd: &SceneCommand, dropped: &mut u32) {
        if let SceneCommand::Vehicle(veh_cmd) = cmd {
            match veh_cmd {
                VehicleCommand::SpawnVehicle {
                    model_hash,
                    model_name,
                    position,
                    heading_deg,
                } => {
                    let _ = self.stream_ledger.request(
                        StreamResourceKind::Model,
                        u64::from(*model_hash),
                        model_name.as_deref(),
                        tick,
                    );
                    self.stream_ledger.set_status(
                        StreamResourceKind::Model,
                        u64::from(*model_hash),
                        StreamResourceStatus::Loaded,
                    );
                    let half_yaw = heading_deg.to_radians() * 0.5;
                    let handle = self.spawn_vehicle(
                        u64::from(*model_hash),
                        0,
                        TransformPod {
                            position: *position,
                            rotation: [0.0, 0.0, half_yaw.sin(), half_yaw.cos()],
                        },
                        4,
                    );
                    let _ = self
                        .stream_ledger
                        .release(StreamResourceKind::Model, u64::from(*model_hash));
                    let _ = handle;
                }
                VehicleCommand::RepairVehicle { vehicle } => {
                    if !self.is_valid_vehicle(*vehicle) {
                        *dropped += 1;
                        return;
                    }
                    if let Some(v) = self.vehicles.get_mut(&vehicle.raw) {
                        v.health_norm = 1.0;
                    }
                }
                VehicleCommand::SetVehicleEngineOn { vehicle, on, .. } => {
                    if !self.is_valid_vehicle(*vehicle) {
                        *dropped += 1;
                        return;
                    }
                    if let Some(v) = self.vehicles.get_mut(&vehicle.raw) {
                        v.engine_running = *on;
                    }
                }
                VehicleCommand::WarpPedIntoVehicle {
                    ped,
                    vehicle,
                    seat_index,
                } => {
                    if !self.is_valid_actor(*ped) || !self.is_valid_vehicle(*vehicle) {
                        *dropped += 1;
                        return;
                    }
                    let seat = (*seat_index).clamp(i8::MIN as i32, i8::MAX as i32) as i8;
                    if let Some(a) = self.actors.get_mut(&ped.raw) {
                        a.snapshot.vehicle_handle = Some(*vehicle);
                        a.snapshot.vehicle_seat = Some(seat);
                    }
                    if let Some(v) = self.vehicles.get_mut(&vehicle.raw) {
                        v.occupants.retain(|(_, h)| *h != *ped);
                        v.occupants.push((seat, *ped));
                    }
                }
            }
        }
    }

    fn exec_economy_domain(&mut self, cmd: &SceneCommand) {
        if let SceneCommand::Economy(econ) = cmd {
            match econ {
                EconomyCommand::AdjustCashCents { delta_cents } => {
                    self.player_cash_cents = self.player_cash_cents.saturating_add(*delta_cents);
                }
                EconomyCommand::AdjustWorldReputation { delta } => {
                    self.world_reputation = self.world_reputation.saturating_add(*delta).clamp(-320, 320);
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
            SceneCommand::SetCinematicCamera { scene, .. } => {
                if self
                    .cleared_camera_ticks
                    .get(scene)
                    .is_some_and(|&cleared_tick| issued_tick <= cleared_tick)
                {
                    *dropped += 1;
                    return;
                }
                self.active_cameras.insert(*scene);
            }
            SceneCommand::ClearCinematicCamera { scene, .. } => {
                self.active_cameras.remove(scene);
                self.cleared_camera_ticks
                    .entry(*scene)
                    .and_modify(|prev| *prev = (*prev).max(issued_tick))
                    .or_insert(issued_tick);
            }
            SceneCommand::SetFirstPersonHeadVisibility {
                actor,
                visible,
                near_clip_m,
            } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                    return;
                }
                if let Some(a) = self.actors.get_mut(&actor.raw) {
                    a.head_visibility = Some((*visible, *near_clip_m));
                }
            }
            SceneCommand::SuppressGameControls { all, action_hashes } => {
                self.last_control_suppression = Some((*all, action_hashes.clone()));
            }
            SceneCommand::CameraInput(cam_cmd) => match cam_cmd {
                CameraInputCommand::EnableFreeCam {
                    enabled,
                    position,
                    rotation_deg,
                    fov_deg,
                } => {
                    if *enabled {
                        self.freecam_state = Some((true, *position, *rotation_deg, *fov_deg));
                    } else {
                        self.freecam_state = None;
                    }
                }
                CameraInputCommand::UpdateFreeCamPose {
                    position,
                    rotation_deg,
                    fov_deg,
                } => {
                    self.freecam_state = Some((true, *position, *rotation_deg, *fov_deg));
                }
                CameraInputCommand::SetTimeScale { scale } => {
                    self.time_scale = scale.clamp(0.0, 4.0);
                }
            },
            _ => {}
        }
    }

    fn exec_world_fx_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::TriggerAudioCue { actor, .. } => {
                if !self.is_valid_actor(*actor) {
                    *dropped += 1;
                }
            }
            SceneCommand::WorldFx(fx_cmd) => match fx_cmd {
                WorldFxCommand::SetWeather { weather_hash } => {
                    self.weather_hash = u64::from(*weather_hash);
                }
                WorldFxCommand::SetClockTime {
                    hour,
                    minute,
                    second,
                } => {
                    let h = (*hour % 24) as u32;
                    let m = (*minute % 60) as u32;
                    let s = (*second % 60) as u32;
                    self.time_of_day_sec = h * 3600 + m * 60 + s;
                }
                WorldFxCommand::TriggerScreenEffect {
                    name,
                    duration_ms,
                    looped,
                } => {
                    self.active_screen_effects
                        .insert(name.clone(), (*duration_ms, *looped));
                }
                WorldFxCommand::StopScreenEffect { name } => {
                    self.active_screen_effects.remove(name);
                }
                WorldFxCommand::SetBlip {
                    blip_id,
                    position,
                    target_entity,
                    sprite,
                    color,
                    label,
                } => {
                    self.active_blips.insert(
                        *blip_id,
                        MockBlip {
                            blip_id: *blip_id,
                            position: *position,
                            target_entity: *target_entity,
                            sprite: *sprite,
                            color: *color,
                            label: label.clone(),
                        },
                    );
                }
                WorldFxCommand::RemoveBlip { blip_id } => {
                    self.active_blips.remove(blip_id);
                }
                WorldFxCommand::SetDoorLocked { door_hash, locked } => {
                    self.door_locks.insert(*door_hash, *locked);
                }
            },
            _ => {}
        }
    }

    fn exec_events_domain(&mut self, tick: TickId, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::TriggerNativeWitnessAlert {
                witness, subject, ..
            } => {
                if !self.is_valid_actor(*witness) || !self.is_valid_actor(*subject) {
                    *dropped += 1;
                }
            }
            SceneCommand::InjectGameEvent {
                event_hash,
                source_actor,
                target_actor,
                world_pos,
                radius_m,
            } => {
                if source_actor.is_some_and(|a| !self.is_valid_actor(a))
                    || target_actor.is_some_and(|a| !self.is_valid_actor(a))
                {
                    *dropped += 1;
                    return;
                }
                self.injected_events.push((
                    *event_hash,
                    *source_actor,
                    *target_actor,
                    *world_pos,
                    *radius_m,
                ));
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
                    EventInterceptionDecision::Allow => self.inbound_events.push(ev),
                    EventInterceptionDecision::Rewrite(rw) => self.inbound_events.push(rw),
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

    fn exec_native_domain(&mut self, tick: TickId, cmd: &SceneCommand) {
        if let SceneCommand::Native(nat_cmd) = cmd {
            match nat_cmd {
                NativeCommand::InvokeRaw { hash, args } => {
                    self.raw_native_calls.push((*hash, args.clone()));
                }
                NativeCommand::RegisterAnimNames {
                    dict_names,
                    clip_names,
                } => {
                    for (hash, name) in dict_names {
                        self.anim_dict_names.insert(*hash, name.clone());
                        self.stream_ledger.register_name(
                            StreamResourceKind::AnimDict,
                            *hash,
                            name.clone(),
                        );
                    }
                    for (hash, name) in clip_names {
                        self.anim_clip_names.insert(*hash, name.clone());
                    }
                }
                NativeCommand::RegisterPropNames { prop_names } => {
                    for (hash, name) in prop_names {
                        self.stream_ledger.register_name(
                            StreamResourceKind::Model,
                            *hash,
                            name.clone(),
                        );
                    }
                }
                NativeCommand::RequestStreamAsset { kind, hash, name } => {
                    let newly = self.stream_ledger.request(*kind, *hash, name.as_deref(), tick);
                    if newly {
                        self.stream_countdowns.insert(
                            StreamResourceKey {
                                kind: *kind,
                                hash: *hash,
                            },
                            self.streaming_delay_ticks,
                        );
                        if *kind == StreamResourceKind::AnimDict {
                            let entry = self
                                .dict_streaming
                                .entry(*hash)
                                .or_insert((0, self.streaming_delay_ticks));
                            entry.0 += 1;
                        }
                    }
                }
                NativeCommand::ReleaseStreamAsset { kind, hash } => {
                    if *kind == StreamResourceKind::AnimDict {
                        if let Some((refs, _)) = self.dict_streaming.get_mut(hash) {
                            *refs = refs.saturating_sub(1);
                            if *refs == 0 {
                                self.dict_streaming.remove(hash);
                            }
                        }
                    }
                    if self.stream_ledger.release(*kind, *hash) {
                        self.stream_countdowns.remove(&StreamResourceKey {
                            kind: *kind,
                            hash: *hash,
                        });
                    }
                }
            }
        }
    }

    fn exec_menu_ui_domain(&mut self, cmd: &SceneCommand, dropped: &mut u32) {
        match cmd {
            SceneCommand::SyncNativePrompt {
                prompt_id,
                label,
                target_entity,
                visible,
                enabled,
                ..
            } => {
                if target_entity.is_some_and(|e| !self.is_valid_actor(e)) {
                    *dropped += 1;
                    return;
                }
                if !self.live_caps.contains(Capability::NativePrompt) {
                    return;
                }
                self.active_native_prompts.insert(
                    *prompt_id,
                    (label.clone(), *visible, *enabled, *target_entity),
                );
            }
            SceneCommand::RemoveNativePrompt { prompt_id } => {
                self.active_native_prompts.remove(prompt_id);
            }
            SceneCommand::MenuUi(MenuUiCommand::ApplyDatabindingOp {
                op,
                path,
                value_str,
                value_bool,
                value_i32,
            }) => {
                self.databinding_log.push((
                    op.clone(),
                    path.clone(),
                    value_str.clone(),
                    *value_bool,
                    *value_i32,
                ));
            }
            _ => {}
        }
    }
}

/// Solve MockBridge FK bone transforms while normalizing canonical rest-relative `SKEL_Pelvis`
/// translations (`-1.20 < z < 0.45 m`) by `rest_pelvis_z` + proportional leg scale, matching
/// `backlot_stage::pose_eval` and `grounding` so `.bclip` actors never evaluate underground.
/// Shared-origin layers instead preserve root and pelvis deltas in physical metres.
fn solve_mock_fk_bones(
    root: TransformPod,
    skel: SkeletonMetrics,
    map: &BTreeMap<InternedId, (bool, f32, Vec<BonePoseOverride>)>,
) -> Vec<(u16, TransformPod)> {
    solve_mock_fk_bones_filtered(root, skel, map, None)
}

fn solve_mock_pre_ik_fk_bones(
    root: TransformPod,
    skel: SkeletonMetrics,
    map: &BTreeMap<InternedId, (bool, f32, Vec<BonePoseOverride>)>,
    layer_clips: &BTreeMap<InternedId, InternedId>,
) -> Vec<(u16, TransformPod)> {
    solve_mock_fk_bones_filtered(root, skel, map, Some(layer_clips))
}

fn solve_mock_fk_bones_filtered(
    root: TransformPod,
    skel: SkeletonMetrics,
    map: &BTreeMap<InternedId, (bool, f32, Vec<BonePoseOverride>)>,
    exclude_closed_loop_clips: Option<&BTreeMap<InternedId, InternedId>>,
) -> Vec<(u16, TransformPod)> {
    let rest_pelvis_z = skel.pelvis_height_mm as f32 / 1000.0;
    let avg_pelvis_z =
        (SkeletonMetrics::preset_average().pelvis_height_mm as f32 / 1000.0).max(0.001);
    let pelvis_scale = (rest_pelvis_z / avg_pelvis_z).clamp(0.5, 1.8);

    let mut owned: Vec<(Vec<BonePoseOverride>, bool, f32)> = Vec::with_capacity(map.len());
    // Deterministic 3-pass ordering matching `backlot-native`:
    // pass 0 = non-additive base `.bclip` / partial override layers
    // pass 1 = non-additive `PRE_EXPR_IK` layer (strictly after base `.bclip`)
    // pass 2 = additive layers
    for pass in 0u8..3 {
        let pass_additive = pass == 2;
        for (mask_hash, (additive, weight, overrides)) in map {
            if *additive != pass_additive {
                continue;
            }
            let is_pre_expr_mask = *mask_hash == crate::types::PRE_EXPR_IK_MASK_HASH;
            if pass == 0 && is_pre_expr_mask {
                continue;
            }
            if pass == 1 && !is_pre_expr_mask {
                continue;
            }
            if let Some(clips) = exclude_closed_loop_clips {
                if let Some(&clip_hash) = clips.get(mask_hash) {
                    if crate::types::is_closed_loop_procedural_clip_hash(clip_hash)
                        || crate::types::is_pre_expr_ik_clip_hash(clip_hash)
                    {
                        continue;
                    }
                }
            }
            if !*additive {
                let mut adjusted = Vec::with_capacity(overrides.len());
                let shared_origin = *mask_hash == crate::hash_canonical_str("shared_origin_full_body");
                for ov in overrides {
                    if shared_origin {
                        // Mirror the native shared layer. Child offsets include authored bind
                        // lengths, so inherit the actor's lengths while retaining rotations.
                        let mut a = *ov;
                        a.local_translation = ov.local_translation
                            .filter(|t| t.iter().all(|v| v.is_finite()))
                            .and_then(|[x, y, z]| match ov.bone_id {
                                crate::bones::SKEL_ROOT => Some([x, y, z]),
                                SKEL_PELVIS => Some([x, y, rest_pelvis_z + z]),
                                _ => None,
                            });
                        adjusted.push(a);
                        continue;
                    }
                    if ov.bone_id == crate::bones::SKEL_PELVIS {
                        if let Some(t) = ov.local_translation {
                            if t[2].is_finite() && t[2] < 0.45 && t[2] > -1.20 {
                                let mut a = *ov;
                                a.local_translation = Some([
                                    t[0] * pelvis_scale,
                                    t[1] * pelvis_scale,
                                    rest_pelvis_z + t[2] * pelvis_scale,
                                ]);
                                adjusted.push(a);
                                continue;
                            }
                        }
                    }
                    adjusted.push(*ov);
                }
                owned.push((adjusted, false, *weight));
            } else {
                owned.push((overrides.clone(), true, *weight));
            }
        }
    }
    let refs: Vec<(&[BonePoseOverride], bool, f32)> = owned
        .iter()
        .map(|(v, add, w)| (v.as_slice(), *add, *w))
        .collect();
    solve_fk_world_bones_layered(root, skel, &refs)
}

fn resolve_mock_test_actor_preset(preset_id: &str) -> Result<(u64, SkeletonMetrics), &'static str> {
    match preset_id.trim().to_ascii_lowercase().as_str() {
        "female_default" => Ok((u64::from(joaat("mock_preset:female_default")), SkeletonMetrics::preset_average())),
        "male_default" => Ok((u64::from(joaat("mock_preset:male_default")), SkeletonMetrics::preset_average())),
        "female_heavy" => Ok((u64::from(joaat("mock_preset:female_heavy")), SkeletonMetrics::preset_heavy())),
        "male_heavy" => Ok((u64::from(joaat("mock_preset:male_heavy")), SkeletonMetrics::preset_heavy())),
        "male_broad" => Ok((u64::from(joaat("mock_preset:male_broad")), SkeletonMetrics::preset_muscular())),
        "female_slender" => Ok((u64::from(joaat("mock_preset:female_slender")), SkeletonMetrics::preset_5ft0())),
        _ => Err("Unknown actor preset"),
    }
}

impl MockBridge {
    /// Last outfit preset applied when spawning a temporary test actor via `MockBridge::test_actor`.
    pub fn test_actor_outfit_preset(&self) -> Option<i32> {
        self.test_actor_outfit
    }

    /// Stored deterministic bench stage anchor, if captured or set via `reset_bench_stage`.
    pub fn bench_stage_anchor(&self) -> Option<BenchStageAnchor> {
        self.bench_stage_anchor
    }
}

impl GameBridge for MockBridge {
    fn has_pending_scene_releases(&self) -> bool {
        self.pending_scene_releases
    }

    fn test_actor(&mut self, command: TestActorCommand) -> Result<TestActorStatus, &'static str> {
        use TestActorCommand::*;
        if let Some((handle, owner, model)) = self.test_actor {
            if !self.is_valid_actor(handle) || self.player_handle == handle
                || self.resolve_actor_native_binding(handle) != Some((owner, model))
                || self.actors[&handle.raw].snapshot.archetype_hash != model
            {
                self.test_actor = None;
                self.test_actor_outfit = None;
                return Ok(TestActorStatus::Empty);
            }
            return match command {
                Poll => Ok(TestActorStatus::Ready(handle)),
                Remove => {
                    self.despawn_actor(handle);
                    self.native_bindings.remove(&handle.raw);
                    self.ai_locked_actors.remove(&handle);
                    self.test_actor = None;
                    self.test_actor_outfit = None;
                    Ok(TestActorStatus::Empty)
                }
                _ => Err("Remove current actor first"),
            };
        }
        let preset = match command {
            SpawnFemale => TestActorPreset::new("female_default"),
            SpawnMale => TestActorPreset::new("male_default"),
            SpawnPreset(p) => p,
            Poll | Remove => return Ok(TestActorStatus::Empty),
        };
        if preset.outfit_preset < 0 {
            return Err("Invalid outfit preset");
        }
        let (model, skel) = resolve_mock_test_actor_preset(&preset.preset_id)?;
        let dist = preset.clamped_distance_m();
        if preset.lock_player_stage {
            self.reset_bench_stage(None, None)?;
        }
        let player_root = self
            .actors
            .get(&self.player_handle.raw)
            .ok_or("No player")?
            .snapshot
            .root;
        let player_yaw = glam::Quat::from_array(player_root.rotation)
            .to_euler(glam::EulerRot::ZYX)
            .0;
        let (sin_yaw, cos_yaw) = player_yaw.sin_cos();
        let mut root = player_root;
        root.position[0] += dist * sin_yaw;
        root.position[1] -= dist * cos_yaw;
        root.rotation = glam::Quat::from_rotation_z(player_yaw + std::f32::consts::PI).to_array();
        let handle = self.spawn_actor(model, root, skel, false);
        let owner = 0x10000 + u64::from(handle.raw);
        self.set_actor_native_binding(handle, owner, model);
        self.ai_locked_actors.insert(handle);
        let a = self.actors.get_mut(&handle.raw).expect("just spawned");
        a.snapshot.archetype_hash = model;
        a.snapshot.flags.insert(ActorStateFlags::BONES_LIVE_WORLD_SPACE | ActorStateFlags::BONES_CANONICAL_ROTATIONS);
        let outfit_offset = preset.outfit_preset as u32;
        let mut outfit = ExactOutfit { model, count: 2, ..Default::default() };
        for (i, entry) in outfit.components[..2].iter_mut().enumerate() {
            entry.component_hash = 100 + outfit_offset * 10 + i as u32;
            entry.category_hash = 1 + i as u32;
            entry.wearable_state_hash = 17;
            entry.layer_order = i as u16;
        }
        a.exact_outfit = Some((owner, outfit));
        self.test_actor = Some((handle, owner, model));
        self.test_actor_outfit = Some(preset.outfit_preset);
        Ok(TestActorStatus::Ready(handle))
    }

    fn reset_bench_stage(
        &mut self,
        anchor_pos: Option<[f32; 3]>,
        anchor_heading_deg: Option<f32>,
    ) -> Result<BenchStageAnchor, &'static str> {
        if let Some(pos) = anchor_pos {
            if !pos.iter().all(|v| v.is_finite()) {
                return Err("Invalid stage anchor position");
            }
        }
        if let Some(heading) = anchor_heading_deg {
            if !heading.is_finite() {
                return Err("Invalid stage anchor heading");
            }
        }
        let player_root = self
            .actors
            .get(&self.player_handle.raw)
            .ok_or("No player")?
            .snapshot
            .root;
        let current_heading = glam::Quat::from_array(player_root.rotation)
            .to_euler(glam::EulerRot::ZYX)
            .0
            .to_degrees()
            .rem_euclid(360.0);
        let anchor = match (anchor_pos, anchor_heading_deg) {
            (Some(pos), Some(h)) => BenchStageAnchor {
                pos,
                heading_deg: h.rem_euclid(360.0),
            },
            (Some(pos), None) => BenchStageAnchor {
                pos,
                heading_deg: self
                    .bench_stage_anchor
                    .map_or(current_heading, |a| a.heading_deg),
            },
            (None, Some(h)) => BenchStageAnchor {
                pos: self
                    .bench_stage_anchor
                    .map_or(player_root.position, |a| a.pos),
                heading_deg: h.rem_euclid(360.0),
            },
            (None, None) => self.bench_stage_anchor.unwrap_or(BenchStageAnchor {
                pos: player_root.position,
                heading_deg: current_heading,
            }),
        };
        self.bench_stage_anchor = Some(anchor);
        if let Some(player) = self.actors.get_mut(&self.player_handle.raw) {
            player.snapshot.root.position = anchor.pos;
            player.snapshot.root.rotation =
                glam::Quat::from_rotation_z(anchor.heading_deg.to_radians()).to_array();
            player.bones = default_biped_bones(player.snapshot.root, player.snapshot.skeleton);
            player.pre_ik_bones = player.bones.clone();
        }
        Ok(anchor)
    }

    fn capture_exact_outfit(&self, actor: EntityHandle) -> Option<(u64, ExactOutfit)> {
        self.actors.get(&actor.raw).filter(|a| a.snapshot.handle == actor)?.exact_outfit.clone()
    }

    fn probe_outfit_capture(&self, actor: EntityHandle, safe: bool) -> Result<usize, &'static str> {
        if !safe {
            return Err("unsafe");
        }
        self.capture_exact_outfit(actor).map(|(_, snapshot)| snapshot.count).ok_or("unavailable")
    }

    // In fixtures 1 and 3 are supported garments and 2 is the protected base.
    fn fitting_clothing_count(&self, actor: EntityHandle, owner: u64) -> Option<usize> {
        let (id, outfit) = self.capture_exact_outfit(actor)?;
        let layers = outfit.components.get(..outfit.count)?;
        if owner == 0 || owner != id || outfit.model == 0
            || !layers.iter().any(|e| e.category_hash == 2)
            || layers.iter().any(|e| {
                e.component_hash == 0 || e.wearable_state_hash == 0 || !(1..=3).contains(&e.category_hash)
            })
        {
            return None;
        }
        Some(layers.iter().filter(|e| e.category_hash != 2).count())
    }

    fn remove_fitting_clothing(
        &mut self,
        actor: EntityHandle,
        owner: u64,
        original: &ExactOutfit,
    ) -> bool {
        if !matches!(self.fitting_clothing_count(actor, owner), Some(1..)) {
            return false;
        }
        let Some((_, outfit)) = self.actors.get_mut(&actor.raw)
            .and_then(|a| a.exact_outfit.as_mut())
            .filter(|(id, current)| *id == owner && current == original) else { return false };
        outfit.count = 0;
        for layer in &original.components[..original.count] {
            if layer.category_hash == 2 {
                outfit.components[outfit.count] = *layer;
                outfit.count += 1;
            }
        }
        outfit.components[outfit.count..].fill(Default::default());
        true
    }

    fn exact_coat_ready(&self, actor: EntityHandle, owner: u64) -> bool {
        self.actors.get(&actor.raw)
            .filter(|a| a.snapshot.handle == actor)
            .and_then(|a| a.exact_outfit.as_ref())
            .filter(|(id, outfit)| *id == owner && outfit.count > 1)
            .and_then(|(_, outfit)| outfit.components.get(..outfit.count))
            .is_some_and(|entries| entries.iter().filter(|e| e.category_hash == 1).count() == 1)
    }

    fn remove_exact_coat(&mut self, actor: EntityHandle, owner: u64) -> bool {
        if !self.exact_coat_ready(actor, owner) {
            return false;
        }
        let Some((_, outfit)) = self.actors.get_mut(&actor.raw)
            .filter(|a| a.snapshot.handle == actor)
            .and_then(|a| a.exact_outfit.as_mut())
            .filter(|(id, _)| *id == owner) else { return false };
        let Some(entries) = outfit.components.get_mut(..outfit.count) else { return false };
        let Some(index) = entries.iter().position(|e| e.category_hash == 1) else { return false };
        entries[index..].rotate_left(1);
        outfit.count -= 1;
        outfit.components[outfit.count] = Default::default();
        true
    }

    fn restore_exact_outfit(&mut self, actor: EntityHandle, owner: u64, outfit: &ExactOutfit) -> bool {
        let Some(a) = self.actors.get_mut(&actor.raw).filter(|a| a.snapshot.handle == actor) else {
            return false;
        };
        let Some((_, current)) = a.exact_outfit.as_mut().filter(|(id, o)| *id == owner && o.model == outfit.model) else {
            return false;
        };
        if a.restore_failures > 0 {
            a.restore_failures -= 1;
            return false;
        }
        current.clone_from(outfit);
        true
    }

    fn register_tpose_clip(&mut self, clip_hash: InternedId) {
        self.tpose_clip_hashes.insert(clip_hash);
    }

    fn capabilities(&self) -> BridgeCapabilities {
        BridgeCapabilities {
            supports_additive_bone_masks: true,
            supports_two_bone_ik: true,
            supports_continuous_euphoria: true,
            supports_scaleform_hud: false,
            live: self.live_caps,
        }
    }

    fn take_op_report(&mut self) -> OpReport {
        self.op_report.take()
    }

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
        // Advance simulated streaming countdowns deterministically each tick.
        for (&dict, (_refs, remaining)) in &mut self.dict_streaming {
            if *remaining > 0 {
                *remaining -= 1;
            }
            self.stream_ledger.set_status(
                StreamResourceKind::AnimDict,
                dict,
                if *remaining == 0 {
                    StreamResourceStatus::Loaded
                } else {
                    StreamResourceStatus::Loading
                },
            );
        }
        for (&key, remaining) in &mut self.stream_countdowns {
            if *remaining > 0 {
                *remaining -= 1;
            }
            if *remaining == 0 {
                self.stream_ledger
                    .set_status(key.kind, key.hash, StreamResourceStatus::Loaded);
            }
        }

        // Advance active Stage 1 locomotion goals deterministically.
        let dt = self.fixed_dt_sec;
        let mut arrived = Vec::new();
        for (&handle, goal) in &self.active_nav {
            if let Some(actor) = self.actors.get_mut(&handle.raw) {
                if actor.snapshot.handle.gen != handle.gen {
                    arrived.push(handle);
                    continue;
                }
                let pos = actor.snapshot.root.position;
                let dx = goal.target_world[0] - pos[0];
                let dy = goal.target_world[1] - pos[1];
                let dist = dx.hypot(dy);
                if dist <= goal.stop_radius_m.max(0.02) {
                    actor.snapshot.velocity = [0.0, 0.0, 0.0];
                    arrived.push(handle);
                } else {
                    let step = (goal.speed_mps * dt).min(dist);
                    let ux = dx / dist;
                    let uy = dy / dist;
                    let step_x = ux * step;
                    let step_y = uy * step;
                    actor.snapshot.root.position[0] += step_x;
                    actor.snapshot.root.position[1] += step_y;
                    for (_, tf) in &mut actor.bones {
                        tf.position[0] += step_x;
                        tf.position[1] += step_y;
                    }
                    actor.snapshot.velocity = [ux * goal.speed_mps, uy * goal.speed_mps, 0.0];
                }
            } else {
                arrived.push(handle);
            }
        }
        for handle in arrived {
            self.active_nav.remove(&handle);
        }

        out.clear_in_place();
        out.tick = tick;
        out.delta_sec = self.fixed_dt_sec;
        out.sim_time_sec = (tick as f64) * (self.fixed_dt_sec as f64);
        self.game_clock_sec += self.fixed_dt_sec as f64;
        out.game_clock_sec = self.game_clock_sec;
        out.player_handle = self.player_handle;
        out.lock_on_target = self.lock_on_target;
        out.wanted_level = self.wanted_level;
        out.world_reputation = self.world_reputation;
        out.player_cash_cents = self.player_cash_cents;
        out.weather_hash = self.weather_hash;
        out.time_of_day_sec = self.time_of_day_sec;
        out.police_bolo = self.police_bolo;
        out.environment = self.environment;
        if out.environment.weather_hash == 0 {
            out.environment.weather_hash = self.weather_hash;
        }
        if out.environment.time_of_day_sec == 0 {
            out.environment.time_of_day_sec = self.time_of_day_sec;
        }
        if out.environment.ground_material_hash == 0 {
            out.environment.ground_material_hash = u64::from(self.ground_material_hash);
        }
        if let Some(player) = self.actors.get(&self.player_handle.raw) {
            out.interior_id = player.snapshot.interior_id;
            if out.environment.interior_id == 0 {
                out.environment.interior_id = player.snapshot.interior_id;
            }
            out.listener_transform = Some(player.snapshot.root);
        }

        for actor in self.actors.values() {
            let start = out.bones.len() as u32;
            out.bones.extend_from_slice(&actor.bones);
            let pre_start = out.pre_ik_bones.len() as u32;
            out.pre_ik_bones.extend_from_slice(&actor.pre_ik_bones);
            let mut snap = actor.snapshot.clone();
            snap.bone_slice = (start, actor.bones.len() as u16);
            snap.pre_ik_bone_slice = (pre_start, actor.pre_ik_bones.len() as u16);
            out.actors.push(snap);
        }
        for v in self.vehicles.values() {
            out.vehicles.push(v.clone());
        }

        for anchor in self.anchors.values() {
            out.anchors.push(anchor.clone());
        }
        for (&dict, &(_refs, rem)) in &self.dict_streaming {
            if rem == 0 {
                out.loaded_anim_dicts.push(dict);
            }
        }
        out.witnesses.append(&mut self.pending_witnesses);

        if self.world_perception_enabled {
            let WorldSnapshot {
                actors,
                bones,
                vehicles,
                world_perception,
                ..
            } = &mut *out;
            let scene_n = actors.len().min(MOCK_PERCEPTION_MAX_ACTORS);
            let (scene, others) = actors.split_at(scene_n);
            world_perception.tick = tick;
            world_perception.actor_terrain.clear();
            for actor in scene {
                let start = actor.bone_slice.0 as usize;
                let end = start.saturating_add(actor.bone_slice.1 as usize);
                let actor_bones = bones.get(start..end).unwrap_or(&[]);
                world_perception
                    .actor_terrain
                    .push(self.perceive_actor_terrain(actor, actor_bones));
            }
            self.perceive_spatial(world_perception, scene, others.iter(), vehicles.iter());
        }

        self.last_snapshot_hash = out.content_hash();
    }

    fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32 {
        let mut dropped_stale = 0u32;
        self.executed_command_total = self
            .executed_command_total
            .saturating_add(cmds.len() as u64);

        for (index, stamped) in cmds.iter().enumerate() {
            // A switched-off capability makes the mock refuse the op the way a real backend
            // would: nothing is simulated and the refusal is reported. A garment state that
            // only records the garment action after it is not a request of its own.
            if let Some(op) = BridgeOp::of_command(&stamped.command) {
                if !self.live_caps.contains(op.capability()) {
                    if !BridgeOp::is_garment_action_record(cmds, index) {
                        self.op_report.record(op, OpOutcome::Unsupported);
                    }
                    continue;
                }
            }
            if !self.live_caps.contains(Capability::GameCommands) {
                continue;
            }
            match stamped.command.domain() {
                CommandDomain::Anim => self.exec_anim_domain(tick, &stamped.command, &mut dropped_stale),
                CommandDomain::Ped => self.exec_ped_domain(&stamped.command, &mut dropped_stale),
                CommandDomain::Entity => self.exec_entity_domain(&stamped.command, &mut dropped_stale),
                CommandDomain::Vehicle => self.exec_vehicle_domain(tick, &stamped.command, &mut dropped_stale),
                CommandDomain::Economy => self.exec_economy_domain(&stamped.command),
                CommandDomain::CameraInput => self.exec_camera_input_domain(
                    stamped.issued_tick,
                    &stamped.command,
                    &mut dropped_stale,
                ),
                CommandDomain::WorldFx => self.exec_world_fx_domain(&stamped.command, &mut dropped_stale),
                CommandDomain::Events => self.exec_events_domain(tick, &stamped.command, &mut dropped_stale),
                CommandDomain::Native => self.exec_native_domain(tick, &stamped.command),
                CommandDomain::MenuUi => self.exec_menu_ui_domain(&stamped.command, &mut dropped_stale),
            }
        }

        if let Some(recorder) = &mut self.recorder {
            let loaded_dicts = self
                .dict_streaming
                .iter()
                .filter_map(|(dict, (_, rem))| (*rem == 0).then_some(*dict))
                .collect();
            recorder.push(TraceFrame {
                tick,
                sim_time_sec: (tick as f64) * (self.fixed_dt_sec as f64),
                snapshot_hash: self.last_snapshot_hash,
                dropped_stale_handles: dropped_stale,
                loaded_dicts,
                commands: cmds.to_vec(),
            });
        }

        dropped_stale
    }

    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
        match self.dict_streaming.get(&dict) {
            None => self.stream_ledger.status(StreamResourceKind::AnimDict, dict),
            Some((_, 0)) => AnimDictStatus::Loaded,
            Some((_, _)) => AnimDictStatus::Loading,
        }
    }

    fn discard_appearance_snapshot(&mut self, actor: EntityHandle, scene: SceneInstanceId) {
        self.active_appearance_snapshots.remove(&(actor, scene));
    }

    fn discard_actor_scene_state(&mut self, actor: EntityHandle) {
        self.last_pose_overrides.remove(&actor);
        if let Some(a) = self.actors.get_mut(&actor.raw).filter(|a| a.snapshot.handle == actor) {
            a.pose_override_layers.clear();
            a.pose_override_layer_clips.clear();
            a.snapshot
                .flags
                .remove(ActorStateFlags::BODY_FIT_ACTIVE | ActorStateFlags::BODY_FIT_CONFIRMED);
        }
    }

    fn actor_owner_matches(&self, actor: EntityHandle, owner: u64) -> Option<bool> {
        if !self.is_valid_actor(actor) {
            return Some(false);
        }
        self.resolve_actor_native_binding(actor)
            .and_then(|(now, _)| (now != 0).then_some(now == owner))
    }

    fn resolve_actor_native_binding(&self, actor: EntityHandle) -> Option<(u64, u64)> {
        self.native_bindings.get(&actor.raw).copied()
    }

    fn stream_resource_status(&self, kind: StreamResourceKind, hash: u64) -> StreamResourceStatus {
        match kind {
            StreamResourceKind::AnimDict => self.anim_dict_status(hash),
            StreamResourceKind::Model | StreamResourceKind::PtfxAsset => {
                self.stream_ledger.status(kind, hash)
            }
        }
    }

    fn drain_inbound_events(&mut self) -> Vec<InterceptedGameEvent> {
        core::mem::take(&mut self.inbound_events)
    }

    fn drain_completed_prompts(&mut self) -> Vec<u64> {
        core::mem::take(&mut self.completed_prompts)
    }

    fn raycast_surface(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        ignore: &[EntityHandle],
    ) -> Option<SurfaceHit> {
        if !self.live_caps.contains(Capability::WorldProbe) {
            return None;
        }
        let start = glam::Vec3::from_array(origin);
        let dir_v = glam::Vec3::from_array(dir);
        if !start.is_finite() || !dir_v.is_finite() || !max_dist.is_finite() || max_dist < 0.0 {
            return None;
        }
        let dir_len = dir_v.length();
        if dir_len <= 1e-6 {
            return None;
        }
        let unit_dir = dir_v / dir_len;
        let scaled_max = max_dist * dir_len;
        let end = (start + unit_dir * scaled_max).to_array();
        let req = WorldProbeRequest {
            start: origin,
            end,
            shape: WorldProbeShape::Ray,
            mask: WorldProbeMask(u32::MAX),
            ignore: ignore.to_vec(),
        };
        let hit = self.eval_world_probe(&req)?;
        Some(SurfaceHit {
            position: hit.position,
            normal: hit.normal,
            distance: hit.distance / dir_len,
            hit_entity: hit.hit_entity,
        })
    }

    fn probe_world_batch(&self, requests: &[WorldProbeRequest]) -> Vec<Option<WorldProbeHit>> {
        if !self.live_caps.contains(Capability::WorldProbe) {
            return vec![None; requests.len()];
        }
        requests.iter().map(|req| self.eval_world_probe(req)).collect()
    }

    fn is_online_session_active(&mut self) -> bool {
        self.online_session_active
    }

    fn probe_session(&mut self) -> crate::SessionProbe {
        if let Some(forced) = self.session_probe_override {
            return forced;
        }
        if self.online_session_active {
            crate::SessionProbe::Online
        } else {
            crate::SessionProbe::SinglePlayer
        }
    }

    fn capture_world_perception(
        &mut self,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &mut WorldPerceptionSnapshot,
    ) {
        out.tick = tick;
        out.actor_terrain.clear();
        let scene = &actors[..actors.len().min(MOCK_PERCEPTION_MAX_ACTORS)];
        for actor in scene {
            let bones = self
                .actors
                .get(&actor.handle.raw)
                .map_or(&[][..], |m| m.bones.as_slice());
            out.actor_terrain
                .push(self.perceive_actor_terrain(actor, bones));
        }
        let others = self
            .actors
            .values()
            .map(|m| &m.snapshot)
            .filter(|a| !scene.iter().any(|s| s.handle == a.handle));
        self.perceive_spatial(out, scene, others, self.vehicles.values());
    }

    fn export_rig_calibration(
        &mut self,
        actor_raw: u32,
        prop_models: &[String],
    ) -> Result<RigCalibration, String> {
        let actor = if actor_raw == 0 {
            self.actors
                .get(&self.player_handle.raw)
                .or_else(|| self.actors.values().next())
        } else {
            Some(
                self.actors
                    .get(&actor_raw)
                    .ok_or_else(|| format!("mock bridge has no actor with raw handle {actor_raw}"))?,
            )
        };
        let (handle_raw, skeleton, model_hash) = actor.map_or(
            (0, SkeletonMetrics::preset_average(), MOCK_PED_MODEL_HASH),
            |a| {
                (
                    a.snapshot.handle.raw,
                    a.snapshot.skeleton,
                    a.snapshot.archetype_hash,
                )
            },
        );
        Ok(Self::mock_rig_calibration(
            handle_raw,
            skeleton,
            model_hash,
            prop_models,
        ))
    }
}

/// Stable pseudo model hash reported by mock rig calibrations when no actor is available.
const MOCK_PED_MODEL_HASH: u64 = 0x4D4F_434B;

impl MockBridge {
    /// Deterministic rest-pose `RigCalibration` for `skeleton` on the canonical `rage9_biped_v1`
    /// bone set (identity canonical-to-rest rotation, zero engine-specific hashes).
    fn mock_rig_calibration(
        actor_handle: u32,
        skeleton: SkeletonMetrics,
        ped_model_hash: u64,
        prop_models: &[String],
    ) -> RigCalibration {
        let rest = default_biped_bones(TransformPod::IDENTITY, skeleton);
        let pos_of = |id: u16| -> glam::Vec3 {
            rest.iter()
                .find_map(|(b, tf)| (*b == id).then(|| tf.position_vec3()))
                .unwrap_or(glam::Vec3::ZERO)
        };
        let index_of = |id: u16| BIPED_V1_PARENTS.iter().position(|(b, _)| *b == id);

        let mut bones = Vec::with_capacity(BIPED_V1_PARENTS.len());
        for (idx, &(id, parent)) in BIPED_V1_PARENTS.iter().enumerate() {
            let world = pos_of(id);
            let (parent_index, local) = match parent.and_then(|p| index_of(p).map(|pi| (p, pi))) {
                Some((pid, pi)) => (pi as i16, world - pos_of(pid)),
                None => (-1, world),
            };
            bones.push(CalibratedBone {
                index: idx as u16,
                parent_index,
                composite_parent_index: parent_index,
                sub_skeleton: 0,
                name: bone_id_to_name(id).unwrap_or("SKEL_UNKNOWN").to_string(),
                engine_bone_id: id,
                canonical_bone_id: Some(id),
                semantic_role: None,
                default_pos: local.to_array(),
                default_rot: [0.0, 0.0, 0.0, 1.0],
                rest_obj_pos: world.to_array(),
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
            });
        }
        let core = bones.len() as u16;

        let prop_sockets = vec![
            CalibratedPropSocket {
                name: "hand.prop_socket_l".into(),
                bone_name: bone_id_to_name(PH_L_HAND).unwrap_or("PH_L_Hand").into(),
                bone_index: core,
                parent_bone_name: "SKEL_L_Hand".into(),
                offset_from_parent_m: [0.05, -0.019, -0.049],
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
            },
            CalibratedPropSocket {
                name: "hand.prop_socket_r".into(),
                bone_name: bone_id_to_name(PH_R_HAND).unwrap_or("PH_R_Hand").into(),
                bone_index: core + 1,
                parent_bone_name: "SKEL_R_Hand".into(),
                offset_from_parent_m: [-0.05, -0.019, -0.049],
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
            },
        ];

        let landmark = |id: &str, bone: &str, off: [f32; 3]| SemanticLandmark {
            id: id.into(),
            anchor_bone: bone.into(),
            source_bones: Vec::new(),
            local_from_anchor_m: off,
            outward_normal_local: [0.0, -1.0, 0.0],
            inward_axis_local: [0.0, 1.0, 0.0],
        };
        let landmarks = vec![
            landmark("face.mouth_center", "SKEL_Head", [0.007, -0.088, -0.045]),
            landmark("face.nose_tip", "SKEL_Head", [-0.001, -0.109, -0.019]),
            landmark("face.jaw_hinge", "SKEL_Head", [-0.005, -0.01, 0.015]),
            landmark("pelvis.corridor_entry", "SKEL_Pelvis", [0.0, -0.072, -0.034]),
        ];

        let mut prop_geometries = Vec::with_capacity(prop_models.len());
        for name in prop_models {
            let name = name.trim();
            if name.is_empty() || prop_geometries.iter().any(|g: &PropGeometry| g.model_name == name) {
                continue;
            }
            let hash = joaat(name);
            let radius = 0.02 + ((hash % 40) as f32) / 1000.0;
            let half_len = 0.08 + (((hash >> 8) % 120) as f32) / 1000.0;
            prop_geometries.push(PropGeometry::from_min_max(
                name,
                hash,
                [-radius, -radius, -half_len],
                [radius, radius, half_len],
            ));
        }

        RigCalibration {
            schema_version: RIG_CALIBRATION_SCHEMA_VERSION,
            engine_profile: "mock_rage9_biped_v1".into(),
            game_build: "mock_headless".into(),
            actor_handle,
            ped_model_hash,
            total_bones: u32::from(core),
            skel_scale: 1.0,
            canon_to_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            skeleton_metrics: skeleton,
            sub_skeletons: vec![CalibratedSubSkeleton {
                sub_index: 0,
                bone_offset: 0,
                bone_count: core,
                attach_bone_index: 0,
                is_facial: false,
            }],
            bones,
            prop_sockets,
            landmarks,
            prop_geometries,
        }
    }
}

impl MockBridge {
    fn probe_mask_matches(mask: WorldProbeMask, kind: ProbeEntityKind) -> bool {
        match kind {
            ProbeEntityKind::StaticWorld => mask.intersects(WorldProbeMask::WORLD),
            ProbeEntityKind::Vehicle => mask.intersects(WorldProbeMask::VEHICLES),
            ProbeEntityKind::Ped => mask.intersects(WorldProbeMask::PEDS),
            ProbeEntityKind::Object => mask.intersects(WorldProbeMask::OBJECTS),
            ProbeEntityKind::Unknown => mask.bits() != 0,
        }
    }

    fn intersect_probe_surface(
        start: glam::Vec3,
        dir: glam::Vec3,
        max_dist: f32,
        radius: f32,
        surface: &MockProbeSurface,
    ) -> Option<WorldProbeHit> {
        let min_v = glam::Vec3::from_array(surface.min);
        let max_v = glam::Vec3::from_array(surface.max);
        if !min_v.is_finite() || !max_v.is_finite() {
            return None;
        }
        let lo = min_v.min(max_v);
        let hi = min_v.max(max_v);
        let bmin = [lo.x - radius, lo.y - radius, lo.z - radius];
        let bmax = [hi.x + radius, hi.y + radius, hi.z + radius];
        let s = start.to_array();
        let d = dir.to_array();

        let mut t_min = 0.0f32;
        let mut t_max = max_dist;
        let mut hit_axis: Option<(usize, f32)> = None;

        for i in 0..3 {
            if d[i].abs() <= 1e-7 {
                if s[i] < bmin[i] || s[i] > bmax[i] {
                    return None;
                }
            } else {
                let inv = 1.0 / d[i];
                let mut t1 = (bmin[i] - s[i]) * inv;
                let mut t2 = (bmax[i] - s[i]) * inv;
                let mut n_sign = -1.0f32;
                if t1 > t2 {
                    std::mem::swap(&mut t1, &mut t2);
                    n_sign = 1.0;
                }
                if t1 > t_min {
                    t_min = t1;
                    hit_axis = Some((i, n_sign));
                }
                t_max = t_max.min(t2);
                if t_min > t_max {
                    return None;
                }
            }
        }
        if t_min < 0.0 || t_min > max_dist {
            return None;
        }

        let center_hit = start + dir * t_min;
        let clamped_pos = [
            center_hit.x.clamp(lo.x, hi.x),
            center_hit.y.clamp(lo.y, hi.y),
            center_hit.z.clamp(lo.z, hi.z),
        ];

        let custom_n = glam::Vec3::from_array(surface.normal);
        let normal = if custom_n.is_finite() && custom_n.length_squared() > 1e-6 {
            custom_n.normalize().to_array()
        } else if let Some((axis, sign)) = hit_axis {
            let mut n = [0.0f32; 3];
            n[axis] = sign;
            n
        } else {
            [0.0, 0.0, 1.0]
        };

        Some(WorldProbeHit {
            position: clamped_pos,
            normal,
            distance: t_min,
            hit_entity: surface.entity,
            entity_kind: surface.entity_kind,
            entity_transform: surface.entity_transform,
            material_hash: surface.material_hash,
        })
    }

    fn eval_world_probe(&self, req: &WorldProbeRequest) -> Option<WorldProbeHit> {
        let start = glam::Vec3::from_array(req.start);
        let end = glam::Vec3::from_array(req.end);
        if !start.is_finite() || !end.is_finite() {
            return None;
        }
        let delta = end - start;
        let len = delta.length();
        if !len.is_finite() || len <= 1e-6 {
            return None;
        }
        let dir = delta / len;
        let radius = match req.shape {
            WorldProbeShape::Ray => 0.0,
            WorldProbeShape::SweptSphere { radius_m } if radius_m.is_finite() => {
                radius_m.max(0.0)
            }
            WorldProbeShape::SweptSphere { .. } => return None,
        };

        let mut best: Option<WorldProbeHit> = None;

        for surface in self
            .probe_surfaces
            .iter()
            .copied()
            .chain(self.mock_obstacles.iter().map(MockObstacle::probe_surface))
        {
            if !Self::probe_mask_matches(req.mask, surface.entity_kind) {
                continue;
            }
            if surface.entity.is_some_and(|e| req.ignore.contains(&e)) {
                continue;
            }
            if let Some(hit) = Self::intersect_probe_surface(start, dir, len, radius, &surface) {
                if best.is_none_or(|b| hit.distance < b.distance) {
                    best = Some(hit);
                }
            }
        }

        if self.terrain_slope_active {
            // Tilted ground plane `n . (p - p0) = 0` with `p0 = (0, 0, ground_z)`.
            if req.mask.intersects(WorldProbeMask::WORLD) {
                let n = glam::Vec3::from_array(self.ground_normal);
                let p0 = glam::Vec3::new(0.0, 0.0, self.ground_z);
                let nd = n.dot(dir);
                if nd < -1e-5 {
                    let t = (radius - n.dot(start - p0)) / nd;
                    if t >= 0.0 && t <= len && best.is_none_or(|b| t < b.distance) {
                        let center = start + dir * t;
                        best = Some(WorldProbeHit {
                            position: (center - n * radius).to_array(),
                            normal: self.ground_normal,
                            distance: t,
                            hit_entity: None,
                            entity_kind: ProbeEntityKind::StaticWorld,
                            entity_transform: None,
                            material_hash: self.ground_material_hash,
                        });
                    }
                }
            }
        } else if req.mask.intersects(WorldProbeMask::WORLD) && dir.z < -1e-5 {
            let t = (self.ground_z + radius - start.z) / dir.z;
            if t >= 0.0 && t <= len && best.is_none_or(|b| t < b.distance) {
                best = Some(WorldProbeHit {
                    position: [start.x + dir.x * t, start.y + dir.y * t, self.ground_z],
                    normal: self.ground_normal,
                    distance: t,
                    hit_entity: None,
                    entity_kind: ProbeEntityKind::StaticWorld,
                    entity_transform: None,
                    material_hash: self.ground_material_hash,
                });
            }
        }

        best
    }

    /// `[pelvis, left_foot, right_foot, left_knee, right_knee]` world positions.
    fn mock_contact_points(
        actor: &ActorSnapshot,
        bones: &[(u16, TransformPod)],
    ) -> [glam::Vec3; 5] {
        let root = actor.root.position_vec3();
        let rot = actor.root.rotation_quat();
        let sk = &actor.skeleton;
        let pelvis_h = if sk.pelvis_height_mm > 0 {
            f32::from(sk.pelvis_height_mm) / 1000.0
        } else {
            0.95
        };
        let heel = f32::from(sk.heel_offset_mm) / 1000.0;
        let lower = (f32::from(sk.lower_leg_mm) / 1000.0).max(0.1);
        let find = |id: u16, fallback: glam::Vec3| -> glam::Vec3 {
            bones
                .iter()
                .find_map(|(b, tf)| (*b == id).then(|| tf.position_vec3()))
                .filter(|p| p.is_finite())
                .unwrap_or(fallback)
        };
        let local = |x: f32, z: f32| root + rot * glam::Vec3::new(x, 0.0, z);
        [
            find(SKEL_PELVIS, local(0.0, pelvis_h)),
            find(SKEL_L_FOOT, local(0.10, heel)),
            find(SKEL_R_FOOT, local(-0.10, heel)),
            find(SKEL_L_CALF, local(0.10, lower)),
            find(SKEL_R_CALF, local(-0.10, lower)),
        ]
    }

    /// Per-contact terrain perception (pelvis, both feet, both knees) for one actor, using the
    /// same ray geometry as the RAGE 8 scanner (`GROUND_DEFAULT` downward rays).
    fn perceive_actor_terrain(
        &self,
        actor: &ActorSnapshot,
        bones: &[(u16, TransformPod)],
    ) -> ActorTerrainPerception {
        let points = Self::mock_contact_points(actor, bones);
        let sample = |k: usize| -> TerrainContactSample {
            let p = points[k];
            let (up, down) = if k == 0 { (0.3, 2.0) } else { (0.5, 1.2) };
            let req = WorldProbeRequest {
                start: [p.x, p.y, p.z + up],
                end: [p.x, p.y, p.z - down],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: Vec::new(),
            };
            match self.eval_world_probe(&req) {
                Some(h) => {
                    let n = glam::Vec3::from_array(h.normal);
                    let n = if n.is_finite() && n.length_squared() > 1e-8 {
                        let n = n.normalize();
                        if n.z < 0.0 {
                            -n
                        } else {
                            n
                        }
                    } else {
                        glam::Vec3::Z
                    };
                    TerrainContactSample {
                        point_world: p.to_array(),
                        ground_z: h.position[2],
                        normal: n.to_array(),
                        clearance_m: p.z - h.position[2],
                        hit_entity: h.hit_entity,
                        material_hash: h.material_hash,
                        valid: true,
                    }
                }
                None => TerrainContactSample {
                    point_world: p.to_array(),
                    ..TerrainContactSample::default()
                },
            }
        };
        let mut t = ActorTerrainPerception {
            actor: actor.handle,
            pelvis: sample(0),
            left_foot: sample(1),
            right_foot: sample(2),
            left_knee: sample(3),
            right_knee: sample(4),
            slope_deg: 0.0,
            avg_normal: [0.0, 0.0, 1.0],
        };
        let mut sum = glam::Vec3::ZERO;
        for s in [&t.left_foot, &t.right_foot, &t.left_knee, &t.right_knee] {
            if s.valid && s.normal[2] >= 0.5 {
                sum += glam::Vec3::from_array(s.normal);
            }
        }
        if sum.length_squared() < 1e-8 && t.pelvis.valid && t.pelvis.normal[2] >= 0.5 {
            sum = glam::Vec3::from_array(t.pelvis.normal);
        }
        let avg = if sum.length_squared() > 1e-8 {
            sum.normalize()
        } else {
            glam::Vec3::Z
        };
        t.avg_normal = avg.to_array();
        t.slope_deg = avg.z.clamp(-1.0, 1.0).acos().to_degrees();
        t
    }

    fn mock_actor_dimensions(actor: &ActorSnapshot) -> PerceivedActorDimensions {
        let sk = &actor.skeleton;
        let mm = |v: u16| f32::from(v) / 1000.0;
        let pelvis = if sk.pelvis_height_mm > 0 {
            mm(sk.pelvis_height_mm)
        } else {
            0.95
        };
        let shoulder = if sk.shoulder_height_mm > 0 {
            mm(sk.shoulder_height_mm)
        } else {
            1.55 * pelvis
        };
        let hat = if actor.wearables.contains(WearableFlags::HAT) {
            0.10
        } else {
            0.0
        };
        let base_height = shoulder / 0.818;
        let arm_len = if sk.arm_span_mm > sk.shoulder_width_mm && sk.shoulder_width_mm > 0 {
            0.5 * (mm(sk.arm_span_mm) - mm(sk.shoulder_width_mm))
        } else if sk.arm_span_mm > 0 {
            0.5 * mm(sk.arm_span_mm) - 0.10
        } else {
            0.36 * base_height
        };
        PerceivedActorDimensions {
            actor: actor.handle,
            standing_height_m: base_height + hat,
            shoulder_height_m: shoulder,
            head_height_m: 0.936 * base_height + hat,
            upper_leg_m: mm(sk.upper_leg_mm),
            lower_leg_m: mm(sk.lower_leg_mm),
            arm_len_m: arm_len.max(0.0),
            wearables: actor.wearables,
        }
    }

    fn terrain_ground_ref(t: &ActorTerrainPerception, fallback_z: f32) -> f32 {
        let mut sum = 0.0;
        let mut n = 0.0;
        for s in [&t.left_foot, &t.right_foot] {
            if s.valid {
                sum += s.ground_z;
                n += 1.0;
            }
        }
        if n > 0.0 {
            sum / n
        } else if t.pelvis.valid {
            t.pelvis.ground_z
        } else {
            fallback_z
        }
    }

    /// Fill obstacles, affordances and dimensions for `scene` actors (terrain must already be in
    /// `wp.actor_terrain`, one entry per scene actor in order).
    fn perceive_spatial<'a>(
        &self,
        wp: &mut WorldPerceptionSnapshot,
        scene: &[ActorSnapshot],
        others: impl Iterator<Item = &'a ActorSnapshot>,
        vehicles: impl Iterator<Item = &'a VehicleSnapshot>,
    ) {
        wp.obstacle_scan_tick = None;
        wp.obstacle_scan_evidence = crate::ObstacleScanEvidence::Unknown;
        wp.obstacles.clear();
        wp.affordances.clear();
        wp.actor_dimensions.clear();
        for actor in scene {
            wp.actor_dimensions.push(Self::mock_actor_dimensions(actor));
        }
        if scene.is_empty() {
            return;
        }

        // Closest scene actor + horizontal distance/normal to an axis-aligned box.
        let nearest = |center: glam::Vec3, half: glam::Vec3| -> (usize, f32, glam::Vec3) {
            let mut best = (0usize, f32::INFINITY, glam::Vec3::Y);
            for (i, a) in scene.iter().enumerate() {
                let p = a.root.position_vec3();
                let closest = p.clamp(center - half, center + half);
                let d = glam::Vec2::new(closest.x - p.x, closest.y - p.y).length();
                if d < best.1 {
                    let away = glam::Vec3::new(p.x - closest.x, p.y - closest.y, 0.0);
                    let n = if away.length_squared() > 1e-8 {
                        away.normalize()
                    } else {
                        glam::Vec3::Y
                    };
                    best = (i, d, n);
                }
            }
            best
        };
        let ground_ref = |wp: &WorldPerceptionSnapshot, i: usize| {
            wp.actor_terrain
                .get(i)
                .map_or(scene[i].root.position[2], |t| {
                    Self::terrain_ground_ref(t, scene[i].root.position[2])
                })
        };

        // (obstacle, derive-affordance?, kind-of-source)
        let mut derived: Vec<(WorldObstacle, usize)> = Vec::new();
        for o in &self.mock_obstacles {
            let c = glam::Vec3::from_array(o.center);
            let h = glam::Vec3::from_array(o.half_extents).abs();
            let (ci, d, n) = nearest(c, h);
            derived.push((
                WorldObstacle {
                    entity: o.entity,
                    kind: o.kind,
                    center_world: o.center,
                    half_extents: h.to_array(),
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    nearest_dist_m: d,
                    normal_toward_actor: n.to_array(),
                },
                ci,
            ));
        }
        for v in vehicles {
            if scene.iter().any(|a| a.vehicle_handle == Some(v.handle)) {
                continue;
            }
            let c = v.root.position_vec3();
            let h = glam::Vec3::from_array(v.bounds_half_extents).abs();
            let (ci, d, n) = nearest(c, h);
            if d > MOCK_PERCEPTION_NEARBY_M {
                continue;
            }
            derived.push((
                WorldObstacle {
                    entity: Some(v.handle),
                    kind: ObstacleKind::Vehicle,
                    center_world: v.root.position,
                    half_extents: h.to_array(),
                    rotation: v.root.rotation,
                    nearest_dist_m: d,
                    normal_toward_actor: n.to_array(),
                },
                ci,
            ));
        }
        for a in others {
            let dims = Self::mock_actor_dimensions(a);
            let half_h = 0.5 * dims.standing_height_m.max(0.5);
            let root = a.root.position_vec3();
            let c = root + glam::Vec3::new(0.0, 0.0, half_h);
            let h = glam::Vec3::new(0.25, 0.25, half_h);
            let (ci, d, n) = nearest(c, h);
            if d > MOCK_PERCEPTION_NEARBY_M {
                continue;
            }
            derived.push((
                WorldObstacle {
                    entity: Some(a.handle),
                    kind: ObstacleKind::Ped,
                    center_world: c.to_array(),
                    half_extents: h.to_array(),
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    nearest_dist_m: d,
                    normal_toward_actor: n.to_array(),
                },
                ci,
            ));
        }
        derived.sort_by(|a, b| {
            a.0.nearest_dist_m
                .total_cmp(&b.0.nearest_dist_m)
                .then_with(|| a.0.center_world[0].total_cmp(&b.0.center_world[0]))
                .then_with(|| a.0.center_world[1].total_cmp(&b.0.center_world[1]))
        });
        derived.truncate(MOCK_PERCEPTION_MAX_OBSTACLES);

        // Affordances derived from obstacle geometry (same thresholds as the RAGE 8 scanner).
        for (o, ci) in &derived {
            if wp.affordances.len() >= MOCK_PERCEPTION_MAX_AFFORDANCES {
                break;
            }
            let c = glam::Vec3::from_array(o.center_world);
            let h = glam::Vec3::from_array(o.half_extents);
            let n = glam::Vec3::from_array(o.normal_toward_actor);
            let g = ground_ref(wp, *ci);
            let top = c.z + h.z;
            let height = top - g;
            let kind = match o.kind {
                ObstacleKind::Vehicle => "vehicle",
                ObstacleKind::Ped | ObstacleKind::Hazard => continue,
                _ if height >= 1.3 => "wall",
                _ if height < 0.30 => continue,
                _ if height < 0.65 => {
                    if 2.0 * (n.y.abs() * h.x + n.x.abs() * h.y) >= 0.9 {
                        "bench"
                    } else {
                        "seat"
                    }
                }
                ObstacleKind::Furniture => "counter",
                _ => "ledge",
            };
            let tangent = glam::Vec3::new(-n.y, n.x, 0.0);
            let span = 2.0 * (tangent.x.abs() * h.x + tangent.y.abs() * h.y);
            let depth = if kind == "wall" {
                o.nearest_dist_m
            } else {
                2.0 * (n.x.abs() * h.x + n.y.abs() * h.y)
            };
            let edge = c + n * (n.x.abs() * h.x + n.y.abs() * h.y);
            let entity_or_pos = o.entity.map_or(
                ((c.x * 100.0) as i32 as u32) ^ (((c.y * 100.0) as i32 as u32).rotate_left(16)),
                |e| e.raw,
            );
            wp.affordances.push(PerceivedAffordance {
                id: (u64::from(joaat(kind)) << 32) | u64::from(entity_or_pos),
                kind: kind.to_string(),
                edge_world: [edge.x, edge.y, top],
                normal: n.to_array(),
                height_above_ground_m: height.min(2.2),
                free_depth_m: depth,
                span_m: span,
                parent_entity: o.entity,
            });
        }
        for aff in &self.mock_affordances {
            if wp.affordances.len() >= MOCK_PERCEPTION_MAX_AFFORDANCES {
                break;
            }
            wp.affordances.push(aff.clone());
        }
        wp.obstacles.extend(derived.into_iter().map(|(o, _)| o));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_queue::CommandChannel;
    use crate::types::SkeletonMetrics;

    #[test]
    fn temporary_actor_has_a_fit_binding_and_never_deletes_a_reused_slot() {
        use TestActorCommand::*;
        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let Ok(TestActorStatus::Ready(actor)) = bridge.test_actor(SpawnFemale) else { panic!() };
        let (owner, _) = bridge.resolve_actor_native_binding(actor).unwrap();
        assert_eq!(bridge.fitting_clothing_count(actor, owner), Some(1));
        assert!(bridge.test_actor(SpawnMale).is_err());
        bridge.set_actor_native_binding(actor, owner + 1, 2);
        assert_eq!(bridge.test_actor(Remove), Ok(TestActorStatus::Empty));
        assert!(bridge.is_valid_actor(actor));
        let Ok(TestActorStatus::Ready(other)) = bridge.test_actor(SpawnMale) else { panic!() };
        assert_eq!(bridge.test_actor(Remove), Ok(TestActorStatus::Empty));
        assert!(!bridge.is_valid_actor(other));
        assert!(bridge.is_valid_actor(player));
    }

    #[test]
    fn test_actor_preset_spawns_with_clamped_distance_outfit_and_stage_lock() {
        use TestActorCommand::*;
        let mut bridge = MockBridge::default();
        let initial_root = TransformPod {
            position: [12.0, 24.0, 3.0],
            rotation: glam::Quat::from_rotation_z(90.0_f32.to_radians()).to_array(),
        };
        let player = bridge.spawn_actor(1, initial_root, SkeletonMetrics::preset_average(), true);

        // Unknown / empty presets and negative outfits are rejected cleanly.
        assert_eq!(
            bridge.test_actor(SpawnPreset(TestActorPreset::new(""))),
            Err("Unknown actor preset")
        );
        assert_eq!(
            bridge.test_actor(SpawnPreset(TestActorPreset::new("nonexistent_preset"))),
            Err("Unknown actor preset")
        );
        assert_eq!(
            bridge.test_actor(SpawnPreset(TestActorPreset {
                preset_id: "male_heavy".into(),
                outfit_preset: -1,
                distance_m: 1.8,
                lock_player_stage: false,
            })),
            Err("Invalid outfit preset")
        );

        // Capture stage anchor, drift player away, then spawn with lock_player_stage = true.
        let captured = bridge.reset_bench_stage(None, None).unwrap();
        assert_eq!(captured.pos, [12.0, 24.0, 3.0]);
        assert!((captured.heading_deg - 90.0).abs() < 1e-3);

        let moved = bridge
            .reset_bench_stage(Some([50.0, 60.0, 5.0]), Some(180.0))
            .unwrap();
        assert_eq!(moved.pos, [50.0, 60.0, 5.0]);
        assert!((moved.heading_deg - 180.0).abs() < 1e-3);

        // Snap back to initial coordinates via explicit anchor, then drift internal actor state.
        let anchor = bridge
            .reset_bench_stage(Some([12.0, 24.0, 3.0]), Some(0.0))
            .unwrap();
        assert_eq!(anchor.pos, [12.0, 24.0, 3.0]);
        assert!((anchor.heading_deg - 0.0).abs() < 1e-3);
        bridge.actors.get_mut(&player.raw).unwrap().snapshot.root.position = [99.0, 99.0, 9.0];

        // Distance > 3.0 clamps to 3.0; lock_player_stage snaps player back to stored anchor.
        let preset = TestActorPreset {
            preset_id: "male_heavy".into(),
            outfit_preset: 2,
            distance_m: 9.5,
            lock_player_stage: true,
        };
        let Ok(TestActorStatus::Ready(heavy)) = bridge.test_actor(SpawnPreset(preset)) else {
            panic!("expected male_heavy ready");
        };
        assert_eq!(bridge.test_actor_outfit_preset(), Some(2));
        let mut snap = WorldSnapshot::default();
        bridge.capture_snapshot(1, &mut snap);
        let p_snap = snap.actors.iter().find(|a| a.handle == player).unwrap();
        let h_snap = snap.actors.iter().find(|a| a.handle == heavy).unwrap();
        assert_eq!(p_snap.root.position, [12.0, 24.0, 3.0]);
        assert!((h_snap.root.position[0] - 12.0).abs() < 1e-4);
        assert!((h_snap.root.position[1] - (24.0 - 3.0)).abs() < 1e-4);
        assert_eq!(h_snap.skeleton, SkeletonMetrics::preset_heavy());
        assert!(bridge.ai_locked_actors.contains(&heavy));

        assert_eq!(bridge.test_actor(Remove), Ok(TestActorStatus::Empty));
        assert_eq!(bridge.test_actor_outfit_preset(), None);

        // Distance < 1.0 clamps to 1.0 and slender preset yields contrasting stature.
        let slender_preset = TestActorPreset {
            preset_id: "female_slender".into(),
            outfit_preset: 1,
            distance_m: 0.2,
            lock_player_stage: false,
        };
        let Ok(TestActorStatus::Ready(slender)) = bridge.test_actor(SpawnPreset(slender_preset))
        else {
            panic!("expected female_slender ready");
        };
        bridge.capture_snapshot(2, &mut snap);
        let s_snap = snap.actors.iter().find(|a| a.handle == slender).unwrap();
        assert!((s_snap.root.position[1] - (24.0 - 1.0)).abs() < 1e-4);
        assert_eq!(s_snap.skeleton, SkeletonMetrics::preset_5ft0());
        assert_eq!(bridge.test_actor(Remove), Ok(TestActorStatus::Empty));
    }

    #[test]
    fn shared_origin_keeps_pair_metres_and_actor_child_lengths_across_statures() {
        use crate::bones::{SKEL_ROOT, SKEL_SPINE0};
        use glam::{Quat, Vec3};

        let pose = [
            (SKEL_ROOT, [0.1, 0.0, 0.0]),
            (SKEL_PELVIS, [0.0, -0.3, 0.1]),
            (SKEL_SPINE0, [0.0, 0.0, 0.5]),
        ]
        .map(|(bone_id, translation)| BonePoseOverride {
            bone_id,
            local_rotation: (bone_id == SKEL_SPINE0).then(|| Quat::from_rotation_x(0.3).to_array()),
            local_translation: Some(translation),
            local_scale: None,
            weight: 1.0,
        });
        let map = BTreeMap::from([(
            crate::hash_canonical_str("shared_origin_full_body"),
            (false, 1.0, pose.to_vec()),
        )]);
        for skel in [
            SkeletonMetrics::from_measurements_mm(750, 1200, 1400, 340, 330, 70),
            SkeletonMetrics::from_measurements_mm(1100, 1700, 2000, 500, 490, 90),
        ] {
            let rest = solve_mock_fk_bones(TransformPod::IDENTITY, skel, &BTreeMap::new());
            let posed = solve_mock_fk_bones(TransformPod::IDENTITY, skel, &map);
            for id in [SKEL_PELVIS, SKEL_SPINE0] {
                let before = rest.iter().find(|p| p.0 == id).unwrap().1;
                let after = posed.iter().find(|p| p.0 == id).unwrap().1;
                let delta = after.position_vec3() - before.position_vec3();
                assert!(delta.distance(Vec3::new(0.1, -0.3, 0.1)) < 1e-5, "{id}: {delta:?}");
                if id == SKEL_SPINE0 {
                    assert!(after.rotation_quat().dot(Quat::from_rotation_x(0.3)).abs() > 0.99999);
                }
            }
        }
    }

    #[test]
    fn six_dof_effector_tracks_and_clears_on_zero_weights() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod::from_glam(glam::Vec3::ZERO, glam::Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );

        let cmd = SceneCommand::SetSixDofEffector {
            actor,
            source_bone_id: 31086,
            source_offset_local: [0.0, 0.1, 0.0],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: [1.0, 2.0, 3.0],
            target_rot: Some([0.0, 0.0, 0.707, 0.707]),
            position_weight: 0.8,
            orientation_weight: 0.6,
            align_mode: 2,
        };
        assert_eq!(cmd.channel(), CommandChannel::PerFrame);

        let dropped = bridge.execute_commands(1, &[StampedCommand { issued_tick: 1, command: cmd }]);
        assert_eq!(dropped, 0);

        let effs = bridge.actor_six_dof_effectors(actor).unwrap();
        assert_eq!(effs.len(), 1);
        let eff = effs.get(&31086).unwrap();
        assert_eq!(eff.target_world, [1.0, 2.0, 3.0]);
        assert_eq!(eff.align_mode, 2);

        // Zero weights remove the effector
        let clear_cmd = SceneCommand::SetSixDofEffector {
            actor,
            source_bone_id: 31086,
            source_offset_local: [0.0, 0.0, 0.0],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: [0.0, 0.0, 0.0],
            target_rot: None,
            position_weight: 1e-5,
            orientation_weight: 0.0,
            align_mode: 0,
        };
        bridge.execute_commands(2, &[StampedCommand { issued_tick: 2, command: clear_cmd }]);
        assert!(bridge.actor_six_dof_effectors(actor).unwrap().is_empty());
    }

    #[test]
    fn appearance_snapshot_restores_wearables_outfit_garments_and_bolo() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let player = bridge.spawn_actor(
            77,
            TransformPod::from_glam(glam::Vec3::ZERO, glam::Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            true,
        );
        bridge.set_actor_wearables(player, WearableFlags::HAT);
        bridge.record_police_sighting(player);

        let mut initial_snap = WorldSnapshot::default();
        bridge.capture_snapshot(1, &mut initial_snap);
        let initial_outfit = initial_snap.actors[0].outfit_hash;
        assert!((initial_snap.police_bolo.recognition_confidence - 1.0).abs() < 1e-6);

        let setup = [
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SetGarmentState {
                    actor: player,
                    slot: 3,
                    state: 1,
                    drawable: 10,
                    texture: 2,
                    thickness_mm: 2.5,
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SnapshotActorAppearance {
                    actor: player,
                    scene: 9,
                },
            },
            StampedCommand {
                issued_tick: 2,
                command: SceneCommand::SetWearableProp {
                    actor: player,
                    wearable: WearableFlags::MASK,
                    equipped: true,
                    prop_hash: 0xDEAD_BEEF,
                },
            },
            StampedCommand {
                issued_tick: 2,
                command: SceneCommand::SwapVariation {
                    actor: player,
                    slot: 4,
                    drawable: 22,
                    texture: 5,
                },
            },
            StampedCommand {
                issued_tick: 2,
                command: SceneCommand::SetGarmentState {
                    actor: player,
                    slot: 3,
                    state: 2,
                    drawable: 99,
                    texture: 7,
                    thickness_mm: 0.0,
                },
            },
        ];
        assert_eq!(bridge.execute_commands(2, &setup), 0);
        assert_eq!(bridge.unclosed_appearance_snapshots(), 1);
        assert_eq!(bridge.actor_garment_state(player, 3), Some((2, 99, 7, 0.0)));

        let mut mutated_snap = WorldSnapshot::default();
        bridge.capture_snapshot(2, &mut mutated_snap);
        assert_ne!(mutated_snap.actors[0].outfit_hash, initial_outfit);
        assert!(mutated_snap.actors[0].wearables.contains(WearableFlags::MASK));
        assert!(mutated_snap.police_bolo.recognition_confidence < 1.0);

        let restore = [StampedCommand {
            issued_tick: 3,
            command: SceneCommand::RestoreActorAppearance {
                actor: player,
                scene: 9,
            },
        }];
        assert_eq!(bridge.execute_commands(3, &restore), 0);
        assert_eq!(bridge.unclosed_appearance_snapshots(), 0);
        assert_eq!(bridge.actor_garment_state(player, 3), Some((1, 10, 2, 2.5)));

        let mut restored_snap = WorldSnapshot::default();
        bridge.capture_snapshot(3, &mut restored_snap);
        assert_eq!(restored_snap.actors[0].outfit_hash, initial_outfit);
        assert_eq!(restored_snap.actors[0].wearables, WearableFlags::HAT);
        assert!(!restored_snap.actors[0].flags.contains(ActorStateFlags::MASKED));
        assert!((restored_snap.police_bolo.recognition_confidence - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cloth_colliders_euphoria_handoff_and_layered_pose_overrides() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let target = bridge.spawn_actor(
            1,
            TransformPod::from_glam(glam::Vec3::ZERO, glam::Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        let source = bridge.spawn_actor(
            2,
            TransformPod::from_glam(glam::Vec3::X, glam::Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );

        let capsules = vec![([0.0, 0.0, 1.0], [0.0, 0.0, 1.5], 0.12)];
        let bone_vels = vec![(24818, [0.5, 0.0, 0.0], [0.0, 0.2, 0.0])];
        let ov_a = vec![BonePoseOverride {
            bone_id: 24818,
            local_translation: Some([0.0, 0.0, 0.1]),
            local_rotation: None,
            local_scale: None,
            weight: 1.0,
        }];
        let ov_b = vec![BonePoseOverride {
            bone_id: 31086,
            local_translation: Some([0.0, 0.2, 0.0]),
            local_rotation: None,
            local_scale: None,
            weight: 1.0,
        }];

        let cmds = [
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::InjectClothColliders {
                    target_actor: target,
                    source_actor: source,
                    capsules: capsules.clone(),
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SetEuphoriaVelocityHandoff {
                    actor: target,
                    stiffness: 0.75,
                    bone_velocities: bone_vels.clone(),
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor: target,
                    clip_hash: 100,
                    bone_mask: 1,
                    additive: true,
                    weight: 1.0,
                    overrides: ov_a,
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor: target,
                    clip_hash: 101,
                    bone_mask: 2,
                    additive: true,
                    weight: 1.0,
                    overrides: ov_b.clone(),
                },
            },
        ];

        assert_eq!(bridge.execute_commands(1, &cmds), 0);
        assert_eq!(bridge.injected_cloth_colliders(target), Some(&capsules));
        assert_eq!(
            bridge.last_euphoria_handoff(target),
            Some(&(0.75, bone_vels))
        );
        assert_eq!(bridge.last_pose_overrides(target), Some(ov_b.as_slice()));

        let mut snap = WorldSnapshot::default();
        bridge.capture_snapshot(1, &mut snap);
        let spine_pos = snap
            .bones
            .iter()
            .find(|(id, _)| *id == 24818)
            .map(|(_, tf)| tf.position)
            .unwrap();
        let head_pos = snap
            .bones
            .iter()
            .find(|(id, _)| *id == 31086)
            .map(|(_, tf)| tf.position)
            .unwrap();
        let rest = default_biped_bones(
            TransformPod::from_glam(glam::Vec3::ZERO, glam::Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
        );
        let rest_spine = rest.iter().find(|(id, _)| *id == 24818).unwrap().1.position;
        let rest_head = rest.iter().find(|(id, _)| *id == 31086).unwrap().1.position;
        // Both bone_mask=1 (spine) and bone_mask=2 (head) remain active simultaneously
        assert!((spine_pos[2] - (rest_spine[2] + 0.1)).abs() < 1e-4);
        assert!((head_pos[1] - (rest_head[1] + 0.2)).abs() < 1e-4);
    }

    #[test]
    fn first_person_head_visibility_routes_per_frame_and_tracks_on_mock_bridge() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        assert_eq!(bridge.actor_head_visibility(actor), None);

        let cmd = SceneCommand::SetFirstPersonHeadVisibility {
            actor,
            visible: false,
            near_clip_m: 0.03,
        };
        assert_eq!(cmd.channel(), crate::command_queue::CommandChannel::PerFrame);

        let dropped = bridge.execute_commands(
            1,
            &[StampedCommand {
                issued_tick: 1,
                command: cmd,
            }],
        );
        assert_eq!(dropped, 0);
        assert_eq!(bridge.actor_head_visibility(actor), Some((false, 0.03)));

        let stale = EntityHandle::new(9999, 1);
        let dropped_stale = bridge.execute_commands(
            2,
            &[StampedCommand {
                issued_tick: 2,
                command: SceneCommand::SetFirstPersonHeadVisibility {
                    actor: stale,
                    visible: true,
                    near_clip_m: 0.05,
                },
            }],
        );
        assert_eq!(dropped_stale, 1);
        assert_eq!(bridge.actor_head_visibility(stale), None);
    }

    #[test]
    fn domain_commands_stream_ledger_and_prompt_polling_work_on_mock_bridge() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let player = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);

        let cmds = vec![
            StampedCommand {
                issued_tick: 1,
                command: EconomyCommand::AdjustCashCents { delta_cents: 1250 }.into(),
            },
            StampedCommand {
                issued_tick: 1,
                command: PedCommand::GiveWeapon {
                    ped: player,
                    weapon_hash: 0x169F_59F7,
                    ammo: 36,
                    equip_now: true,
                }
                .into(),
            },
            StampedCommand {
                issued_tick: 1,
                command: VehicleCommand::SpawnVehicle {
                    model_hash: 0xDEAD_BEEF,
                    model_name: Some("stagecoach01x".into()),
                    position: [5.0, 5.0, 0.0],
                    heading_deg: 90.0,
                }
                .into(),
            },
            StampedCommand {
                issued_tick: 1,
                command: CameraInputCommand::SetTimeScale { scale: 0.5 }.into(),
            },
            StampedCommand {
                issued_tick: 1,
                command: NativeCommand::RequestStreamAsset {
                    kind: StreamResourceKind::Model,
                    hash: 0x7777,
                    name: Some("prop_lantern".into()),
                }
                .into(),
            },
        ];
        assert_eq!(bridge.execute_commands(1, &cmds), 0);
        assert_eq!(bridge.player_cash_cents(), 1250);
        assert_eq!(bridge.ped_weapons(player), &[(0x169F_59F7, 36)]);
        assert_eq!(bridge.vehicle_count(), 1);
        assert!((bridge.time_scale() - 0.5).abs() < 1e-6);
        assert_eq!(
            bridge.stream_resource_status(StreamResourceKind::Model, 0x7777),
            StreamResourceStatus::Loading
        );

        let mut snap = WorldSnapshot::default();
        bridge.capture_snapshot(2, &mut snap);
        assert_eq!(
            bridge.stream_resource_status(StreamResourceKind::Model, 0x7777),
            StreamResourceStatus::Loaded
        );

        bridge.trigger_prompt_completed(42);
        assert_eq!(bridge.drain_completed_prompts(), vec![42]);
        assert!(bridge.drain_completed_prompts().is_empty());
    }

    #[test]
    fn mock_bridge_tracks_garment_actions_cloth_reset_and_ik_control() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            7,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let stale = EntityHandle::new(999, 1);

        let action = GarmentActionKind::ComponentSwap {
            item_hash: 0xAA11,
            drawable_id: 14,
            texture_id: 3,
            drop_as_prop: false,
        };
        let cmds = [
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::SnapshotActorAppearance { actor, scene: 5 },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyGarmentAction {
                    actor,
                    slot_id: 4,
                    state_id: 2,
                    action,
                    thickness_mm: 4.0,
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
                    disable_torso_ik: false,
                    disable_head_ik: true,
                },
            },
            // Stale handles must be rejected and counted.
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyGarmentAction {
                    actor: stale,
                    slot_id: 4,
                    state_id: 2,
                    action,
                    thickness_mm: 1.0,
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
                    disable_leg_ik: true,
                    disable_torso_ik: true,
                    disable_head_ik: true,
                },
            },
        ];

        assert_eq!(bridge.execute_commands(1, &cmds), 3);
        assert_eq!(bridge.actor_garment_action(actor, 4), Some((2, action, 4.0)));
        assert_eq!(bridge.actor_garment_state(actor, 4), Some((2, 14, 3, 4.0)));
        assert_eq!(bridge.actor_cloth_reset_count(actor), 1);
        assert_eq!(bridge.actor_ik_control(actor), Some((true, false, true)));

        // Appearance restore clears garment action applied after snapshot.
        assert_eq!(
            bridge.execute_commands(
                2,
                &[StampedCommand {
                    issued_tick: 2,
                    command: SceneCommand::RestoreActorAppearance { actor, scene: 5 },
                }]
            ),
            0
        );
        assert_eq!(bridge.actor_garment_action(actor, 4), None);
        assert_eq!(bridge.actor_garment_state(actor, 4), None);
    }

    #[test]
    fn mock_bridge_probe_world_batch_handles_rays_swept_spheres_masks_ignore_and_platforms() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        bridge.set_ground_z(0.0);
        bridge.set_ground_material_hash(0x1111);

        // Stair tread static surface at z = [0.0, 0.20] over x in [1.0, 2.0].
        bridge.add_probe_surface(MockProbeSurface {
            material_hash: 0x2222,
            ..MockProbeSurface::flat_box([1.0, -1.0, 0.0], [2.0, 1.0, 0.20])
        });

        // Moving vehicle deck at z = [0.40, 0.60] over x in [3.0, 5.0].
        let veh = EntityHandle::new(50, 1);
        let veh_tf = TransformPod::from_glam(
            glam::Vec3::new(4.0, 0.0, 0.50),
            glam::Quat::from_rotation_z(0.5),
        );
        bridge.add_probe_surface(MockProbeSurface {
            min: [3.0, -1.0, 0.40],
            max: [5.0, 1.0, 0.60],
            normal: [0.0, 0.0, 1.0],
            entity: Some(veh),
            entity_kind: ProbeEntityKind::Vehicle,
            entity_transform: Some(veh_tf),
            material_hash: 0x3333,
        });

        let reqs = [
            // 0: Ray hits base floor at z = 0.0.
            WorldProbeRequest {
                start: [0.0, 0.0, 1.0],
                end: [0.0, 0.0, -1.0],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: Vec::new(),
            },
            // 1: Swept sphere (r=0.05) hits stair tread top at z = 0.20 (center travels 0.75m).
            WorldProbeRequest {
                start: [1.5, 0.0, 1.0],
                end: [1.5, 0.0, -0.5],
                shape: WorldProbeShape::SweptSphere { radius_m: 0.05 },
                mask: WorldProbeMask::WORLD,
                ignore: Vec::new(),
            },
            // 2: Ray hits vehicle deck with entity_transform preserved.
            WorldProbeRequest {
                start: [4.0, 0.0, 1.2],
                end: [4.0, 0.0, -0.5],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: Vec::new(),
            },
            // 3: Same ray ignoring vehicle falls through to base ground at z = 0.0.
            WorldProbeRequest {
                start: [4.0, 0.0, 1.2],
                end: [4.0, 0.0, -0.5],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: vec![veh],
            },
            // 4: Mask WORLD only ignores Vehicle deck and hits base ground at z = 0.0.
            WorldProbeRequest {
                start: [4.0, 0.0, 1.2],
                end: [4.0, 0.0, -0.5],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::WORLD,
                ignore: Vec::new(),
            },
            // 5: Non-finite swept sphere radius returns None cleanly.
            WorldProbeRequest {
                start: [0.0, 0.0, 1.0],
                end: [0.0, 0.0, -1.0],
                shape: WorldProbeShape::SweptSphere { radius_m: f32::NAN },
                mask: WorldProbeMask::WORLD,
                ignore: Vec::new(),
            },
        ];

        let hits = bridge.probe_world_batch(&reqs);
        assert_eq!(hits.len(), 6);

        let h0 = hits[0].unwrap();
        assert!((h0.position[2] - 0.0).abs() < 1e-5);
        assert!((h0.distance - 1.0).abs() < 1e-5);
        assert_eq!(h0.material_hash, 0x1111);
        assert_eq!(h0.entity_kind, ProbeEntityKind::StaticWorld);

        let h1 = hits[1].unwrap();
        assert!((h1.position[2] - 0.20).abs() < 1e-5);
        assert!((h1.distance - 0.75).abs() < 1e-5);
        assert_eq!(h1.normal, [0.0, 0.0, 1.0]);
        assert_eq!(h1.material_hash, 0x2222);

        let h2 = hits[2].unwrap();
        assert!((h2.position[2] - 0.60).abs() < 1e-5);
        assert_eq!(h2.hit_entity, Some(veh));
        assert_eq!(h2.entity_kind, ProbeEntityKind::Vehicle);
        assert_eq!(h2.entity_transform, Some(veh_tf));
        assert_eq!(h2.material_hash, 0x3333);

        let h3 = hits[3].unwrap();
        assert!((h3.position[2] - 0.0).abs() < 1e-5);
        assert_eq!(h3.hit_entity, None);

        let h4 = hits[4].unwrap();
        assert!((h4.position[2] - 0.0).abs() < 1e-5);
        assert_eq!(h4.entity_kind, ProbeEntityKind::StaticWorld);

        assert!(hits[5].is_none());
    }

    fn spawn_standing(bridge: &mut MockBridge, seed: u64, x: f32) -> EntityHandle {
        let z = bridge.terrain_height_at(x, 0.0);
        bridge.spawn_actor(
            seed,
            TransformPod::from_glam(glam::Vec3::new(x, 0.0, z), glam::Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        )
    }

    #[test]
    fn mock_world_perception_reports_12_degree_hillside_per_contact() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        bridge.set_terrain_slope_deg(12.0);
        let tan = 12.0f32.to_radians().tan();
        let actor = spawn_standing(&mut bridge, 1, 1.0);
        let mut snap = WorldSnapshot::with_capacity(4, 64, 4, 4);
        bridge.capture_snapshot(1, &mut snap);

        let t = snap.world_perception.terrain_for(actor).expect("terrain");
        assert!((t.slope_deg - 12.0).abs() < 0.05, "{}", t.slope_deg);
        assert!(t.avg_normal[0] < -0.2 && t.avg_normal[2] > 0.97);
        for s in [&t.pelvis, &t.left_foot, &t.right_foot, &t.left_knee, &t.right_knee] {
            assert!(s.valid);
            let expect = tan * s.point_world[0];
            assert!((s.ground_z - expect).abs() < 1e-3, "{} vs {expect}", s.ground_z);
            assert!((s.clearance_m - (s.point_world[2] - s.ground_z)).abs() < 1e-5);
        }
        assert_eq!(snap.world_perception.tick, 1);
        assert_eq!(snap.world_perception.actor_dimensions.len(), 1);
        // Probes through the public bridge API agree with `terrain_height_at`.
        let hit = bridge
            .raycast_surface([2.0, 0.5, 3.0], [0.0, 0.0, -1.0], 6.0, &[])
            .unwrap();
        assert!((hit.position[2] - bridge.terrain_height_at(2.0, 0.5)).abs() < 1e-4);
        // Flat terrain restores a zero slope.
        bridge.set_terrain_slope_deg(0.0);
        bridge.capture_snapshot(2, &mut snap);
        assert!(snap.world_perception.terrain_for(actor).unwrap().slope_deg < 1e-3);
    }

    #[test]
    fn mock_world_perception_reports_obstacles_affordances_vehicles_and_peds() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = spawn_standing(&mut bridge, 1, 0.0);
        let bystander = bridge.spawn_actor(
            2,
            TransformPod::from_glam(glam::Vec3::new(0.0, 3.0, 0.0), glam::Quat::IDENTITY),
            SkeletonMetrics::preset_average(),
            false,
        );
        // Scene is capped at 4 actors, so fill the first four slots with the actor + 3 fillers
        // would hide the bystander; instead keep both in scene and check dimensions below.
        bridge.set_mock_obstacles(vec![
            MockObstacle::new(ObstacleKind::Wall, [3.0, 0.0, 1.5], [0.1, 3.0, 1.5]),
            MockObstacle::new(ObstacleKind::Furniture, [1.5, 0.0, 0.37], [0.4, 0.6, 0.37]),
            MockObstacle::new(ObstacleKind::StaticWorld, [0.0, -2.0, 0.225], [1.0, 0.25, 0.225]),
        ]);
        let veh = bridge.spawn_vehicle(
            0xCAFE,
            1,
            TransformPod::from_glam(glam::Vec3::new(-4.0, 0.0, 0.8), glam::Quat::IDENTITY),
            4,
        );
        let mut snap = WorldSnapshot::with_capacity(4, 64, 4, 4);
        bridge.capture_snapshot(1, &mut snap);
        let wp = &snap.world_perception;

        // Both actors are scene actors (<= 4) so neither is reported as a ped obstacle.
        assert_eq!(wp.actor_terrain.len(), 2);
        assert_eq!(wp.actor_dimensions.len(), 2);
        assert!(wp.dimensions_for(bystander).is_some());
        assert!(wp.obstacles.windows(2).all(|w| w[0].nearest_dist_m <= w[1].nearest_dist_m));

        let table = wp.obstacles.iter().find(|o| o.kind == ObstacleKind::Furniture).unwrap();
        assert!((table.nearest_dist_m - 1.1).abs() < 1e-4);
        assert!(table.normal_toward_actor[0] < -0.99);
        let wall = wp.obstacles.iter().find(|o| o.kind == ObstacleKind::Wall).unwrap();
        assert!((wall.nearest_dist_m - 2.9).abs() < 1e-4);
        let low = wp.obstacles.iter().find(|o| o.kind == ObstacleKind::StaticWorld).unwrap();
        assert!((low.nearest_dist_m - 1.75).abs() < 1e-4);
        let vehicle = wp.obstacles.iter().find(|o| o.entity == Some(veh)).unwrap();
        assert_eq!(vehicle.kind, ObstacleKind::Vehicle);

        let kinds: Vec<&str> = wp.affordances.iter().map(|a| a.kind.as_str()).collect();
        for k in ["counter", "wall", "bench", "vehicle"] {
            assert!(kinds.contains(&k), "{k} missing in {kinds:?}");
        }
        let counter = wp.affordances.iter().find(|a| a.kind == "counter").unwrap();
        assert!((counter.height_above_ground_m - 0.74).abs() < 0.02);
        assert!((counter.edge_world[0] - 1.1).abs() < 1e-4);

        // Obstacles are real probe geometry.
        let hit = bridge
            .raycast_surface([0.0, 0.0, 0.5], [1.0, 0.0, 0.0], 5.0, &[])
            .unwrap();
        assert!((hit.position[0] - 1.1).abs() < 1e-4);

        // Explicit affordances are appended verbatim.
        bridge.set_mock_affordances(vec![PerceivedAffordance {
            id: 77,
            kind: "ledge".into(),
            edge_world: [0.0, 5.0, 1.0],
            normal: [0.0, -1.0, 0.0],
            height_above_ground_m: 1.0,
            free_depth_m: 0.5,
            span_m: 2.0,
            parent_entity: None,
        }]);
        bridge.capture_snapshot(2, &mut snap);
        assert!(snap.world_perception.affordances.iter().any(|a| a.id == 77));
        // Scene actors are not obstacles of each other.
        assert!(!snap
            .world_perception
            .obstacles
            .iter()
            .any(|o| o.entity == Some(actor)));
    }

    #[test]
    fn mock_world_perception_caps_scene_at_four_actors_and_reports_the_rest_as_peds() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let mut handles = Vec::new();
        for i in 0..5u32 {
            handles.push(spawn_standing(&mut bridge, u64::from(i), i as f32 * 1.0));
        }
        let mut snap = WorldSnapshot::with_capacity(8, 128, 4, 4);
        bridge.capture_snapshot(1, &mut snap);
        let wp = &snap.world_perception;
        assert_eq!(wp.actor_terrain.len(), 4);
        let ped = wp.obstacles.iter().find(|o| o.kind == ObstacleKind::Ped).unwrap();
        assert_eq!(ped.entity, Some(handles[4]));
        assert_eq!(wp.obstacles.iter().filter(|o| o.kind == ObstacleKind::Ped).count(), 1);
    }

    #[test]
    fn capture_world_perception_trait_path_matches_snapshot_path_and_can_be_disabled() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        bridge.set_terrain_slope_deg_toward(8.0, 90.0);
        bridge.add_mock_obstacle(MockObstacle::new(
            ObstacleKind::Prop,
            [1.2, 0.2, 0.5],
            [0.3, 0.3, 0.5],
        ));
        let _actor = spawn_standing(&mut bridge, 1, 0.0);
        let mut snap = WorldSnapshot::with_capacity(4, 64, 4, 4);
        bridge.capture_snapshot(9, &mut snap);
        let via_snapshot = snap.world_perception.clone();
        assert!(via_snapshot.actor_terrain[0].avg_normal[1] < -0.1);

        let mut out = WorldPerceptionSnapshot {
            obstacle_scan_tick: Some(9),
            obstacle_scan_evidence: crate::ObstacleScanEvidence::VerifiedFixedBoxes { expected: 1 },
            ..Default::default()
        };
        bridge.capture_world_perception(9, &snap.actors, &mut out);
        assert_eq!(out.obstacle_scan_tick, None);
        assert_eq!(out, via_snapshot);

        bridge.set_world_perception_enabled(false);
        bridge.capture_snapshot(10, &mut snap);
        assert!(snap.world_perception.actor_terrain.is_empty());
        assert!(snap.world_perception.obstacles.is_empty());
    }

    #[test]
    fn mock_export_rig_calibration_is_deterministic_and_self_consistent() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = spawn_standing(&mut bridge, 1, 0.0);
        let props = vec![
            "prop_bottle".to_string(),
            "  ".to_string(),
            "prop_bottle".to_string(),
            "prop_knife".to_string(),
        ];
        let a = bridge.export_rig_calibration(actor.raw, &props).unwrap();
        let b = bridge.export_rig_calibration(actor.raw, &props).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.schema_version, RIG_CALIBRATION_SCHEMA_VERSION);
        assert_eq!(a.actor_handle, actor.raw);
        assert_eq!(a.total_bones, 22);
        assert_eq!(a.bones.len(), 22);
        assert_eq!(a.sub_skeletons.len(), 1);
        assert_eq!(a.bones[0].name, "SKEL_ROOT");
        assert_eq!(a.bones[0].parent_index, -1);
        // Parent links resolve and child rest = parent rest + default local offset.
        for bone in a.bones.iter().skip(1) {
            let p = &a.bones[bone.parent_index as usize];
            for i in 0..3 {
                let expect = p.rest_obj_pos[i] + bone.default_pos[i];
                assert!((bone.rest_obj_pos[i] - expect).abs() < 1e-5, "{}", bone.name);
            }
            assert_eq!(bone.canonical_bone_id, Some(bone.engine_bone_id));
        }
        let pelvis = a.bones.iter().find(|b| b.name == "SKEL_Pelvis").unwrap();
        let sk = SkeletonMetrics::preset_average();
        assert!((pelvis.rest_obj_pos[2] - f32::from(sk.pelvis_height_mm) / 1000.0).abs() < 1e-4);
        assert_eq!(a.prop_sockets.len(), 2);
        assert_eq!(a.prop_sockets[0].bone_name, "PH_L_Hand");
        assert_eq!(a.prop_sockets[1].bone_name, "PH_R_Hand");
        let ids: Vec<&str> = a.landmarks.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(
            ids,
            ["face.mouth_center", "face.nose_tip", "face.jaw_hinge", "pelvis.corridor_entry"]
        );
        assert_eq!(a.prop_geometries.len(), 2);
        assert_eq!(a.prop_geometries[0].model_name, "prop_bottle");
        assert_eq!(a.prop_geometries[0].model_hash, joaat("prop_bottle"));
        assert!(a.prop_geometries[0].length_m > 0.15);
        // JSON round trip.
        let json = serde_json::to_string(&a).unwrap();
        let back: RigCalibration = serde_json::from_str(&json).unwrap();
        assert_eq!(back, a);
        // Unknown actor fails; raw 0 picks the first/player actor.
        assert!(bridge.export_rig_calibration(9999, &[]).is_err());
        assert_eq!(bridge.export_rig_calibration(0, &[]).unwrap().actor_handle, actor.raw);
    }

    #[test]
    fn mock_reports_what_it_simulates_and_refuses_what_a_test_switches_off() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            7,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );

        // Everything the mock simulates is supported; it has no renderer for custom bodies.
        let live = bridge.capabilities().live;
        assert_eq!(live, MockBridge::SIMULATED_CAPABILITIES);
        assert!(live.contains(Capability::GarmentState));
        assert!(live.contains(Capability::SkeletonPose));
        assert!(!live.contains(Capability::CustomBodyDraw));

        let garment = |state| StampedCommand {
            issued_tick: 1,
            command: SceneCommand::SetGarmentState {
                actor,
                slot: 3,
                state,
                drawable: 4,
                texture: 1,
                thickness_mm: 2.0,
            },
        };
        let pose = |weight| StampedCommand {
            issued_tick: 1,
            command: SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash: 10,
                bone_mask: 20,
                additive: false,
                weight,
                overrides: vec![BonePoseOverride {
                    bone_id: 57005,
                    local_translation: None,
                    local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                    local_scale: None,
                    weight: 1.0,
                }],
            },
        };

        // Supported: simulated, and nothing to report.
        bridge.execute_commands(1, &[garment(1), pose(1.0)]);
        assert_eq!(bridge.actor_garment_state(actor, 3).map(|g| g.0), Some(1));
        assert_eq!(bridge.pose_override_apply_count(), 1);
        assert!(bridge.take_op_report().is_empty());

        // Garment state off: the command changes nothing and the refusal is reported once
        // per drain, however many commands were refused.
        bridge.set_capability(Capability::GarmentState, false);
        assert!(!bridge.capabilities().live.contains(Capability::GarmentState));
        bridge.execute_commands(2, &[garment(3), garment(3), pose(1.0)]);
        assert_eq!(bridge.actor_garment_state(actor, 3).map(|g| g.0), Some(1));
        assert_eq!(bridge.pose_override_apply_count(), 2);
        let report = bridge.take_op_report();
        assert_eq!(
            report.unsupported_ops().collect::<Vec<_>>(),
            vec![BridgeOp::GarmentState]
        );
        assert!(bridge.take_op_report().is_empty());

        // Skeleton pose off: a pose layer is refused, but clearing one is never reported.
        bridge.set_capability(Capability::SkeletonPose, false);
        bridge.execute_commands(3, &[pose(1.0), pose(0.0)]);
        assert_eq!(bridge.pose_override_apply_count(), 2);
        let report = bridge.take_op_report();
        assert_eq!(
            report.unsupported_ops().collect::<Vec<_>>(),
            vec![BridgeOp::BonePoseOverrides]
        );

        // Probes miss while world probes are off, and hit again once they are back.
        assert!(bridge
            .raycast_surface([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], 3.0, &[])
            .is_some());
        bridge.set_capability(Capability::WorldProbe, false);
        assert!(bridge
            .raycast_surface([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], 3.0, &[])
            .is_none());
        let reqs = [WorldProbeRequest {
            start: [0.0, 0.0, 1.0],
            end: [0.0, 0.0, -1.0],
            shape: WorldProbeShape::Ray,
            mask: WorldProbeMask::GROUND_DEFAULT,
            ignore: Vec::new(),
        }];
        assert_eq!(bridge.probe_world_batch(&reqs), vec![None]);
        bridge.set_capability(Capability::WorldProbe, true);
        assert!(bridge.probe_world_batch(&reqs)[0].is_some());

        // Switching the base off switches everything off: no command is simulated at all.
        bridge.set_capability(Capability::GarmentState, true);
        bridge.set_capability(Capability::GameCommands, false);
        assert_eq!(bridge.capabilities().live, CapabilitySet::EMPTY);
        bridge.execute_commands(
            4,
            &[
                garment(2),
                StampedCommand {
                    issued_tick: 4,
                    command: SceneCommand::SetAmbientAiLock {
                        actor,
                        locked: true,
                    },
                },
            ],
        );
        assert_eq!(bridge.actor_garment_state(actor, 3).map(|g| g.0), Some(1));
        assert_eq!(bridge.ai_locked_count(), 0);
        assert!(bridge.take_op_report().is_unsupported(BridgeOp::GarmentState));
    }

    #[test]
    fn mock_pre_ik_bones_excludes_closed_loop_procedural_layers() {
        use crate::{bones::SKEL_SPINE1, hash_canonical_str};

        let mut bridge = MockBridge::default();
        let actor = bridge.spawn_actor(
            17,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );

        let base_rot = glam::Quat::from_rotation_x(0.25).normalize();
        let proc_rot = glam::Quat::from_rotation_x(0.45).normalize();
        let cmds = [
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash: hash_canonical_str("clips/authored_base.bclip"),
                    bone_mask: hash_canonical_str("base_mask"),
                    additive: false,
                    weight: 1.0,
                    overrides: vec![BonePoseOverride::new(
                        SKEL_SPINE1,
                        None,
                        Some(base_rot.to_array()),
                        1.0,
                    )],
                },
            },
            StampedCommand {
                issued_tick: 1,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash: hash_canonical_str("__backlot_spatial_graph:clip"),
                    bone_mask: hash_canonical_str("__backlot_spatial_graph"),
                    additive: true,
                    weight: 1.0,
                    overrides: vec![BonePoseOverride::new(
                        SKEL_SPINE1,
                        None,
                        Some(proc_rot.to_array()),
                        1.0,
                    )],
                },
            },
        ];
        assert_eq!(bridge.execute_commands(1, &cmds), 0);

        let mut snap = WorldSnapshot::default();
        bridge.capture_snapshot(1, &mut snap);
        let a_snap = snap.actors.iter().find(|a| a.handle == actor).unwrap();
        let post_rot = snap
            .bones_for(a_snap)
            .iter()
            .find(|&&(id, _)| id == SKEL_SPINE1)
            .unwrap()
            .1
            .rotation_quat();
        let pre_rot = snap
            .pre_ik_bones_for(a_snap)
            .iter()
            .find(|&&(id, _)| id == SKEL_SPINE1)
            .unwrap()
            .1
            .rotation_quat();

        // Post-IK snapshot includes the additive spatial-graph layer; pre-IK excludes it.
        let post_vs_pre_deg = post_rot.angle_between(pre_rot).to_degrees();
        assert!(
            post_vs_pre_deg > 15.0,
            "expected closed-loop spatial graph layer in bones_for only (diff={post_vs_pre_deg:.2}deg)"
        );

        // Zeroing the spatial graph layer leaves post and pre-IK aligned to the base clip.
        let zero_proc = [StampedCommand {
            issued_tick: 2,
            command: SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash: hash_canonical_str("__backlot_spatial_graph:clip"),
                bone_mask: hash_canonical_str("__backlot_spatial_graph"),
                additive: true,
                weight: 0.0,
                overrides: vec![],
            },
        }];
        assert_eq!(bridge.execute_commands(2, &zero_proc), 0);
        bridge.capture_snapshot(2, &mut snap);
        let a_snap2 = snap.actors.iter().find(|a| a.handle == actor).unwrap();
        let post_rot2 = snap
            .bones_for(a_snap2)
            .iter()
            .find(|&&(id, _)| id == SKEL_SPINE1)
            .unwrap()
            .1
            .rotation_quat();
        let pre_rot2 = snap
            .pre_ik_bones_for(a_snap2)
            .iter()
            .find(|&&(id, _)| id == SKEL_SPINE1)
            .unwrap()
            .1
            .rotation_quat();
        assert!(
            post_rot2.angle_between(pre_rot2).to_degrees() < 0.01,
            "post and pre-IK should match once procedural layer zeros"
        );
        assert!(
            pre_rot2.angle_between(pre_rot).to_degrees() < 0.01,
            "pre-IK bone must remain invariant when closed-loop layer toggles"
        );
    }
}
