use serde::{Deserialize, Serialize};

use crate::{calibration::RigCalibration, TickId};

pub const DEFAULT_STUDIO_IPC_PORT: u16 = 7879;
pub const MAX_IPC_LINE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DumpKind {
    Natives,
    Skeleton,
    AnimDicts,
    Anchors,
    Databinding,
    Events,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveStructDiffEntry {
    pub offset: usize,
    pub size: u8,
    pub before_u64: u64,
    pub after_u64: u64,
    pub before_f32: Option<f32>,
    pub after_f32: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveSessionStatus {
    pub attached: bool,
    pub single_player_safe: bool,
    pub game_build: String,
    pub tick: TickId,
    pub active_scenes: usize,
    pub loaded_packs: usize,
    pub loaded_plugins: usize,
    pub core_generation: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_dll_path: Option<String>,
    pub core_loaded_unix_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_core_reload_error: Option<String>,
}

impl Default for LiveSessionStatus {
    fn default() -> Self {
        Self {
            attached: false,
            single_player_safe: true,
            game_build: "headless".into(),
            tick: 0,
            active_scenes: 0,
            loaded_packs: 0,
            loaded_plugins: 0,
            core_generation: 0,
            core_dll_path: None,
            core_loaded_unix_ms: 0,
            last_core_reload_error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveActorSummary {
    pub handle_raw: u32,
    pub handle_gen: u32,
    pub pos: [f32; 3],
    pub bone_count: u16,
    pub in_combat: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveWorldSummary {
    pub tick: TickId,
    pub sim_time_sec: f64,
    pub actors: Vec<LiveActorSummary>,
    pub loaded_dict_count: usize,
    pub player_handle_raw: u32,
    pub focused_handle_raw: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_pos: Option<[f32; 3]>,
    pub camera_fov_deg: f32,
    pub backend_mode: String,
}

/// Typed argument for live remote native invocation (`StudioIpcRequest::CallNative`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "v", rename_all = "snake_case")]
pub enum LiveNativeArg {
    Int(i64),
    Float(f32),
    Bool(bool),
    Str(String),
}

/// Single entry inside [`StudioIpcRequest::CallNativeBatch`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveNativeCallSpec {
    pub name_or_hash: String,
    #[serde(default)]
    pub args: Vec<LiveNativeArg>,
}

/// Decoded return value from a live script-fiber native invocation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveNativeCallResult {
    pub ok: bool,
    pub native_name: String,
    pub native_hash_hex: String,
    pub ret_raw: [u64; 3],
    pub ret_i32: i32,
    pub ret_f32: f32,
    pub ret_bool: bool,
    pub ret_vec3: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Single entry in the live native / animation / camera trace ring buffer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveNativeTraceEntry {
    pub seq: u64,
    pub tick: TickId,
    pub op: String,
    pub detail: String,
    pub ok: bool,
}

/// Sampled bone entry returned by `StudioIpcRequest::InspectSkeleton` comparing direct
/// `crSkeleton` memory reads against `GET_PED_BONE_COORDS`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveSkeletonBoneSample {
    pub name: String,
    pub canonical_bone_id: u16,
    pub engine_bone_id: u16,
    pub bone_index: u16,
    pub parent_index: i16,
    pub object_pos: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_rot: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_rot: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_pos: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computed_world_pos: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_world_pos: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_m: Option<f32>,
}

/// Live Stage-1 `crFrame` DOF writability census captured inside `crmtNodeExpressions::Task`
/// (Spike 0.2 diagnostic verifying which canonical & helper bones carry writable `crFrame` slots).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveCrFrameDofCensus {
    pub frame_size: u32,
    pub num_dofs: u32,
    pub has_pose_entries: bool,
    pub samples: u64,
    pub mover_trans_writable: bool,
    pub mover_rot_writable: bool,
    pub canonical_rot_writable: Vec<String>,
    pub canonical_rot_missing: Vec<String>,
    pub canonical_trans_writable: Vec<String>,
    pub helper_rot_writable: Vec<String>,
}

/// Single controlled bone rotation override for Stage-1 pre-expression `.yed` probe tests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreExprTestBone {
    pub bone_name: String,
    pub euler_xyz_deg: [f32; 3],
}

/// Full read-only `crSkeleton` diagnostic + `crSkeleton::Update` hook telemetry payload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveSkeletonInspectResult {
    pub ok: bool,
    pub entity_id: i32,
    pub entity_ptr_hex: String,
    pub cr_skeleton_ptr_hex: String,
    pub transforms_ptr_hex: String,
    pub num_sub_skeletons: u32,
    pub total_bones: u32,
    pub skel_scale: f32,
    pub hook_installed: bool,
    pub hook_write_enabled: bool,
    pub hook_update_va_hex: String,
    pub hook_handle_to_entity_va_hex: String,
    pub hook_total_calls: u64,
    pub hook_matched_calls: u64,
    #[serde(default)]
    pub hook_bones_written: u64,
    #[serde(default)]
    pub hook_post_facial_written: u64,
    #[serde(default)]
    pub hook_pre_expr_calls: u64,
    #[serde(default)]
    pub hook_pre_expr_dofs_written: u64,
    #[serde(default)]
    pub hook_ik_pins_solved: u64,
    #[serde(default)]
    pub hook_six_dof_solved: u64,
    #[serde(default)]
    pub six_dof_wrist_clamped_count: u64,
    #[serde(default)]
    pub max_elbow_twist_deg: f32,
    #[serde(default)]
    pub pre_ik_vs_post_ik_max_err_mm: f32,
    pub hook_self_collision_pushouts: u64,
    pub hook_seh_faults: u64,
    /// Per composite sub-skeleton `[sub_index, bone_count, attach_bone_index]`.
    pub sub_skeleton_attachments: Vec<[u32; 3]>,
    /// Frozen standing `foot_floor_z` from `live_skeleton_cache` (when cached).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_foot_floor_z: Option<f32>,
    /// Bone indices currently queued in `ResolvedPoseLayer`s for this actor (X-ray visibility).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_layer_bone_indices: Vec<u16>,
    /// Resolved `@role:face.*` live facial bone bindings (plus sample `sub1` names if unresolved).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facial_roles: Vec<String>,
    pub bones: Vec<LiveSkeletonBoneSample>,
    /// Stage-1 `crFrame` DOF writability census captured inside `crmtNodeExpressions::Task`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cr_frame_census: Option<LiveCrFrameDofCensus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LivePluginProfileEntry {
    pub plugin_id: String,
    pub plugin_id_hash: u64,
    pub call_count: u64,
    pub avg_us: f64,
    pub ema_us: f64,
    pub max_us: u64,
    pub error_count: u64,
    pub disabled_hooks: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveCorridorTelemetryEntry {
    pub scene_id: u64,
    pub corridor_id: String,
    pub depth_m: f32,
    pub normalized_depth: f32,
    pub radial_offset_m: [f32; 2],
    pub radial_strain: f32,
    pub axial_velocity_mps: f32,
    pub entry_contact: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveLeaseEntry {
    pub scene_id: u64,
    pub actor_raw: u32,
    pub actor_gen: u32,
    pub role: String,
    pub lease_state: String,
    pub current_node: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveLayerTraceEntry {
    pub actor_raw: u32,
    pub actor_gen: u32,
    pub pack_id: String,
    pub layer_id: String,
    pub slot: String,
    pub priority: u8,
    pub matched: bool,
    pub selected: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveTelemetryPayload {
    pub tick: TickId,
    pub sim_time_sec: f64,
    pub corridors: Vec<LiveCorridorTelemetryEntry>,
    pub leases: Vec<LiveLeaseEntry>,
    pub layer_traces: Vec<LiveLayerTraceEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveBootSelfTestSummary {
    pub passed: bool,
    pub total_checks: usize,
    pub failed_checks: usize,
    pub details: Vec<String>,
}

/// Real-time host frame/tick budget & subsystem breakdown telemetry for Perf HUD & Studio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LivePerfSummary {
    pub tick: TickId,
    pub sample_count: u64,
    pub frame_budget_us: u64,
    pub total_ema_us: f64,
    pub total_max_us: u64,
    pub budget_percent: f32,
    pub estimated_fps: f32,
    pub bridge_ema_us: f64,
    pub stage_ema_us: f64,
    pub cast_ema_us: f64,
    pub audio_ema_us: f64,
    pub hooks_ema_us: f64,
    pub overlay_ema_us: f64,
    pub present_count: u64,
    pub gpu_draws_completed: u64,
    pub overlay_command_count: u64,
    pub viewport_w: u32,
    pub viewport_h: u32,
    pub safe_mode_active: bool,
}

impl Default for LivePerfSummary {
    fn default() -> Self {
        Self {
            tick: 0,
            sample_count: 0,
            frame_budget_us: 16_667,
            total_ema_us: 0.0,
            total_max_us: 0,
            budget_percent: 0.0,
            estimated_fps: 60.0,
            bridge_ema_us: 0.0,
            stage_ema_us: 0.0,
            cast_ema_us: 0.0,
            audio_ema_us: 0.0,
            hooks_ema_us: 0.0,
            overlay_ema_us: 0.0,
            present_count: 0,
            gpu_draws_completed: 0,
            overlay_command_count: 0,
            viewport_w: 1920,
            viewport_h: 1080,
            safe_mode_active: false,
        }
    }
}

/// Single structured log entry forwarded to Studio Live Logs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveLogEntry {
    pub seq: u64,
    pub ts_ms: u64,
    pub level: String,
    pub target: String,
    pub msg: String,
}

/// Streaming entry for a single retained RAGE `animDict`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveStreamDictEntry {
    pub dict_hash_hex: String,
    pub refcount: u32,
    pub active_scene_pinned: bool,
    pub resident_in_snapshot: bool,
}

/// Snapshot of AnimDict refcounts, VFS mounts/pools, and quarantined packs for Studio Streaming tab.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveStreamingSnapshot {
    pub tick: TickId,
    pub tracked_dict_count: usize,
    pub resident_dict_count: usize,
    pub loaded_bclip_count: usize,
    pub vfs_mount_count: usize,
    pub vfs_patched_doc_count: usize,
    pub pool_bump_count: usize,
    pub quarantined_pack_ids: Vec<String>,
    pub dicts: Vec<LiveStreamDictEntry>,
}

/// Live status of an in-process backbuffer/window frame capture session inside `Backlot.asi`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveFrameCaptureStatus {
    pub active: bool,
    pub done: bool,
    pub session_id: u64,
    pub out_dir: String,
    pub target_frames: u32,
    pub target_fps: u32,
    pub max_width: u32,
    pub captured_frames: u32,
    pub written_frames: u32,
    pub dropped_frames: u32,
    pub width: u32,
    pub height: u32,
    pub backend: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StudioIpcRequest {
    Ping,
    GetStatus,
    GetLiveSnapshot,
    StartPoseCapture {
        plan: Box<crate::pose_capture::PoseCapturePlan>,
    },
    ReadPoseCapture {
        capture_id: u64,
        #[serde(default)]
        after_seq: u64,
    },
    StopPoseCapture {
        capture_id: u64,
    },
    /// Cancel only this collector's window. Numeric IDs restart after reload.
    CancelPoseCapture {
        capture_id: u64,
        plan: Box<crate::pose_capture::PoseCapturePlan>,
        core_generation: u32,
        core_loaded_unix_ms: u64,
    },
    GetProfilerStats,
    SetNudge {
        scene_id: String,
        dy_mm: f32,
        dz_mm: f32,
    },
    TriggerDump {
        kind: DumpKind,
    },
    GetLiveTelemetry,
    JumpToNode {
        scene_id: u64,
        node_id: String,
        match_mode: u8,
    },
    HotReloadPacks,
    SetGarmentState {
        actor_raw: u64,
        slot: u8,
        state: u8,
    },
    GetBootSelfTest,
    StructProbeCapture {
        label: String,
        base_addr: u64,
        len: usize,
    },
    StructProbeDiff {
        before_label: String,
        after_label: String,
    },
    GetPerfSummary,
    GetLiveLogs {
        #[serde(default)]
        after_seq: u64,
        #[serde(default)]
        min_level: Option<String>,
        #[serde(default)]
        limit: usize,
    },
    GetStreamingStats,
    /// Invoke a resolved RAGE native synchronously on the live script fiber.
    CallNative {
        name_or_hash: String,
        #[serde(default)]
        args: Vec<LiveNativeArg>,
    },
    /// Invoke up to 32 resolved RAGE natives atomically in the exact same script-fiber tick.
    CallNativeBatch {
        #[serde(default)]
        calls: Vec<LiveNativeCallSpec>,
    },
    /// Fetch recent native / animation / camera trace entries from the live ring buffer.
    GetNativeTrace {
        #[serde(default)]
        limit: usize,
    },
    /// Inject a virtual-key press (`VK_*`) into the live overlay input ring.
    InjectKey {
        vk: u32,
    },
    /// Inspect an entity's live `crSkeleton` (read-only memory vs `GET_PED_BONE_COORDS`) and
    /// optionally toggle `crSkeleton::Update` bone writes for safe A/B testing.
    InspectSkeleton {
        #[serde(default)]
        actor_raw: u32,
        #[serde(default)]
        set_write_enabled: Option<bool>,
    },
    /// Start an in-process backbuffer/window PNG sequence capture inside `Backlot.asi`.
    StartFrameCapture {
        out_dir: String,
        #[serde(default)]
        frame_count: u32,
        #[serde(default)]
        fps: u32,
        #[serde(default)]
        max_width: u32,
    },
    /// Poll status of the active or most recent in-process frame capture session.
    GetFrameCaptureStatus,
    /// Stop any active in-process frame capture session and flush queued frames.
    StopFrameCapture,
    /// Export full live `crSkeletonData` calibration (`sub0`+`sub1`, `PH_*` sockets, facial landmarks, props).
    ExportRigCalibration {
        #[serde(default)]
        actor_raw: u32,
        #[serde(default)]
        prop_models: Vec<String>,
    },
    /// Attach, update, or clear a custom `.bmesh` body mesh and cutaway visualization on a live actor.
    SetActorCustomBody {
        actor_handle: u64,
        #[serde(default)]
        bmesh_path: Option<String>,
        #[serde(default)]
        hide_vanilla: bool,
        #[serde(default)]
        cutaway_mode: bool,
    },
    /// Directly start a loaded scene by ID (bare or `pack:scene`), auto-binding `[player, nearest_npc]`
    /// when `actor_handles` is omitted.
    StartScene {
        scene_id: String,
        #[serde(default)]
        actor_handles: Vec<u32>,
    },
    /// Stop an active scene instance by ID, or stop all active scenes when `scene_id` is omitted.
    StopScene {
        #[serde(default)]
        scene_id: Option<u64>,
    },
    /// Activate, update, or release a physics-coupled Direct Touch spring grab on an actor bone.
    DirectTouchGrab {
        #[serde(default)]
        scene_id: Option<u64>,
        actor_handle: u32,
        bone_name: String,
        #[serde(default)]
        target_world: [f32; 3],
        #[serde(default)]
        stiffness_scale: Option<f32>,
        #[serde(default)]
        release: bool,
    },
    /// Inject a bounded linear impulse (`N*s`) via Direct Touch admittance ODE.
    DirectTouchImpulse {
        #[serde(default)]
        scene_id: Option<u64>,
        actor_handle: u32,
        bone_name: String,
        impulse_ns: [f32; 3],
    },
    /// Create, update, or remove an XPBD distance tether binding an actor bone to a world anchor.
    XpbdTether {
        #[serde(default)]
        scene_id: Option<u64>,
        tether_id: u64,
        #[serde(default)]
        actor_handle: u32,
        #[serde(default)]
        bone_name: String,
        #[serde(default)]
        anchor_world: [f32; 3],
        #[serde(default)]
        max_length_m: f32,
        #[serde(default)]
        compliance: f32,
        #[serde(default)]
        remove: bool,
    },
    /// Control an interactive in-engine Pose & Spline Composer session (Epic #27).
    PoseComposer {
        action: String,
        #[serde(default)]
        clip_id: Option<String>,
        #[serde(default)]
        pack_id: Option<String>,
        #[serde(default)]
        fps: Option<u16>,
        #[serde(default)]
        looping: Option<bool>,
        #[serde(default)]
        time_sec: Option<f32>,
        #[serde(default)]
        out_dir: Option<String>,
        #[serde(default)]
        roles: Vec<String>,
    },
    /// Inject or clear controlled Stage-1 pre-expression (`crFrame`) test bone rotations with
    /// zero Stage-2 IK so RAGE's native `.yed` helper-bone transfer function can be measured live.
    SetPreExprTestPose {
        #[serde(default)]
        actor_raw: u32,
        #[serde(default)]
        bones: Vec<PreExprTestBone>,
        #[serde(default)]
        additive: bool,
        #[serde(default)]
        clear: bool,
    },
    /// Request the `Backlot.asi` permanent shim to unload and hot-reload `BacklotCore.dll`.
    ReloadCore {
        #[serde(default)]
        source_dll_path: Option<String>,
    },
    /// Spawn, poll, query status, or remove a single temporary bench/test actor on the script fiber.
    TestActor {
        action: String,
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        outfit_preset: Option<i32>,
        #[serde(default)]
        distance_m: Option<f32>,
    },
    /// Capture or snap the player back to a deterministic stage anchor `(pos, heading_deg)`.
    ResetBenchStage {
        #[serde(default)]
        anchor_pos: Option<[f32; 3]>,
        #[serde(default)]
        anchor_heading_deg: Option<f32>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudioIpcResponse {
    Pong {
        version: u32,
    },
    Status(LiveSessionStatus),
    LiveSnapshot(LiveWorldSummary),
    PoseCaptureStarted {
        capture_id: u64,
    },
    PoseCapturePage(Box<crate::pose_capture::PoseCapturePage>),
    ProfilerStats {
        entries: Vec<LivePluginProfileEntry>,
    },
    NudgeAck {
        scene_id: String,
        dy_mm: f32,
        dz_mm: f32,
    },
    DumpQueued {
        dump: DumpKind,
        output_path: String,
    },
    Error {
        message: String,
    },
    LiveTelemetry(LiveTelemetryPayload),
    ActionAck {
        ok: bool,
        message: String,
    },
    BootSelfTest(LiveBootSelfTestSummary),
    StructProbeDiffResult {
        diffs: Vec<LiveStructDiffEntry>,
    },
    PerfSummary(LivePerfSummary),
    LiveLogs {
        entries: Vec<LiveLogEntry>,
        latest_seq: u64,
    },
    StreamingStats(LiveStreamingSnapshot),
    NativeCallResult(LiveNativeCallResult),
    NativeCallBatchResult {
        results: Vec<LiveNativeCallResult>,
    },
    NativeTrace {
        entries: Vec<LiveNativeTraceEntry>,
    },
    SkeletonInspect(Box<LiveSkeletonInspectResult>),
    FrameCaptureStatus(LiveFrameCaptureStatus),
    RigCalibration(Box<RigCalibration>),
    CustomBodyStatus {
        ok: bool,
        actor_handle: u64,
        active: bool,
        vertex_count: u32,
        morph_count: u16,
        gpu_compute_active: bool,
        message: String,
    },
    TestActorStatus {
        ok: bool,
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handle_raw: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handle_gen: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preset: Option<String>,
        message: String,
    },
    BenchStageStatus {
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_pos: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_heading_deg: Option<f32>,
        message: String,
    },
}

pub fn encode_ipc_line<T: Serialize>(msg: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec(msg)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn decode_ipc_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, serde_json::Error> {
    serde_json::from_str(line.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_new_requests_and_responses_roundtrip_and_preserve_legacy_tags() {
        let legacy_req: StudioIpcRequest = decode_ipc_line(r#"{"op":"ping"}"#).unwrap();
        assert_eq!(legacy_req, StudioIpcRequest::Ping);

        let reqs = vec![
            StudioIpcRequest::GetLiveTelemetry,
            StudioIpcRequest::JumpToNode {
                scene_id: 7,
                node_id: "peak_a".into(),
                match_mode: 1,
            },
            StudioIpcRequest::HotReloadPacks,
            StudioIpcRequest::ReloadCore {
                source_dll_path: Some("C:/games/RDR2/Backlot/BacklotCore.dll".into()),
            },
            StudioIpcRequest::ReloadCore {
                source_dll_path: None,
            },
            StudioIpcRequest::SetGarmentState {
                actor_raw: 42,
                slot: 3,
                state: 2,
            },
            StudioIpcRequest::GetBootSelfTest,
            StudioIpcRequest::GetPerfSummary,
            StudioIpcRequest::GetLiveLogs {
                after_seq: 5,
                min_level: Some("WARN".into()),
                limit: 32,
            },
            StudioIpcRequest::GetStreamingStats,
            StudioIpcRequest::CallNative {
                name_or_hash: "PLAYER_PED_ID".into(),
                args: vec![LiveNativeArg::Int(1), LiveNativeArg::Float(2.5), LiveNativeArg::Bool(true), LiveNativeArg::Str("hello".into())],
            },
            StudioIpcRequest::GetNativeTrace { limit: 16 },
            StudioIpcRequest::InjectKey { vk: 0x76 },
            StudioIpcRequest::StartFrameCapture {
                out_dir: "C:/temp/frames".into(),
                frame_count: 45,
                fps: 15,
                max_width: 960,
            },
            StudioIpcRequest::GetFrameCaptureStatus,
            StudioIpcRequest::StopFrameCapture,
            StudioIpcRequest::ExportRigCalibration {
                actor_raw: 67074,
                prop_models: vec!["p_bottlemedicine01x".into()],
            },
            StudioIpcRequest::SetActorCustomBody {
                actor_handle: 67074,
                bmesh_path: Some("C:/meshes/body.bmesh".into()),
                hide_vanilla: true,
                cutaway_mode: true,
            },
            StudioIpcRequest::SetActorCustomBody {
                actor_handle: 67074,
                bmesh_path: None,
                hide_vanilla: false,
                cutaway_mode: false,
            },
        ];
        for req in reqs {
            let line = String::from_utf8(encode_ipc_line(&req).unwrap()).unwrap();
            let decoded: StudioIpcRequest = decode_ipc_line(&line).unwrap();
            assert_eq!(decoded, req);
        }

        let resps = vec![
            StudioIpcResponse::LiveTelemetry(LiveTelemetryPayload {
                tick: 120,
                sim_time_sec: 2.0,
                corridors: vec![LiveCorridorTelemetryEntry {
                    scene_id: 7,
                    corridor_id: "main".into(),
                    depth_m: 0.08,
                    normalized_depth: 0.65,
                    radial_offset_m: [0.002, -0.001],
                    radial_strain: 0.12,
                    axial_velocity_mps: 0.35,
                    entry_contact: true,
                }],
                leases: vec![LiveLeaseEntry {
                    scene_id: 7,
                    actor_raw: 1,
                    actor_gen: 1,
                    role: "lead".into(),
                    lease_state: "Active".into(),
                    current_node: "peak_a".into(),
                }],
                layer_traces: vec![LiveLayerTraceEntry {
                    actor_raw: 1,
                    actor_gen: 1,
                    pack_id: "pack_a".into(),
                    layer_id: "breath".into(),
                    slot: "upper_body".into(),
                    priority: 5,
                    matched: true,
                    selected: true,
                    reason: "matched".into(),
                }],
            }),
            StudioIpcResponse::ActionAck {
                ok: true,
                message: "reloaded".into(),
            },
            StudioIpcResponse::BootSelfTest(LiveBootSelfTestSummary {
                passed: true,
                total_checks: 4,
                failed_checks: 0,
                details: vec!["ok".into()],
            }),
            StudioIpcResponse::PerfSummary(LivePerfSummary {
                tick: 99,
                total_ema_us: 1200.5,
                estimated_fps: 60.0,
                ..LivePerfSummary::default()
            }),
            StudioIpcResponse::LiveLogs {
                entries: vec![LiveLogEntry {
                    seq: 6,
                    ts_ms: 123456,
                    level: "WARN".into(),
                    target: "runtime".into(),
                    msg: "sample log".into(),
                }],
                latest_seq: 6,
            },
            StudioIpcResponse::StreamingStats(LiveStreamingSnapshot {
                tick: 99,
                tracked_dict_count: 1,
                resident_dict_count: 1,
                loaded_bclip_count: 3,
                vfs_mount_count: 2,
                vfs_patched_doc_count: 1,
                pool_bump_count: 0,
                quarantined_pack_ids: vec![],
                dicts: vec![LiveStreamDictEntry {
                    dict_hash_hex: "0xdeadbeef".into(),
                    refcount: 2,
                    active_scene_pinned: true,
                    resident_in_snapshot: true,
                }],
            }),
            StudioIpcResponse::FrameCaptureStatus(LiveFrameCaptureStatus {
                active: true,
                done: false,
                session_id: 3,
                out_dir: "C:/temp/frames".into(),
                target_frames: 45,
                target_fps: 15,
                max_width: 960,
                captured_frames: 12,
                written_frames: 10,
                dropped_frames: 0,
                width: 960,
                height: 540,
                backend: "dx12_readback".into(),
                error: None,
            }),
            StudioIpcResponse::RigCalibration(Box::default()),
            StudioIpcResponse::CustomBodyStatus {
                ok: true,
                actor_handle: 67074,
                active: true,
                vertex_count: 14_200,
                morph_count: 12,
                gpu_compute_active: true,
                message: "loaded custom body".into(),
            },
            StudioIpcResponse::TestActorStatus {
                ok: true,
                state: "ready".into(),
                handle_raw: Some(88),
                handle_gen: Some(1),
                preset: Some("male_heavy".into()),
                message: "test actor ready".into(),
            },
            StudioIpcResponse::BenchStageStatus {
                ok: true,
                anchor_pos: Some([125.5, -42.25, 68.0]),
                anchor_heading_deg: Some(135.0),
                message: "stage anchor applied".into(),
            },
        ];
        for resp in resps {
            let line = String::from_utf8(encode_ipc_line(&resp).unwrap()).unwrap();
            let decoded: StudioIpcResponse = decode_ipc_line(&line).unwrap();
            assert_eq!(decoded, resp);
        }

        let test_actor_req: StudioIpcRequest = decode_ipc_line(
            r#"{"op":"test_actor","action":"spawn","preset":"male_heavy","outfit_preset":2,"distance_m":2.1}"#,
        )
        .unwrap();
        assert_eq!(
            test_actor_req,
            StudioIpcRequest::TestActor {
                action: "spawn".into(),
                preset: Some("male_heavy".into()),
                outfit_preset: Some(2),
                distance_m: Some(2.1),
            }
        );

        let reset_stage_req: StudioIpcRequest = decode_ipc_line(
            r#"{"op":"reset_bench_stage","anchor_pos":[10.0,20.0,3.0],"anchor_heading_deg":90.0}"#,
        )
        .unwrap();
        assert_eq!(
            reset_stage_req,
            StudioIpcRequest::ResetBenchStage {
                anchor_pos: Some([10.0, 20.0, 3.0]),
                anchor_heading_deg: Some(90.0),
            }
        );

        let tagged_req: StudioIpcRequest = decode_ipc_line(
            r#"{"op":"set_actor_custom_body","actor_handle":42,"bmesh_path":"a.bmesh","hide_vanilla":true,"cutaway_mode":false}"#,
        )
        .unwrap();
        assert_eq!(
            tagged_req,
            StudioIpcRequest::SetActorCustomBody {
                actor_handle: 42,
                bmesh_path: Some("a.bmesh".into()),
                hide_vanilla: true,
                cutaway_mode: false,
            }
        );

        let tagged_resp: StudioIpcResponse = decode_ipc_line(
            r#"{"kind":"custom_body_status","ok":true,"actor_handle":42,"active":true,"vertex_count":100,"morph_count":4,"gpu_compute_active":true,"message":"ok"}"#,
        )
        .unwrap();
        assert_eq!(
            tagged_resp,
            StudioIpcResponse::CustomBodyStatus {
                ok: true,
                actor_handle: 42,
                active: true,
                vertex_count: 100,
                morph_count: 4,
                gpu_compute_active: true,
                message: "ok".into(),
            }
        );

        let inspect_legacy: LiveSkeletonInspectResult =
            serde_json::from_str(r#"{"ok":true,"entity_id":7}"#).unwrap();
        assert_eq!(inspect_legacy.six_dof_wrist_clamped_count, 0);
        assert_eq!(inspect_legacy.max_elbow_twist_deg, 0.0);
        assert_eq!(inspect_legacy.pre_ik_vs_post_ik_max_err_mm, 0.0);
    }
}
