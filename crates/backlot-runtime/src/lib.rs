//! Shared Backlot runtime composition root (`RuntimeHost`, `LiveBootstrapSession`, IPC server,
//! diagnostics, and single-player safety gates).
//! Compiled with `panic = "unwind"` so `catch_unwind` isolates panics at every FFI boundary.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
};

pub mod diagnostics;
pub mod ipc_server;
pub mod perf_hud;
mod pose_capture;
mod shutdown;
#[doc(hidden)]
pub use shutdown::SkeletonClose;
use shutdown::{Outcome, RestoreReport};
#[cfg(feature = "menu")]
mod preview;
#[cfg(feature = "menu")]
mod bodies;
#[cfg(feature = "menu")]
pub use bodies::native_assets::startup::{prepare_body_startup, stage_body_startup};
#[cfg(feature = "menu")]
mod contact_inspector;
#[cfg(feature = "menu")]
mod director;
pub mod safe_mode;

pub use diagnostics::{
    attribute_crash_blame, attribute_crash_blame_detailed, build_crash_report,
    build_crash_report_detailed, build_crash_report_with_frames, format_crash_summary_txt,
    install_tracing_logger, now_unix_ms, record_veh_breadcrumb, record_veh_plugin_breadcrumb,
    remediation_hints_for_crash, run_boot_selftest, run_boot_selftest_with_context,
    snapshot_veh_breadcrumbs, snapshot_veh_breadcrumbs_detailed, try_read_bytes, try_read_pod,
    write_boot_selftest_atomic, write_crash_report_atomic, write_crash_summary_atomic,
    BacklotTracingSubscriber, BootSelfTestCheck, BootSelfTestContext, BootSelfTestReport,
    CrashReport, LogEntryRecord, StructuredFileLogger, VehBreadcrumbEntry, DEFAULT_MAX_LOG_BYTES,
    DEFAULT_MAX_LOG_FILES, MAX_RECENT_LOG_ENTRIES,
};
pub use ipc_server::{
    dispatch_ipc_line, dump_filename, send_ipc_request, CoreReloadHandler, LiveIpcState,
    StudioIpcServer,
};
pub use perf_hud::{PerfHudTracker, TickTimingBreakdown, DEFAULT_FRAME_BUDGET_US};
pub use safe_mode::{
    load_safe_mode_state, safe_mode_path, save_safe_mode_state_atomic, BisectStepResult,
    ModBisectSession, SafeModeBootDecision, SafeModeState, DEFAULT_CRASH_LOOP_THRESHOLD,
    HEALTHY_BOOT_TICK_THRESHOLD,
};

#[cfg(feature = "menu")]
use backlot_bridge::MenuUiCommand;
use backlot_bridge::{BridgeOp, Capability, CapabilitySet, OpReport};
use backlot_audio::{
    AudioAttachment, AudioBus, AudioClipBuffer, AudioEngine, AudioOverrideRegistry,
    AudioPlayRequest, FoleyBedKind, LipsyncAnalyzer, LipsyncWindow, OutputBackendKind,
    ResolvedAudioOverride, VirtualRadioRegistry, VoiceParamUpdate, DEFAULT_OUTPUT_SAMPLE_RATE,
};
use backlot_bridge::{
    bone_id_to_name,
    bones::{SKEL_HEAD, SKEL_PELVIS, SKEL_ROOT},
    canonical_bone_children, command_queue_pair, hash_canonical_str,
    ipc::{
        LiveBootSelfTestSummary, LiveCorridorTelemetryEntry, LiveLayerTraceEntry, LiveLeaseEntry,
        LiveLogEntry, LivePerfSummary, LiveStreamDictEntry, LiveStreamingSnapshot,
        LiveTelemetryPayload,
    },
    joaat, resolve_bone_id, triple_buffered_snapshot, write_file_atomic,
    write_file_atomic_with_backup, ActorStateFlags, AnatomyIdentityKey, BacklotPaths,
    BonePoseOverride, CameraInputCommand, CommandConsumer, CommandProducer, DumpKind,
    EconomyCommand, EntityHandle, GameBridge, InternedId, LiveActorSummary,
    LivePluginProfileEntry, LiveWorldSummary, NativeCommand, PedCommand, SceneCommand,
    SceneInstanceId, SnapshotReader, SnapshotWriter, StampedCommand, StudioIpcResponse, TickId,
    TransformPod, VehicleCommand, WearableFlags, WorldProbeHit, WorldProbeRequest, WorldSnapshot,
    RAGE9_BIPED_V1_BONES,
};
#[cfg(feature = "menu")]
use backlot_bridge::{
    bones::{
        SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND, SKEL_L_THIGH, SKEL_L_UPPER_ARM,
        SKEL_NECK_1, SKEL_R_CALF, SKEL_R_FOOT, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_THIGH,
        SKEL_R_UPPER_ARM,
    },
    default_biped_bones, ActorSnapshot, SkeletonMetrics,
};
use backlot_cast::{
    load_sidecar_with_backup, save_sidecar_atomic_full, ActorScheduleSpec, ActorSignature,
    ActorSim, ActorTier, CastReadView, CustomMeterState, PersistenceError, QuestEventInput,
    QuestGraphRuntime, QuestRuntimeState, QuestSpec, ScheduleEvaluator, SidecarEnvelope,
    SimProposal,
};
use backlot_native::{
    write_anim_dict_dump, write_native_table_dump, write_skeleton_rig_dump, AddressLib,
    AnimDictDumpEntry, AnimDictTableDump, EventInterceptionDecision, EventInterceptionPipeline,
    EventSource, GameTargetProfile, InterceptedGameEvent, NativeCrossmap, NativeDumpEntry,
    NativeTableDump, RuntimeSnifferLog, SkeletonBoneDump, SkeletonRigDump, RAGE9_SIGNATURE_CHAINS,
    RDR2_TESTBED_SIGNATURE_CHAINS,
};
#[cfg(feature = "menu")]
use backlot_sdk::{load_menu_settings, save_menu_settings_atomic};
#[cfg(feature = "menu")]
use backlot_menu::{
    creator_overlay::CreatorOverlayLayout, BacklotUiController, BodyCalibrationRegion,
    CreatorOverlayAction, CreatorOverlayState, DatabindingOp, InputFocusLevel,
    MenuFrontendBackend, MenuItem, MenuTab, MenuValue, NativeDatabindingMenuBackend,
    OverlayWireframeFlags, ToastQueue, ToastSeverity, CREATOR_OVERLAY_ROW_COUNT,
};
#[cfg(feature = "menu")]
use backlot_stage::{
    build_actor_torso_ellipsoids_with_directional, parse_body_profile_toml,
    sample_corridor_hermite_spline, save_user_overrides_atomic, BodyMetricsMmSpec,
    BodyProfileMatch, BodyProfileMeta, ContactAnchorKind, DepthWaypoint, DirectionalBodyMetricsMm,
    GarmentRefitParams, OrientedCapsule, OrientedEllipsoid, SocketSpec,
};
use backlot_sdk::{
    hooks::CorridorTelemetrySnapshot, pack_delta_us, pack_opaque_handle, unpack_opaque_handle,
    ActorQuerySnapshot, ActorWearableSnapshot, AddressLookupTable, ConsoleCommandResult,
    DeferredPluginAction, DevConsoleState, EntityTagEntry, HookDispatchContext, HookDispatcher,
    HookEvent, HookKind, HookQueryState, HookResult, HookVerdict, HotkeyRegistration,
    HotkeyRegistry, InteractionPrompt, KeyChord, KeyModifiers, LayerTraceSummary, LoadedPluginSet,
    MutableHookEvent, PluginDirWatcher, PluginLoadFilter, PoliceBoloQuery, RadialMenuEntry,
    RpcRegistry, SceneCatalogItem, SdkStatus, TextPromptQueue, TextPromptRequest,
    TextPromptResult, UiRegistry, VehicleQuerySnapshot, BUILT_IN_COMMANDS,
};
use backlot_stage::{
    apply_user_overrides, build_foot_ground_probes, evaluate_actor_distributions,
    load_body_profile_from_file, load_packs_quarantined, load_user_overrides,
    skin_and_morph_bmesh_from_pods, ActorContextView, AffectState, AlignmentNudgeStore,
    BclipLibrary, BclipMarkerKind, BodyMeshAsset, BodyProfileRegistry, BodyProfileSpec,
    ConditionalLayerRunner, ConsequenceProposal, ConsequenceRegistry, CoreMeter, DirectClipOptions,
    DirectClipPlayer, EmergencyReleaseMask, EntityLeaseRegistry, EntryMatchMode,
    FirstPersonCameraOutput, FirstPersonStabilizer, FirstPersonStabilizerConfig, FoleyParams,
    FullChainBreathingState, GarmentSlot, GarmentState, LeaseScope, LocalSdfGrid, LocalSdfLibrary,
    ManifestManager, NudgeKey, PackDirWatcher, PackManifest, PartnerAffectSignals,
    PhaseWarpProfile, QuarantinedPack, SceneRunner, TetherEndpoint, TriggerMode, UserOverrides,
    XpbdTetherConstraint,
};
use backlot_stage::manifest::KeyframeKind;
use backlot_vfs::{
    AutoPoolAdjuster, MetaDocument, MetaPatchSpec, MloCarveOutSpec, PoolAdjustmentPlan,
    PoolHintSpec, ResolvedWorldSwap, VfsMountBuilder, VfsMountSnapshot, WorldSwapEngine,
    WorldSwapSpec,
};
use serde::Serialize;
use tracing::warn;

pub const CRASH_RING_CAPACITY: usize = 256;
/// Default Tier 2 fixed-timestep simulation hook frequency (`OnTickSim`, 20 Hz / 50ms).
pub const DEFAULT_SIM_TICK_HZ: f32 = 20.0;
/// Minimum configurable Tier 2 simulation hook frequency (`10 Hz`).
pub const MIN_SIM_TICK_HZ: f32 = 10.0;
/// Maximum configurable Tier 2 simulation hook frequency (`30 Hz`).
pub const MAX_SIM_TICK_HZ: f32 = 30.0;
/// Maximum frame delta accumulated into `OnTickSim` per frame (`100ms`), preventing spiral-of-death catch-up bursts.
pub const MAX_SIM_TICK_ACCUM_DELTA_SEC: f64 = 0.1;

/// Geometric boundary shape for spatial zone entry/exit event diffing.
#[derive(Debug, Clone, PartialEq)]
pub enum SpatialZoneShape {
    Sphere { center: [f32; 3], radius_m: f32 },
    Box { min: [f32; 3], max: [f32; 3] },
}

impl SpatialZoneShape {
    /// Returns `true` when `point` falls within the configured spatial volume.
    pub fn contains(&self, point: [f32; 3]) -> bool {
        match self {
            Self::Sphere { center, radius_m } => {
                if !radius_m.is_finite() || *radius_m < 0.0 {
                    return false;
                }
                let dx = point[0] - center[0];
                let dy = point[1] - center[1];
                let dz = point[2] - center[2];
                dx * dx + dy * dy + dz * dz <= (*radius_m) * (*radius_m)
            }
            Self::Box { min, max } => {
                point[0] >= min[0]
                    && point[0] <= max[0]
                    && point[1] >= min[1]
                    && point[1] <= max[1]
                    && point[2] >= min[2]
                    && point[2] <= max[2]
            }
        }
    }
}

/// Named spatial trigger volume tracked by [`RuntimeHost`] for quest & plugin events.
#[derive(Debug, Clone, PartialEq)]
pub struct SpatialZoneSpec {
    pub id: String,
    pub shape: SpatialZoneShape,
}

#[cfg(feature = "menu")]
#[derive(Clone, Copy)]
pub struct ExternalMenuAsiClient {
    #[cfg(target_os = "windows")]
    vtable: Win32MenuAsiFns,
}

#[cfg(all(feature = "menu", target_os = "windows"))]
type RegisterChoiceFn = unsafe extern "C" fn(
    u64,
    u64,
    u64,
    *const u8,
    usize,
    u32,
    *const u8,
    usize,
    u8,
    i32,
) -> u32;

#[cfg(all(feature = "menu", target_os = "windows"))]
#[allow(unsafe_code)]
#[derive(Clone, Copy)]
struct Win32MenuAsiFns {
    api_version: unsafe extern "C" fn() -> u32,
    is_open: unsafe extern "C" fn() -> u32,
    set_open: unsafe extern "C" fn(u32),
    clear_owner: unsafe extern "C" fn(u64) -> u32,
    drain_action: unsafe extern "C" fn(*mut u64, *mut u64, *mut u64) -> u32,
    register_choice: Option<RegisterChoiceFn>,
}

#[cfg(feature = "menu")]
impl std::fmt::Debug for ExternalMenuAsiClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalMenuAsiClient")
            .field("api_version", &self.api_version())
            .finish()
    }
}

#[cfg(feature = "menu")]
impl ExternalMenuAsiClient {
    #[cfg(target_os = "windows")]
    #[allow(unsafe_code)]
    pub fn try_connect_loaded() -> Option<Self> {
        use core::ffi::{c_void, CStr};
        #[link(name = "kernel32")]
        extern "system" {
            fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
            fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
        }
        // SAFETY: Null-terminated ASCII module name; non-owning handle lookup.
        let module = unsafe { GetModuleHandleA(c"BacklotMenu.asi".as_ptr().cast::<u8>()) };
        if module.is_null() {
            return None;
        }
        let load = |sym: &CStr| -> Option<*mut c_void> {
            // SAFETY: `module` is valid non-null HMODULE, `sym` is NUL-terminated.
            let p = unsafe { GetProcAddress(module, sym.as_ptr().cast::<u8>()) };
            (!p.is_null()).then_some(p)
        };
        let api_version: unsafe extern "C" fn() -> u32 =
            unsafe { core::mem::transmute(load(c"backlot_menu_api_version")?) };
        let is_open: unsafe extern "C" fn() -> u32 =
            unsafe { core::mem::transmute(load(c"backlot_menu_is_open")?) };
        let set_open: unsafe extern "C" fn(u32) =
            unsafe { core::mem::transmute(load(c"backlot_menu_set_open")?) };
        let clear_owner: unsafe extern "C" fn(u64) -> u32 =
            unsafe { core::mem::transmute(load(c"backlot_menu_clear_owner")?) };
        let drain_action: unsafe extern "C" fn(*mut u64, *mut u64, *mut u64) -> u32 =
            unsafe { core::mem::transmute(load(c"backlot_menu_drain_action")?) };
        // SAFETY: `api_version` resolved cleanly above.
        let ver = unsafe { api_version() };
        let register_choice: Option<RegisterChoiceFn> = if (ver & 0xFFFF) >= 2 {
            load(c"backlot_menu_register_choice")
                .map(|p| unsafe { core::mem::transmute::<*mut c_void, RegisterChoiceFn>(p) })
        } else {
            None
        };
        Some(Self {
            vtable: Win32MenuAsiFns {
                api_version,
                is_open,
                set_open,
                clear_owner,
                drain_action,
                register_choice,
            },
        })
    }

    #[cfg(not(target_os = "windows"))]
    pub fn try_connect_loaded() -> Option<Self> {
        None
    }

    #[allow(unsafe_code)]
    pub fn api_version(&self) -> u32 {
        #[cfg(target_os = "windows")]
        {
            // SAFETY: Validated non-null `GetProcAddress` target when connected.
            unsafe { (self.vtable.api_version)() }
        }
        #[cfg(not(target_os = "windows"))]
        {
            0
        }
    }

    #[allow(unsafe_code)]
    pub fn has_v02_extensions(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.vtable.register_choice.is_some()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    #[allow(unsafe_code)]
    pub fn is_open(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            // SAFETY: Validated C export signature.
            unsafe { (self.vtable.is_open)() != 0 }
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    #[allow(unsafe_code)]
    pub fn set_open(&self, open: bool) {
        #[cfg(target_os = "windows")]
        {
            // SAFETY: Validated C export signature.
            unsafe { (self.vtable.set_open)(u32::from(open)) };
        }
        #[cfg(not(target_os = "windows"))]
        let _ = open;
    }

    #[allow(unsafe_code)]
    pub fn clear_owner(&self, owner_id: u64) {
        #[cfg(target_os = "windows")]
        {
            // SAFETY: Validated C export signature.
            let _ = unsafe { (self.vtable.clear_owner)(owner_id) };
        }
        #[cfg(not(target_os = "windows"))]
        let _ = owner_id;
    }

    #[allow(unsafe_code)]
    pub fn drain_actions(&self) -> Vec<(u64, u64, u64)> {
        #[cfg(target_os = "windows")]
        {
            let mut out = Vec::new();
            for _ in 0..64 {
                let (mut tab, mut item, mut owner) = (0u64, 0u64, 0u64);
                // SAFETY: Validated C export taking 3 valid mutable pointers.
                let rc = unsafe { (self.vtable.drain_action)(&mut tab, &mut item, &mut owner) };
                if rc != 0 {
                    break;
                }
                out.push((tab, item, owner));
            }
            out
        }
        #[cfg(not(target_os = "windows"))]
        {
            Vec::new()
        }
    }
}

/// Lightweight structured breadcrumb stored in the zero-allocation crash-blame ring buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CrashBreadcrumb {
    pub tick: TickId,
    pub event: &'static str,
    pub source: &'static str,
}

/// Fixed-capacity zero-allocation ring buffer of the last 256 framework/plugin events.
#[derive(Debug)]
pub struct CrashRingBuffer {
    cap: usize,
    head: usize,
    entries: Vec<CrashBreadcrumb>,
}

impl Default for CrashRingBuffer {
    fn default() -> Self {
        Self::new(CRASH_RING_CAPACITY)
    }
}

impl CrashRingBuffer {
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            cap,
            head: 0,
            entries: Vec::with_capacity(cap),
        }
    }

    pub fn push(&mut self, tick: TickId, event: &'static str, source: &'static str) {
        let entry = CrashBreadcrumb {
            tick,
            event,
            source,
        };
        if self.entries.len() < self.cap {
            self.entries.push(entry);
        } else {
            self.entries[self.head] = entry;
            self.head = (self.head + 1) % self.cap;
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn to_json_pretty(&self) -> String {
        let ordered: Vec<CrashBreadcrumb> = (0..self.entries.len())
            .map(|i| self.entries[(self.head + i) % self.entries.len()])
            .collect();
        serde_json::to_string_pretty(&ordered).unwrap_or_else(|_| "[]".into())
    }
}

/// Returns true if the current process is allowed to activate runtime hooks.
/// Enforces single-player-only safety (never hooks in Online or non-Windows dev hosts).
pub fn is_single_player_safe_to_hook() -> bool {
    backlot_native::safety_gate::is_single_player_safe_to_hook()
}

pub fn is_online_or_anticheat_active() -> bool {
    backlot_native::safety_gate::is_online_or_anticheat_active()
}

/// Lock-free runtime lifecycle state machine for the `.asi` plugin host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AsiLifecycleState {
    Dormant = 0,
    Starting = 1,
    Running = 2,
    ShuttingDown = 3,
    Stopped = 4,
}

impl AsiLifecycleState {
    const fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Dormant,
            1 => Self::Starting,
            2 => Self::Running,
            3 => Self::ShuttingDown,
            4 => Self::Stopped,
            _ => Self::Dormant,
        }
    }
}

/// Loader-lock-safe atomic controller coordinating Windows `DllMain` attach/detach
/// with the out-of-loader bootstrap thread.
#[derive(Debug)]
pub struct AsiLifecycleController {
    state: AtomicU8,
    shutdown_requested: AtomicBool,
}

impl Default for AsiLifecycleController {
    fn default() -> Self {
        Self::new()
    }
}

impl AsiLifecycleController {
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(AsiLifecycleState::Dormant as u8),
            shutdown_requested: AtomicBool::new(false),
        }
    }

    pub fn state(&self) -> AsiLifecycleState {
        AsiLifecycleState::from_u8(self.state.load(Ordering::Acquire))
    }

    pub fn is_shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::Acquire)
    }

    pub fn reset_shutdown_flag(&self) {
        self.shutdown_requested.store(false, Ordering::Release);
    }

    pub fn request_attach(&self) -> AsiLifecycleState {
        self.request_attach_with_safety(is_single_player_safe_to_hook())
    }

    pub fn request_attach_with_safety(&self, safe: bool) -> AsiLifecycleState {
        if !safe || self.is_shutdown_requested() {
            return self.state();
        }
        let _ = self.state.compare_exchange(
            AsiLifecycleState::Dormant as u8,
            AsiLifecycleState::Starting as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.state()
    }

    pub fn mark_running(&self) -> bool {
        if self.is_shutdown_requested() {
            return false;
        }
        self.state
            .compare_exchange(
                AsiLifecycleState::Starting as u8,
                AsiLifecycleState::Running as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    pub fn request_detach(&self) {
        self.shutdown_requested.store(true, Ordering::Release);
        loop {
            let cur = self.state.load(Ordering::Acquire);
            let next = match AsiLifecycleState::from_u8(cur) {
                AsiLifecycleState::Starting | AsiLifecycleState::Running => {
                    AsiLifecycleState::ShuttingDown as u8
                }
                AsiLifecycleState::Dormant => AsiLifecycleState::Stopped as u8,
                AsiLifecycleState::ShuttingDown | AsiLifecycleState::Stopped => break,
            };
            if self
                .state
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break;
            }
        }
    }

    pub fn mark_stopped(&self) {
        self.state
            .store(AsiLifecycleState::Stopped as u8, Ordering::Release);
    }
}

#[derive(Debug)]
enum WorkerRequest {
    #[cfg(feature = "menu")]
    SaveFit(bodies::Save),
    SaveSidecar {
        path: std::path::PathBuf,
        save_slot_hash: u64,
        sim_time_sec: f64,
        quests: BTreeMap<String, QuestRuntimeState>,
        active_schedules: BTreeMap<u64, String>,
        reply: mpsc::SyncSender<Result<SidecarEnvelope, PersistenceError>>,
    },
    LoadSidecar {
        path: std::path::PathBuf,
        current_tick: TickId,
        reply: mpsc::SyncSender<Result<(SidecarEnvelope, bool), PersistenceError>>,
    },
}

#[derive(Debug)]
enum CastMutation {
    SetCustomMeter {
        actor_seed: u64,
        key: String,
        state: CustomMeterState,
    },
    AddStatusTag {
        actor_seed: u64,
        tag: String,
        expires_at_sim_sec: Option<f64>,
    },
    RemoveStatusTag {
        actor_seed: u64,
        tag: String,
    },
    SetPluginData {
        plugin_id: String,
        key: String,
        value: String,
    },
    PromoteActorVip {
        actor_seed: u64,
        tier: ActorTier,
        signature: Option<ActorSignature>,
    },
    SetGameTimer {
        actor_seed: u64,
        key: String,
        delay_game_sec: f64,
        repeat_sec: Option<f64>,
    },
}

#[derive(Debug)]
struct WorkerControl {
    requested_epoch: u64,
    completed_epoch: u64,
    sent_mutation_seq: u64,
    acked_mutation_seq: u64,
    shutdown: bool,
    worker_exited: bool,
    active_actor_tags: Vec<(EntityHandle, Option<InternedId>)>,
    pending_mutations: VecDeque<(u64, CastMutation)>,
    pending_requests: VecDeque<WorkerRequest>,
}

#[derive(Debug)]
struct CastWorkerShared {
    control: Mutex<WorkerControl>,
    wake: Condvar,
    done: Condvar,
    proposals: Mutex<Vec<SimProposal>>,
    read_view: Mutex<(u64, Arc<CastReadView>)>,
}

struct WorkerExitGuard(Arc<CastWorkerShared>);

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        let mut ctrl = match self.0.control.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        ctrl.worker_exited = true;
        self.0.done.notify_all();
    }
}

fn apply_cast_mutation_to_sim(sim: &mut ActorSim, mutation: CastMutation) {
    match mutation {
        CastMutation::SetCustomMeter {
            actor_seed,
            key,
            state,
        } => {
            let _ = sim.set_custom_meter(actor_seed, &key, state);
        }
        CastMutation::AddStatusTag {
            actor_seed,
            tag,
            expires_at_sim_sec,
        } => {
            let _ = sim.add_status_tag(actor_seed, &tag, expires_at_sim_sec);
        }
        CastMutation::RemoveStatusTag { actor_seed, tag } => {
            let _ = sim.remove_status_tag(actor_seed, &tag);
        }
        CastMutation::SetPluginData {
            plugin_id,
            key,
            value,
        } => {
            let _ = sim.set_plugin_data(&plugin_id, &key, value);
        }
        CastMutation::PromoteActorVip {
            actor_seed,
            tier,
            signature,
        } => {
            sim.promote_actor(actor_seed, tier, signature);
        }
        CastMutation::SetGameTimer {
            actor_seed,
            key,
            delay_game_sec,
            repeat_sec,
        } => {
            let _ = sim.set_game_timer(actor_seed, &key, delay_game_sec, repeat_sec);
        }
    }
}

fn run_cast_worker(
    shared: Arc<CastWorkerShared>,
    mut reader: SnapshotReader,
    mut cmd_producer: CommandProducer,
) {
    let _exit_guard = WorkerExitGuard(Arc::clone(&shared));
    let _ = catch_unwind(AssertUnwindSafe(move || {
        let mut sim = ActorSim::default();
        let mut worker_cmds = Vec::with_capacity(64);
        let mut actor_tags_buf = Vec::with_capacity(32);
        let mut mut_batch = Vec::with_capacity(32);
        let mut worker_applied_seq = 0u64;

        loop {
            mut_batch.clear();
            let (target_epoch, req_opt, should_shutdown) = {
                let mut ctrl = match shared.control.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                while !ctrl.shutdown
                    && ctrl.requested_epoch <= ctrl.completed_epoch
                    && ctrl.pending_requests.is_empty()
                    && ctrl.pending_mutations.is_empty()
                {
                    ctrl = match shared.wake.wait(ctrl) {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                }
                while let Some(item) = ctrl.pending_mutations.pop_front() {
                    mut_batch.push(item);
                }
                if ctrl.shutdown
                    && ctrl.pending_requests.is_empty()
                    && mut_batch.is_empty()
                {
                    (ctrl.requested_epoch, None, true)
                } else {
                    let req = ctrl.pending_requests.pop_front();
                    actor_tags_buf.clear();
                    actor_tags_buf.extend_from_slice(&ctrl.active_actor_tags);
                    (ctrl.requested_epoch, req, false)
                }
            };

            if should_shutdown {
                break;
            }

            if !mut_batch.is_empty() {
                for (seq, mutation) in mut_batch.drain(..) {
                    apply_cast_mutation_to_sim(&mut sim, mutation);
                    worker_applied_seq = worker_applied_seq.max(seq);
                }
                if let Ok(mut rv) = shared.read_view.lock() {
                    *rv = (worker_applied_seq, Arc::new(sim.snapshot_read_view()));
                }
                let mut ctrl = match shared.control.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                ctrl.acked_mutation_seq = ctrl.acked_mutation_seq.max(worker_applied_seq);
                shared.done.notify_all();
            }

            if let Some(req) = req_opt {
                match req {
                    #[cfg(feature = "menu")]
                    WorkerRequest::SaveFit(request) => request.run(),
                    WorkerRequest::SaveSidecar {
                        path,
                        save_slot_hash,
                        sim_time_sec,
                        quests,
                        active_schedules,
                        reply,
                    } => {
                        let res = save_sidecar_atomic_full(
                            &path,
                            save_slot_hash,
                            sim_time_sec,
                            &sim.registry,
                            &sim.plugin_data,
                            &quests,
                            &active_schedules,
                        );
                        let _ = reply.send(res);
                    }
                    WorkerRequest::LoadSidecar {
                        path,
                        current_tick,
                        reply,
                    } => {
                        let res = load_sidecar_with_backup(&path).inspect(|(env, _used_bak)| {
                            sim.load_from_sidecar(env, current_tick);
                            if let Ok(mut rv) = shared.read_view.lock() {
                                *rv = (worker_applied_seq, Arc::new(sim.snapshot_read_view()));
                            }
                        });
                        let _ = reply.send(res);
                    }
                }
                continue;
            }

            if reader.refresh() {
                worker_cmds.clear();
                let (snap_tick, proposals) = reader.with_snapshot(|snap| {
                    let props =
                        sim.tick_1hz_with_actor_tags(snap, &actor_tags_buf, &mut worker_cmds);
                    (snap.tick, props)
                });

                for cmd in worker_cmds.drain(..) {
                    let _ = cmd_producer.push(snap_tick, cmd);
                }
                if !proposals.is_empty() {
                    if let Ok(mut pg) = shared.proposals.lock() {
                        pg.extend(proposals);
                    }
                }
                if let Ok(mut rv) = shared.read_view.lock() {
                    *rv = (worker_applied_seq, Arc::new(sim.snapshot_read_view()));
                }
            }

            let mut ctrl = match shared.control.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if target_epoch > ctrl.completed_epoch {
                ctrl.completed_epoch = target_epoch;
            }
            shared.done.notify_all();
        }
    }));
}

/// Summary returned by [`RuntimeHost::reload_lua_plugins_from_dir`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LuaHotReloadReport {
    pub reloaded_count: usize,
    pub failure_count: usize,
}

const MAX_AUDIO_CUE_CACHE_ENTRIES: usize = 64;

#[cfg(feature = "menu")]
fn actor_anatomy_key(actor: &ActorSnapshot) -> AnatomyIdentityKey {
    let mut key = actor.anatomy_key;
    if key.ped_model_hash == 0 && actor.archetype_hash != 0 {
        key.ped_model_hash = actor.archetype_hash;
    }
    key
}

#[cfg(feature = "menu")]
fn encode_anatomy_key_tag(key: AnatomyIdentityKey) -> String {
    format!(
        "backlot_key={:016x}:{:016x}:{:016x}:{:016x}:{}",
        key.ped_model_hash,
        key.base_body_upper_hash,
        key.base_body_lower_hash,
        key.skeleton_sig_hash,
        key.weight_bucket_q
    )
}

fn parse_anatomy_key_from_spec_and_path(spec: &BodyProfileSpec, path: &Path) -> AnatomyIdentityKey {
    if let Some(desc) = spec.body.description.as_deref() {
        if let Some(idx) = desc.find("backlot_key=") {
            let tail = &desc[idx + "backlot_key=".len()..];
            let token = tail
                .split(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | ',' | ';'))
                .next()
                .unwrap_or("");
            let mut parts = token.split(':');
            if let (Some(p), Some(u), Some(l), Some(s), Some(w)) = (
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
            ) {
                if let (Ok(ped), Ok(upper), Ok(lower), Ok(skel), Ok(weight)) = (
                    u64::from_str_radix(p, 16),
                    u64::from_str_radix(u, 16),
                    u64::from_str_radix(l, 16),
                    u64::from_str_radix(s, 16),
                    w.parse::<i8>(),
                ) {
                    return AnatomyIdentityKey {
                        ped_model_hash: ped,
                        base_body_upper_hash: upper,
                        base_body_lower_hash: lower,
                        skeleton_sig_hash: skel,
                        weight_bucket_q: weight,
                    };
                }
            }
        }
    }

    let mut key = AnatomyIdentityKey {
        ped_model_hash: spec.matcher.ped_model_hashes.first().copied().unwrap_or(0),
        base_body_upper_hash: spec
            .matcher
            .base_body_upper_hashes
            .first()
            .copied()
            .unwrap_or(0),
        base_body_lower_hash: spec
            .matcher
            .base_body_lower_hashes
            .first()
            .copied()
            .unwrap_or(0),
        skeleton_sig_hash: spec
            .matcher
            .skeleton_sig_hashes
            .first()
            .copied()
            .unwrap_or(0),
        weight_bucket_q: 0,
    };

    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        // Canonical slug format: `ped_<16hex>_w<p|m><3dec>_<16hex>`.
        let parts: Vec<&str> = stem.split('_').collect();
        if parts.len() >= 4 && parts[0] == "ped" {
            if key.ped_model_hash == 0 {
                if let Ok(ped) = u64::from_str_radix(parts[1], 16) {
                    key.ped_model_hash = ped;
                }
            }
            if let Some(w_part) = parts[2].strip_prefix('w') {
                if let Some(mag_s) = w_part.strip_prefix('p') {
                    if let Ok(mag) = mag_s.parse::<u8>() {
                        key.weight_bucket_q = mag.min(127) as i8;
                    }
                } else if let Some(mag_s) = w_part.strip_prefix('m') {
                    if let Ok(mag) = mag_s.parse::<u8>() {
                        key.weight_bucket_q = -(mag.min(127) as i8);
                    }
                }
            }
        }
    }

    key
}

#[cfg(feature = "menu")]
fn serialize_body_profile_toml_safe(spec: &BodyProfileSpec) -> Result<String, String> {
    if let Ok(text) = toml::to_string_pretty(spec) {
        return Ok(text);
    }
    // TOML 1.0 integers are signed i64; filter any > i64::MAX hash entries in `[match]` while
    // retaining the full 64-bit `AnatomyIdentityKey` in `body.description` for exact recovery.
    let mut safe = spec.clone();
    let max_i64 = i64::MAX as u64;
    safe.matcher.ped_model_hashes.retain(|&v| v <= max_i64);
    safe.matcher
        .base_body_upper_hashes
        .retain(|&v| v <= max_i64);
    safe.matcher
        .base_body_lower_hashes
        .retain(|&v| v <= max_i64);
    safe.matcher.skeleton_sig_hashes.retain(|&v| v <= max_i64);
    toml::to_string_pretty(&safe).map_err(|e| format!("body_profile TOML serialize error: {e}"))
}

#[inline]
fn quat_rotate_vec3(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [qx, qy, qz, qw] = q;
    let len_sq = qx * qx + qy * qy + qz * qz + qw * qw;
    let (qx, qy, qz, qw) = if len_sq.is_finite() && len_sq > 1e-12 {
        let inv = len_sq.sqrt().recip();
        (qx * inv, qy * inv, qz * inv, qw * inv)
    } else {
        (0.0, 0.0, 0.0, 1.0)
    };
    let tx = 2.0 * (qy * v[2] - qz * v[1]);
    let ty = 2.0 * (qz * v[0] - qx * v[2]);
    let tz = 2.0 * (qx * v[1] - qy * v[0]);
    [
        v[0] + qw * tx + (qy * tz - qz * ty),
        v[1] + qw * ty + (qz * tx - qx * tz),
        v[2] + qw * tz + (qx * ty - qy * tx),
    ]
}

#[inline]
#[cfg(feature = "menu")]
fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    let r = [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ];
    let len_sq = r[0] * r[0] + r[1] * r[1] + r[2] * r[2] + r[3] * r[3];
    if len_sq.is_finite() && len_sq > 1e-12 {
        let inv = len_sq.sqrt().recip();
        [r[0] * inv, r[1] * inv, r[2] * inv, r[3] * inv]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

#[cfg(feature = "menu")]
fn euler_deg_to_quat_arr(deg: [f32; 3]) -> [f32; 4] {
    let (rx, ry, rz) = (
        deg[0].to_radians() * 0.5,
        deg[1].to_radians() * 0.5,
        deg[2].to_radians() * 0.5,
    );
    let qx = [rx.sin(), 0.0, 0.0, rx.cos()];
    let qy = [0.0, ry.sin(), 0.0, ry.cos()];
    let qz = [0.0, 0.0, rz.sin(), rz.cos()];
    quat_mul(quat_mul(qx, qy), qz)
}

#[inline]
fn vec3_add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
#[cfg(feature = "menu")]
fn vec3_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
#[cfg(feature = "menu")]
fn vec3_scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn vec3_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn vec3_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn vec3_normalize_or(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len_sq = vec3_dot(v, v);
    if len_sq.is_finite() && len_sq > 1e-12 {
        let inv = len_sq.sqrt().recip();
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

/// Convert a canonical `z_up_rh` (`-Y` forward, `+Z` up) camera rotation quaternion into
/// RAGE camera Euler degrees `[pitch_deg, roll_deg, yaw_deg]`.
fn canonical_quat_to_rage_cam_euler_deg(q: [f32; 4]) -> [f32; 3] {
    let fwd = vec3_normalize_or(quat_rotate_vec3(q, [0.0, -1.0, 0.0]), [0.0, 1.0, 0.0]);
    let up = vec3_normalize_or(quat_rotate_vec3(q, [0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]);
    let pitch_deg = fwd[2].clamp(-1.0, 1.0).asin().to_degrees();
    let yaw_deg = (-fwd[0]).atan2(fwd[1]).to_degrees();
    let horiz_right = vec3_normalize_or(vec3_cross(fwd, [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]);
    let roll_deg = vec3_dot(up, horiz_right).atan2(up[2]).to_degrees();
    [
        if pitch_deg.is_finite() { pitch_deg } else { 0.0 },
        if roll_deg.is_finite() { roll_deg } else { 0.0 },
        if yaw_deg.is_finite() { yaw_deg } else { 0.0 },
    ]
}

#[cfg(feature = "menu")]
fn push_world_ellipsoid_wireframe(
    dl: &mut backlot_native::OverlayDrawList,
    proj: &backlot_native::CameraProjection,
    e: &OrientedEllipsoid,
    segments: usize,
    thickness: f32,
    color: backlot_native::OverlayColor,
) -> usize {
    let segs = segments.clamp(6, 32);
    let [rx, ry, rz] = e.radii;
    let mut drawn = 0usize;
    for plane in 0..3 {
        let mut prev: Option<[f32; 3]> = None;
        for i in 0..=segs {
            let theta = (i as f32 / segs as f32) * std::f32::consts::TAU;
            let (s, c) = theta.sin_cos();
            let local = match plane {
                0 => [rx * c, ry * s, 0.0],
                1 => [rx * c, 0.0, rz * s],
                _ => [0.0, ry * c, rz * s],
            };
            let world = vec3_add(e.center, quat_rotate_vec3(e.rotation, local));
            if let Some(p0) = prev {
                if backlot_native::push_world_line_3d(dl, proj, p0, world, thickness, color) {
                    drawn += 1;
                }
            }
            prev = Some(world);
        }
    }
    drawn
}

#[cfg(feature = "menu")]
fn push_world_capsule_wireframe(
    dl: &mut backlot_native::OverlayDrawList,
    proj: &backlot_native::CameraProjection,
    cap: &OrientedCapsule,
    segments: usize,
    thickness: f32,
    color: backlot_native::OverlayColor,
) -> usize {
    let segs = segments.clamp(6, 24);
    let r = cap.radius.clamp(0.005, 0.5);
    let axis = vec3_normalize_or(vec3_sub(cap.end, cap.start), [0.0, 0.0, 1.0]);
    let hint = if axis[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = vec3_normalize_or(vec3_cross(axis, hint), [1.0, 0.0, 0.0]);
    let v = vec3_normalize_or(vec3_cross(axis, u), [0.0, 1.0, 0.0]);

    let mut drawn = 0usize;
    for end_pt in [cap.start, cap.end] {
        let mut prev: Option<[f32; 3]> = None;
        for i in 0..=segs {
            let theta = (i as f32 / segs as f32) * std::f32::consts::TAU;
            let (s, c) = theta.sin_cos();
            let off = vec3_add(vec3_scale(u, r * c), vec3_scale(v, r * s));
            let world = vec3_add(end_pt, off);
            if let Some(p0) = prev {
                if backlot_native::push_world_line_3d(dl, proj, p0, world, thickness, color) {
                    drawn += 1;
                }
            }
            prev = Some(world);
        }
    }
    for (cu, cv) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
        let off = vec3_add(vec3_scale(u, r * cu), vec3_scale(v, r * cv));
        let p0 = vec3_add(cap.start, off);
        let p1 = vec3_add(cap.end, off);
        if backlot_native::push_world_line_3d(dl, proj, p0, p1, thickness, color) {
            drawn += 1;
        }
    }
    drawn
}

#[cfg(feature = "menu")]
fn push_world_ring_xy(
    dl: &mut backlot_native::OverlayDrawList,
    proj: &backlot_native::CameraProjection,
    center: [f32; 3],
    radius: f32,
    segments: usize,
    thickness: f32,
    color: backlot_native::OverlayColor,
) -> usize {
    let segs = segments.clamp(6, 24);
    let r = radius.max(0.005);
    let mut drawn = 0usize;
    let mut prev: Option<[f32; 3]> = None;
    for i in 0..=segs {
        let theta = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let (s, c) = theta.sin_cos();
        let pt = [center[0] + r * c, center[1] + r * s, center[2]];
        if let Some(p0) = prev {
            if backlot_native::push_world_line_3d(dl, proj, p0, pt, thickness, color) {
                drawn += 1;
            }
        }
        prev = Some(pt);
    }
    drawn
}

#[derive(Default)]
struct DrainedIpcDevtools {
    jumps: Vec<(u64, String, u8)>,
    hot_reload: bool,
    garments: Vec<(u64, u8, u8)>,
    native_calls: Vec<ipc_server::PendingNativeCall>,
    skeleton_inspects: Vec<ipc_server::PendingSkeletonInspect>,
    rig_calibrations: Vec<ipc_server::PendingRigCalibration>,
    custom_bodies: Vec<ipc_server::PendingCustomBodySet>,
    scene_starts: Vec<ipc_server::PendingSceneStart>,
    scene_stops: Vec<ipc_server::PendingSceneStop>,
    direct_touch_grabs: Vec<ipc_server::PendingDirectTouchGrab>,
    direct_touch_impulses: Vec<ipc_server::PendingDirectTouchImpulse>,
    xpbd_tethers: Vec<ipc_server::PendingXpbdTether>,
    pose_composers: Vec<ipc_server::PendingPoseComposer>,
    pre_expr_test_poses: Vec<ipc_server::PendingPreExprTestPose>,
    test_actors: Vec<ipc_server::PendingTestActor>,
    bench_stage_resets: Vec<ipc_server::PendingBenchStageReset>,
    injected_keys: Vec<u32>,
}

impl DrainedIpcDevtools {
    fn take_from(guard: &mut LiveIpcState) -> Self {
        Self {
            jumps: std::mem::take(&mut guard.pending_jumps),
            hot_reload: std::mem::take(&mut guard.pending_hot_reload),
            garments: std::mem::take(&mut guard.pending_garments),
            native_calls: std::mem::take(&mut guard.pending_native_calls),
            skeleton_inspects: std::mem::take(&mut guard.pending_skeleton_inspects),
            rig_calibrations: std::mem::take(&mut guard.pending_rig_calibrations),
            custom_bodies: std::mem::take(&mut guard.pending_custom_bodies),
            scene_starts: std::mem::take(&mut guard.pending_scene_starts),
            scene_stops: std::mem::take(&mut guard.pending_scene_stops),
            direct_touch_grabs: std::mem::take(&mut guard.pending_direct_touch_grabs),
            direct_touch_impulses: std::mem::take(&mut guard.pending_direct_touch_impulses),
            xpbd_tethers: std::mem::take(&mut guard.pending_xpbd_tethers),
            pose_composers: std::mem::take(&mut guard.pending_pose_composers),
            pre_expr_test_poses: std::mem::take(&mut guard.pending_pre_expr_test_poses),
            test_actors: std::mem::take(&mut guard.pending_test_actors),
            bench_stage_resets: std::mem::take(&mut guard.pending_bench_stage_resets),
            injected_keys: std::mem::take(&mut guard.pending_injected_keys),
        }
    }

    fn is_empty(&self) -> bool {
        self.jumps.is_empty()
            && !self.hot_reload
            && self.garments.is_empty()
            && self.native_calls.is_empty()
            && self.skeleton_inspects.is_empty()
            && self.rig_calibrations.is_empty()
            && self.custom_bodies.is_empty()
            && self.scene_starts.is_empty()
            && self.scene_stops.is_empty()
            && self.direct_touch_grabs.is_empty()
            && self.direct_touch_impulses.is_empty()
            && self.xpbd_tethers.is_empty()
            && self.pose_composers.is_empty()
            && self.pre_expr_test_poses.is_empty()
            && self.test_actors.is_empty()
            && self.bench_stage_resets.is_empty()
            && self.injected_keys.is_empty()
    }
}

#[derive(Debug, Clone)]
struct LiveCustomBodyEntry {
    asset: Arc<BodyMeshAsset>,
    /// The author asked for the vanilla actor to be hidden behind this body.
    hide_vanilla: bool,
    cutaway_mode: bool,
    /// Backlot has hidden the vanilla actor through a native and has not shown it again yet.
    /// Only ever true while the custom body is being drawn in its place.
    vanilla_hidden: bool,
}

/// How many ticks may pass without the renderer reporting a custom-mesh draw before a hidden
/// vanilla actor is shown again. The render thread and the script fiber are not in lockstep, so
/// a tick or two without a new draw is normal; longer than this means nothing is drawing.
const CUSTOM_BODY_DRAW_GRACE_TICKS: u64 = 8;

/// Headless-testable runtime composition root hosting `GameBridge`, `ManifestManager`,
/// `SceneRunner` (sync main tick), an off-thread `ActorSim` (1Hz over `SnapshotWriter` +
/// `CommandConsumer`), `HookDispatcher`, `AlignmentNudgeStore`, and zero-alloc `CrashRingBuffer`.
/// Control mode for Backlot's live unlocked scripted camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveCameraMode {
    /// Free 6-DoF fly camera (`WASD`/`QE` + mouse/arrows look).
    FreeFly,
    /// Orbit camera anchored to the active scene actors' midpoint (`Mouse`/`Arrows` orbit,
    /// `Scroll`/`PgUp`/`PgDn` zoom, `WASD`/`QE` pan focus offset).
    Orbit,
}

#[derive(Debug)]
pub struct RuntimeHost<B: GameBridge> {
    pub bridge: B,
    pub manifests: ManifestManager,
    pub runner: SceneRunner,
    pub layer_runner: ConditionalLayerRunner,
    pub leases: EntityLeaseRegistry,
    pub consequences: ConsequenceRegistry,
    pub hooks: HookDispatcher,
    pub rpc: Arc<RpcRegistry>,
    pub ui_registry: UiRegistry,
    pub hotkeys: HotkeyRegistry,
    pub address_table: Arc<AddressLookupTable>,
    pub target_profile: GameTargetProfile,
    pub sniffer_log: RuntimeSnifferLog,
    pub event_pipeline: EventInterceptionPipeline,
    #[cfg(feature = "menu")]
    pub menu_host: backlot_menu::MenuHost,
    #[cfg(feature = "menu")]
    preview: preview::Preview,
    #[cfg(feature = "menu")]
    bodies: bodies::Bodies,
    #[cfg(feature = "menu")]
    inspector: contact_inspector::Inspector,
    #[cfg(feature = "menu")]
    director_state: director::DirectorRuntimeState,
    #[cfg(feature = "menu")]
    pub ui_ctrl: BacklotUiController,
    #[cfg(feature = "menu")]
    native_mcm: NativeDatabindingMenuBackend,
    #[cfg(feature = "menu")]
    external_menu_asi: Option<ExternalMenuAsiClient>,
    #[cfg(feature = "menu")]
    menu_settings_path: Option<std::path::PathBuf>,
    pub native_pause_open: bool,
    was_suppressing_controls: bool,
    last_completed_prompts: Vec<u64>,
    last_evaluated_events: Vec<InterceptedGameEvent>,
    known_actor_handles: BTreeSet<u64>,
    active_custom_event_payload_hash: u64,
    synced_prompts: BTreeMap<u64, InteractionPrompt>,
    pub quarantined_packs: Vec<QuarantinedPack>,
    pub user_overrides: UserOverrides,
    pub crash_ring: CrashRingBuffer,
    pub nudges: AlignmentNudgeStore,
    pub bclip_library: BclipLibrary,
    pub local_sdf_library: Arc<LocalSdfLibrary>,
    loaded_author_body_profiles: Vec<BodyProfileSpec>,
    saved_user_body_profiles: BTreeMap<AnatomyIdentityKey, BodyProfileSpec>,
    pub direct_clips: DirectClipPlayer,
    pub pose_composer: Option<backlot_stage::PoseComposerSession>,
    pub vfs_snapshot: Arc<VfsMountSnapshot>,
    pub fi_device: backlot_vfs::BacklotFiDevice,
    pub pool_plan: PoolAdjustmentPlan,
    pub world_swaps: WorldSwapEngine,
    pub mlo_carve_outs: Vec<MloCarveOutSpec>,
    pub quests: QuestGraphRuntime,
    pub schedules: ScheduleEvaluator,
    pub audio: AudioEngine,
    pub radio: VirtualRadioRegistry,
    pub audio_overrides: AudioOverrideRegistry,
    pub lipsync: LipsyncAnalyzer,
    audio_cue_names: BTreeMap<u64, String>,
    audio_cue_cache: BTreeMap<String, AudioClipBuffer>,
    lipsync_window_scratch: Vec<LipsyncWindow>,
    affect_state: AffectState,
    breathing_foley_state: FullChainBreathingState,
    breathing_overrides_scratch: Vec<BonePoseOverride>,
    last_foley_params: FoleyParams,
    last_voice_param_update: VoiceParamUpdate,
    foley_was_active: bool,
    ground_probe_actors_scratch: Vec<EntityHandle>,
    ground_probe_reqs_scratch: Vec<WorldProbeRequest>,
    ground_probes_map: BTreeMap<EntityHandle, [Option<WorldProbeHit>; 4]>,
    fp_stabilizer: FirstPersonStabilizer,
    fp_stabilizer_enabled: bool,
    fp_free_look_yaw_deg: f32,
    fp_free_look_pitch_deg: f32,
    last_fp_camera: Option<FirstPersonCameraOutput>,
    fp_cam_was_enabled: bool,
    pub dev_console: DevConsoleState,
    pub text_prompts: TextPromptQueue,
    text_prompt_results: BTreeMap<u64, String>,
    audio_handle_map: BTreeMap<u64, u64>,
    mod_storage_root: Option<std::path::PathBuf>,
    pack_root_dirs: BTreeMap<String, std::path::PathBuf>,
    spatial_zones: BTreeMap<String, SpatialZoneSpec>,
    zones_occupied: BTreeSet<String>,
    prev_player_dead: bool,
    prev_player_vehicle: Option<EntityHandle>,
    prev_player_weapon: u32,
    prev_player_interior: u32,
    player_diff_initialized: bool,
    snapshot_writer: SnapshotWriter,
    cast_cmd_consumer: CommandConsumer,
    cached_cast_view: Arc<CastReadView>,
    local_mutation_seq: u64,
    main_snapshot: WorldSnapshot,
    pending_init_cmds: Vec<SceneCommand>,
    cmd_scratch: Vec<SceneCommand>,
    stamped_scratch: Vec<StampedCommand>,
    active_scene_ids_scratch: Vec<SceneInstanceId>,
    post_tick_scene_ids_scratch: Vec<SceneInstanceId>,
    abort_scenes_scratch: Vec<SceneInstanceId>,
    proposals_scratch: Vec<SimProposal>,
    last_1hz_sim_time_sec: Option<f64>,
    last_frame_sim_time_sec: Option<f64>,
    sim_tick_hz: f32,
    sim_tick_accum_sec: f64,
    cached_hook_query_state: Arc<HookQueryState>,
    /// Every op the backend refused or failed so far this session; each is logged once.
    reported_ops: OpReport,
    /// How many op-report lines were logged (one per distinct op and outcome).
    op_report_lines_logged: u32,
    garment_states: BTreeMap<(EntityHandle, u8), u8>,
    hook_query_initialized: bool,
    hook_query_cold_dirty: bool,
    hot_actor_handles_scratch: Vec<u64>,
    hook_query_full_rebuilds: u64,
    hook_query_hot_refreshes: u64,
    last_tick: TickId,
    crash_log_path: Option<std::path::PathBuf>,
    logger: Option<Arc<StructuredFileLogger>>,
    perf_hud_visible: bool,
    perf_tracker: PerfHudTracker,
    safe_mode_active: bool,
    safe_mode_reason: Option<String>,
    #[cfg(feature = "menu")]
    first_person_stabilizer: bool,
    #[cfg(feature = "menu")]
    body_proxy_wireframe_on: bool,
    #[cfg(feature = "menu")]
    corridor_debug_wireframe_on: bool,
    #[cfg(feature = "menu")]
    body_cal_deltas: [i16; 6],
    #[cfg(feature = "menu")]
    body_cal_base: Option<(AnatomyIdentityKey, DirectionalBodyMetricsMm)>,
    #[cfg(feature = "menu")]
    last_saved_user_body_profile_path: Option<std::path::PathBuf>,
    #[cfg(feature = "menu")]
    last_exported_body_profile_path: Option<std::path::PathBuf>,
    #[cfg(feature = "menu")]
    last_nudge_dy_mm: f32,
    live_freecam_active: bool,
    live_freecam_mode: LiveCameraMode,
    live_freecam_auto_owned: bool,
    scene_camera_auto_unlock: bool,
    scene_camera_suppressed_for_scene: bool,
    live_freecam_pos: [f32; 3],
    live_freecam_rot_deg: [f32; 3],
    live_freecam_fov_deg: f32,
    live_freecam_orbit_target: [f32; 3],
    live_freecam_orbit_target_seeded: bool,
    live_freecam_orbit_pan: [f32; 3],
    live_freecam_orbit_radius: f32,
    live_freecam_wheel_accum: i32,
    live_freecam_held_keys: BTreeSet<u32>,
    scene_cam_actor_scratch: Vec<EntityHandle>,
    bridge_anim_names_synced: bool,
    #[cfg(feature = "menu")]
    last_nudge_dz_mm: f32,
    #[cfg(feature = "menu")]
    last_spring_scale: f32,
    last_backlot_paths: Option<BacklotPaths>,
    last_overlay_command_count: u64,
    last_cosave_backup_used: bool,
    last_selftest_summary: Option<LiveBootSelfTestSummary>,
    last_addresslib_mismatch: Option<String>,
    #[cfg(feature = "menu")]
    pub toasts: ToastQueue,
    #[cfg(feature = "menu")]
    builtin_pack_toggle_map: BTreeMap<u64, String>,
    #[cfg(feature = "menu")]
    discovered_pack_ids: Vec<String>,
    #[cfg(feature = "menu")]
    known_disabled_hooks: BTreeSet<(u64, String)>,
    worker_shared: Arc<CastWorkerShared>,
    worker_handle: Option<JoinHandle<()>>,
    loaded_plugins: Vec<LoadedPluginSet>,
    active_custom_bodies: BTreeMap<EntityHandle, LiveCustomBodyEntry>,
    ipc_test_actor_preset: Option<String>,
    last_custom_mesh_nonempty: bool,
    /// Renderer draw counter last seen, and the tick it last moved on. See
    /// [`Self::sync_vanilla_visibility`].
    custom_mesh_draws_seen: u64,
    custom_mesh_draw_tick: Option<TickId>,
    curr_tier2_snapshot: backlot_native::Tier2DeformSnapshot,
    prev_tier2_snapshot: backlot_native::Tier2DeformSnapshot,
    prompt_page_index: usize,
    last_focus_target: Option<EntityHandle>,
}

impl<B: GameBridge> Drop for RuntimeHost<B> {
    fn drop(&mut self) {
        // Last resort only. A live session restores on the script fiber before it gets here
        // (`restore_native_state`), and a gate trip has already emptied the list.
        if self.bridge.can_restore_game_state() {
            self.restore_hidden_vanilla_actors();
        } else {
            self.clear_custom_meshes(self.last_tick);
        }
        {
            let mut ctrl = match self.worker_shared.control.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            #[cfg(feature = "menu")]
            if let Some(logger) = &self.logger {
                self.bodies.drain_logs_on_shutdown(logger, &mut ctrl.pending_requests);
            }
            ctrl.shutdown = true;
            self.worker_shared.wake.notify_all();
        }
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    /// Construct a deterministic headless/offline runtime host (uses offline `AudioEngine::new`).
    pub fn new(bridge: B, initial_packs: &[PackManifest]) -> Self {
        Self::new_with_audio(
            bridge,
            initial_packs,
            AudioEngine::new(DEFAULT_OUTPUT_SAMPLE_RATE),
        )
    }

    /// Construct a live runtime host using non-blocking real-time WASAPI/Null `AudioEngine::new_live`.
    pub fn new_live(bridge: B, initial_packs: &[PackManifest]) -> Self {
        Self::new_with_audio(
            bridge,
            initial_packs,
            AudioEngine::new_live(DEFAULT_OUTPUT_SAMPLE_RATE),
        )
    }

    /// Construct a runtime host with an explicit [`AudioEngine`] (live, custom sink, or offline).
    pub fn new_with_audio(
        bridge: B,
        initial_packs: &[PackManifest],
        audio: AudioEngine,
    ) -> Self {
        let mut init_cmds = Vec::new();
        let manifests = ManifestManager::new(initial_packs, &mut init_cmds);
        let (snapshot_writer, snapshot_reader) = triple_buffered_snapshot(64, 512, 32, 32);
        let (cmd_producer, cast_cmd_consumer) = command_queue_pair(256, 256);
        let initial_view = Arc::new(CastReadView::default());
        // Hooks dispatched before the first tick must already see the backend's real state.
        let initial_live_caps = bridge.capabilities().live;

        let worker_shared = Arc::new(CastWorkerShared {
            control: Mutex::new(WorkerControl {
                requested_epoch: 0,
                completed_epoch: 0,
                sent_mutation_seq: 0,
                acked_mutation_seq: 0,
                shutdown: false,
                worker_exited: false,
                active_actor_tags: Vec::with_capacity(32),
                pending_mutations: VecDeque::with_capacity(32),
                pending_requests: VecDeque::with_capacity(4),
            }),
            wake: Condvar::new(),
            done: Condvar::new(),
            proposals: Mutex::new(Vec::with_capacity(16)),
            read_view: Mutex::new((0, Arc::clone(&initial_view))),
        });

        let worker_ref = Arc::clone(&worker_shared);
        let worker_handle = thread::spawn(move || {
            run_cast_worker(worker_ref, snapshot_reader, cmd_producer);
        });

        let mut host = Self {
            bridge,
            manifests,
            runner: SceneRunner::default(),
            layer_runner: ConditionalLayerRunner::default(),
            leases: EntityLeaseRegistry::new(),
            consequences: ConsequenceRegistry::new(),
            hooks: HookDispatcher::default(),
            rpc: Arc::new(RpcRegistry::new()),
            ui_registry: UiRegistry::default(),
            hotkeys: HotkeyRegistry::new(),
            address_table: Arc::new(AddressLookupTable::default()),
            target_profile: GameTargetProfile::gta6_default(),
            sniffer_log: RuntimeSnifferLog::default(),
            event_pipeline: EventInterceptionPipeline::default(),
            #[cfg(feature = "menu")]
            menu_host: backlot_menu::MenuHost::new(),
            #[cfg(feature = "menu")]
            preview: preview::Preview::default(),
            #[cfg(feature = "menu")]
            bodies: bodies::Bodies::default(),
            #[cfg(feature = "menu")]
            inspector: contact_inspector::Inspector::default(),
            #[cfg(feature = "menu")]
            director_state: director::DirectorRuntimeState::default(),
            #[cfg(feature = "menu")]
            ui_ctrl: BacklotUiController::new(),
            #[cfg(feature = "menu")]
            native_mcm: NativeDatabindingMenuBackend::default(),
            #[cfg(feature = "menu")]
            external_menu_asi: ExternalMenuAsiClient::try_connect_loaded(),
            #[cfg(feature = "menu")]
            menu_settings_path: None,
            native_pause_open: false,
            was_suppressing_controls: false,
            last_completed_prompts: Vec::new(),
            last_evaluated_events: Vec::new(),
            known_actor_handles: BTreeSet::new(),
            active_custom_event_payload_hash: 0,
            synced_prompts: BTreeMap::new(),
            quarantined_packs: Vec::new(),
            user_overrides: UserOverrides::default(),
            crash_ring: CrashRingBuffer::default(),
            nudges: AlignmentNudgeStore::default(),
            bclip_library: BclipLibrary::new(),
            local_sdf_library: Arc::new(LocalSdfLibrary::new()),
            loaded_author_body_profiles: Vec::new(),
            saved_user_body_profiles: BTreeMap::new(),
            direct_clips: DirectClipPlayer::new(),
            pose_composer: None,
            vfs_snapshot: Arc::new(VfsMountSnapshot::default()),
            fi_device: backlot_vfs::BacklotFiDevice::new(),
            pool_plan: PoolAdjustmentPlan::default(),
            world_swaps: WorldSwapEngine::default(),
            mlo_carve_outs: Vec::new(),
            quests: QuestGraphRuntime::new(),
            schedules: ScheduleEvaluator::new(),
            audio,
            radio: VirtualRadioRegistry::new(),
            audio_overrides: AudioOverrideRegistry::default(),
            lipsync: LipsyncAnalyzer::new(),
            audio_cue_names: BTreeMap::new(),
            audio_cue_cache: BTreeMap::new(),
            lipsync_window_scratch: Vec::with_capacity(8),
            affect_state: AffectState::default(),
            breathing_foley_state: FullChainBreathingState::new(),
            breathing_overrides_scratch: Vec::with_capacity(8),
            last_foley_params: FoleyParams::default(),
            last_voice_param_update: VoiceParamUpdate::default(),
            foley_was_active: false,
            ground_probe_actors_scratch: Vec::with_capacity(16),
            ground_probe_reqs_scratch: Vec::with_capacity(64),
            ground_probes_map: BTreeMap::new(),
            fp_stabilizer: FirstPersonStabilizer::new(FirstPersonStabilizerConfig {
                horizon_cutoff_hz: 1.2,
                position_cutoff_hz: Some(6.0),
                max_free_look_yaw_deg: 60.0,
                max_free_look_pitch_deg: 40.0,
                hide_local_head: true,
                near_clip_m: 0.05,
            }),
            fp_stabilizer_enabled: false,
            fp_free_look_yaw_deg: 0.0,
            fp_free_look_pitch_deg: 0.0,
            last_fp_camera: None,
            fp_cam_was_enabled: false,
            dev_console: DevConsoleState::new(),
            text_prompts: TextPromptQueue::new(),
            text_prompt_results: BTreeMap::new(),
            audio_handle_map: BTreeMap::new(),
            mod_storage_root: None,
            pack_root_dirs: BTreeMap::new(),
            spatial_zones: BTreeMap::new(),
            zones_occupied: BTreeSet::new(),
            prev_player_dead: false,
            prev_player_vehicle: None,
            prev_player_weapon: 0,
            prev_player_interior: 0,
            player_diff_initialized: false,
            snapshot_writer,
            cast_cmd_consumer,
            cached_cast_view: initial_view,
            local_mutation_seq: 0,
            main_snapshot: WorldSnapshot::with_capacity(64, 512, 32, 32),
            pending_init_cmds: init_cmds,
            cmd_scratch: Vec::with_capacity(64),
            stamped_scratch: Vec::with_capacity(128),
            active_scene_ids_scratch: Vec::with_capacity(16),
            post_tick_scene_ids_scratch: Vec::with_capacity(16),
            abort_scenes_scratch: Vec::with_capacity(16),
            proposals_scratch: Vec::with_capacity(16),
            last_1hz_sim_time_sec: None,
            last_frame_sim_time_sec: None,
            sim_tick_hz: DEFAULT_SIM_TICK_HZ,
            sim_tick_accum_sec: 0.0,
            cached_hook_query_state: Arc::new(HookQueryState {
                live_capabilities: Some(initial_live_caps),
                ..HookQueryState::default()
            }),
            reported_ops: OpReport::EMPTY,
            op_report_lines_logged: 0,
            garment_states: BTreeMap::new(),
            hook_query_initialized: false,
            hook_query_cold_dirty: true,
            hot_actor_handles_scratch: Vec::with_capacity(64),
            hook_query_full_rebuilds: 0,
            hook_query_hot_refreshes: 0,
            last_tick: 0,
            crash_log_path: None,
            logger: None,
            perf_hud_visible: false,
            perf_tracker: PerfHudTracker::default(),
            safe_mode_active: false,
            safe_mode_reason: None,
            #[cfg(feature = "menu")]
            first_person_stabilizer: false,
            #[cfg(feature = "menu")]
            body_proxy_wireframe_on: false,
            #[cfg(feature = "menu")]
            corridor_debug_wireframe_on: false,
            #[cfg(feature = "menu")]
            body_cal_deltas: [0; 6],
            #[cfg(feature = "menu")]
            body_cal_base: None,
            #[cfg(feature = "menu")]
            last_saved_user_body_profile_path: None,
            #[cfg(feature = "menu")]
            last_exported_body_profile_path: None,
            #[cfg(feature = "menu")]
            last_nudge_dy_mm: 0.0,
            live_freecam_active: false,
            live_freecam_mode: LiveCameraMode::FreeFly,
            live_freecam_auto_owned: false,
            scene_camera_auto_unlock: true,
            scene_camera_suppressed_for_scene: false,
            live_freecam_pos: [0.0, 0.0, 0.0],
            live_freecam_rot_deg: [0.0, 0.0, 0.0],
            live_freecam_fov_deg: 65.0,
            live_freecam_orbit_target: [0.0, 0.0, 0.0],
            live_freecam_orbit_target_seeded: false,
            live_freecam_orbit_pan: [0.0, 0.0, 0.0],
            live_freecam_orbit_radius: 2.6,
            live_freecam_wheel_accum: 0,
            live_freecam_held_keys: BTreeSet::new(),
            scene_cam_actor_scratch: Vec::with_capacity(8),
            bridge_anim_names_synced: false,
            #[cfg(feature = "menu")]
            last_nudge_dz_mm: 0.0,
            #[cfg(feature = "menu")]
            last_spring_scale: 1.0,
            last_backlot_paths: None,
            last_overlay_command_count: 0,
            last_cosave_backup_used: false,
            last_selftest_summary: None,
            last_addresslib_mismatch: None,
            #[cfg(feature = "menu")]
            toasts: ToastQueue::new(),
            #[cfg(feature = "menu")]
            builtin_pack_toggle_map: BTreeMap::new(),
            #[cfg(feature = "menu")]
            discovered_pack_ids: Vec::new(),
            #[cfg(feature = "menu")]
            known_disabled_hooks: BTreeSet::new(),
            worker_shared,
            worker_handle: Some(worker_handle),
            loaded_plugins: Vec::new(),
            active_custom_bodies: BTreeMap::new(),
            ipc_test_actor_preset: None,
            last_custom_mesh_nonempty: false,
            custom_mesh_draws_seen: backlot_native::global_custom_mesh_queue()
                .custom_draws_completed(),
            custom_mesh_draw_tick: None,
            curr_tier2_snapshot: backlot_native::Tier2DeformSnapshot::with_fixed_capacity(),
            prev_tier2_snapshot: backlot_native::Tier2DeformSnapshot::with_fixed_capacity(),
            prompt_page_index: 0,
            last_focus_target: None,
        };
        if !initial_packs.is_empty() {
            host.index_pack_audio_cues(initial_packs);
            for pack in initial_packs {
                for bp in &pack.body_profiles {
                    host.loaded_author_body_profiles.push(bp.clone());
                }
            }
            host.rebuild_runner_body_profiles();
        }
        host
    }

    /// Return the most recently evaluated [`FoleyParams`] from `AffectState` + breathing.
    pub fn last_foley_params(&self) -> FoleyParams {
        self.last_foley_params
    }

    /// Shows or hides the vanilla actor. Returns whether the bridge reported the native as
    /// issued; off the script fiber or behind a closed safety gate it is rejected.
    fn set_actor_native_visibility(bridge: &mut B, actor: EntityHandle, visible: bool) -> bool {
        if actor.raw == 0 {
            return false;
        }
        bridge
            .invoke_live_native(
                "SET_ENTITY_VISIBLE",
                &[
                    backlot_bridge::ipc::LiveNativeArg::Int(i64::from(actor.raw)),
                    backlot_bridge::ipc::LiveNativeArg::Bool(visible),
                ],
            )
            .ok
    }

    /// Hides a vanilla actor only while its custom body is really on screen, and shows it again
    /// the moment that stops being true.
    ///
    /// "On screen" needs both halves: this tick's packet carries the actor (`drawn`, indexed by
    /// draw slot), and the renderer is reporting completed custom-mesh draws. Without the
    /// second half a body that is published but never rendered (no DX12 present hook, or a
    /// policy the renderer rejects) would leave the actor invisible with nothing in its place.
    fn sync_vanilla_visibility(
        &mut self,
        tick: TickId,
        drawn: &[bool; backlot_native::MAX_TIER2_ACTORS],
    ) {
        let draws = backlot_native::global_custom_mesh_queue().custom_draws_completed();
        if draws != self.custom_mesh_draws_seen {
            self.custom_mesh_draws_seen = draws;
            self.custom_mesh_draw_tick = Some(tick);
        }
        let renderer_drawing = self
            .custom_mesh_draw_tick
            .is_some_and(|seen| tick.abs_diff(seen) <= CUSTOM_BODY_DRAW_GRACE_TICKS);
        for (draw_slot, (&actor, entry)) in self.active_custom_bodies.iter_mut().enumerate() {
            let want_hidden = entry.hide_vanilla
                && renderer_drawing
                && drawn.get(draw_slot).copied().unwrap_or(false);
            // The flag follows the game, not the wish: it only changes when the native went
            // through, so a rejected "show" is retried on the next tick.
            if want_hidden != entry.vanilla_hidden
                && Self::set_actor_native_visibility(&mut self.bridge, actor, !want_hidden)
            {
                entry.vanilla_hidden = want_hidden;
            }
        }
    }

    fn resolve_custom_body_actor(&self, actor_handle_req: u64) -> Option<EntityHandle> {
        let player_h = self.main_snapshot.player_handle;
        if actor_handle_req == 1 {
            return if player_h.is_valid() {
                Some(player_h)
            } else {
                self.main_snapshot.actors.first().map(|a| a.handle)
            };
        }
        if actor_handle_req == 0 {
            if let Some(target_h) = self.main_snapshot.lock_on_target.filter(|h| h.is_valid()) {
                if let Some(found) = self
                    .main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == target_h)
                {
                    return Some(found.handle);
                }
            }
            let player_pos = self
                .main_snapshot
                .actors
                .iter()
                .find(|a| a.handle == player_h)
                .map(|a| a.root.position)
                .unwrap_or([0.0; 3]);
            if let Some(nearest) = self
                .main_snapshot
                .actors
                .iter()
                .filter(|a| a.handle != player_h)
                .min_by(|a, b| {
                    let da = (a.root.position[0] - player_pos[0]).hypot(a.root.position[1] - player_pos[1]);
                    let db = (b.root.position[0] - player_pos[0]).hypot(b.root.position[1] - player_pos[1]);
                    da.total_cmp(&db)
                })
            {
                return Some(nearest.handle);
            }
            return if player_h.is_valid() {
                Some(player_h)
            } else {
                self.main_snapshot.actors.first().map(|a| a.handle)
            };
        }
        if let Some(found) = self.main_snapshot.actors.iter().find(|a| {
            u64::from(a.handle.raw) == actor_handle_req
                || pack_opaque_handle(a.handle.raw, a.handle.gen) == actor_handle_req
        }) {
            return Some(found.handle);
        }
        Some(EntityHandle::new(actor_handle_req as u32, 1))
    }

    fn resolve_bmesh_path(&self, raw: &str) -> std::path::PathBuf {
        let trimmed = raw.trim();
        let direct = std::path::PathBuf::from(trimmed);
        if direct.is_file() {
            return direct;
        }
        if direct.is_dir() {
            let nested = direct.join("body.bmesh");
            if nested.is_file() {
                return nested;
            }
        }
        for dir in self.pack_root_dirs.values() {
            let cand = dir.join(trimmed);
            if cand.is_file() {
                return cand;
            }
            let b = dir.join("body.bmesh");
            if dir.file_name().and_then(|n| n.to_str()) == Some(trimmed) && b.is_file() {
                return b;
            }
            if let Some(parent) = dir.parent() {
                let pc = parent.join(trimmed);
                if pc.is_file() {
                    return pc;
                }
            }
        }
        if let Some(paths) = &self.last_backlot_paths {
            let p1 = paths.packs_dir.join(trimmed);
            if p1.is_file() {
                return p1;
            }
            let p2 = paths.packs_dir.join(trimmed).join("body.bmesh");
            if p2.is_file() {
                return p2;
            }
        }
        direct
    }

    /// Load/bind or clear a live `.bmesh` custom body mesh for `actor_handle` and update vanilla visibility.
    pub fn apply_custom_body_request(
        &mut self,
        actor_handle: u64,
        bmesh_path: Option<String>,
        hide_vanilla: bool,
        cutaway_mode: bool,
    ) -> StudioIpcResponse {
        let gpu_compute_active = backlot_native::global_custom_mesh_queue().is_gpu_compute_active();
        let Some(actor_h) = self.resolve_custom_body_actor(actor_handle) else {
            return StudioIpcResponse::CustomBodyStatus {
                ok: false,
                actor_handle,
                active: false,
                vertex_count: 0,
                morph_count: 0,
                gpu_compute_active,
                message: "no matching live actor found".into(),
            };
        };

        let Some(raw_path) = bmesh_path else {
            let removed = self.active_custom_bodies.remove(&actor_h);
            if removed.as_ref().is_some_and(|e| e.vanilla_hidden) {
                Self::set_actor_native_visibility(&mut self.bridge, actor_h, true);
            }
            if self.active_custom_bodies.is_empty() {
                let _ = backlot_native::global_custom_mesh_queue().publish_with(|dst| {
                    dst.clear_for_tick(
                        self.last_tick,
                        [
                            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
                            0.0, 1.0,
                        ],
                        [0.0; 3],
                    );
                });
                self.last_custom_mesh_nonempty = false;
            }
            return StudioIpcResponse::CustomBodyStatus {
                ok: true,
                actor_handle: u64::from(actor_h.raw),
                active: false,
                vertex_count: 0,
                morph_count: 0,
                gpu_compute_active,
                message: if removed.is_some() {
                    format!("cleared custom body for actor {} and restored vanilla visibility", actor_h.raw)
                } else {
                    format!("actor {} had no active custom body", actor_h.raw)
                },
            };
        };

        let resolved = self.resolve_bmesh_path(&raw_path);
        let asset = match BodyMeshAsset::load_from_file(&resolved) {
            Ok(a) => a,
            Err(err) => {
                return StudioIpcResponse::CustomBodyStatus {
                    ok: false,
                    actor_handle: u64::from(actor_h.raw),
                    active: self.active_custom_bodies.contains_key(&actor_h),
                    vertex_count: 0,
                    morph_count: 0,
                    gpu_compute_active,
                    message: format!("failed to load `{}`: {err}", resolved.display()),
                };
            }
        };

        let vertex_count = asset.vertices.len() as u32;
        let morph_count = asset.morphs.len() as u16;
        let resolved_str = resolved.display().to_string();
        // Binding never hides the vanilla actor by itself. `publish_custom_meshes` hides it once
        // the body is being drawn, and un-hides an actor a replaced body had hidden if this one
        // is not.
        let vanilla_hidden = self
            .active_custom_bodies
            .get(&actor_h)
            .is_some_and(|e| e.vanilla_hidden);
        self.active_custom_bodies.insert(
            actor_h,
            LiveCustomBodyEntry {
                asset: Arc::new(asset),
                hide_vanilla,
                cutaway_mode,
                vanilla_hidden,
            },
        );
        self.publish_custom_meshes(self.last_tick);

        StudioIpcResponse::CustomBodyStatus {
            ok: true,
            actor_handle: u64::from(actor_h.raw),
            active: true,
            vertex_count,
            morph_count,
            gpu_compute_active: backlot_native::global_custom_mesh_queue().is_gpu_compute_active(),
            message: format!(
                "bound custom body `{}` to actor {} (hide_vanilla={}, cutaway={}){}",
                resolved_str,
                actor_h.raw,
                hide_vanilla,
                cutaway_mode,
                if hide_vanilla {
                    "; the vanilla actor is hidden only while the custom body is drawn"
                } else {
                    ""
                }
            ),
        }
    }

    fn publish_custom_meshes(&mut self, tick: TickId) {
        let drawn = self.publish_custom_mesh_packet(tick);
        self.sync_vanilla_visibility(tick, &drawn);
    }

    /// Publishes this tick's custom-mesh packet and reports, per draw slot (the position of the
    /// body in `active_custom_bodies`), whether that body is in it.
    fn publish_custom_mesh_packet(
        &mut self,
        tick: TickId,
    ) -> [bool; backlot_native::MAX_TIER2_ACTORS] {
        let mut drawn = [false; backlot_native::MAX_TIER2_ACTORS];
        if !self.main_snapshot.actors.is_empty() && !self.active_custom_bodies.is_empty() {
            let stale: Vec<EntityHandle> = self
                .active_custom_bodies
                .keys()
                .copied()
                .filter(|h| !self.main_snapshot.actors.iter().any(|a| a.handle == *h))
                .collect();
            for h in stale {
                if let Some(entry) = self.active_custom_bodies.remove(&h) {
                    if entry.vanilla_hidden {
                        Self::set_actor_native_visibility(&mut self.bridge, h, true);
                    }
                }
            }
        }

        let policy = backlot_native::global_custom_mesh_queue().post_present_mesh_policy();
        let any_permitted = self.active_custom_bodies.values().any(|entry| {
            let flags = if entry.cutaway_mode {
                backlot_native::CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE
            } else {
                0
            };
            backlot_native::should_draw_post_present_actor(policy, flags)
        });
        // A bound body that nothing will draw: no renderer that can (anything but the DX12
        // overlay), or a policy that draws none of the bound bodies. Checked only until it
        // has been reported, so a session with drawable bodies pays one comparison a tick.
        if !self.active_custom_bodies.is_empty()
            && !self.reported_ops.is_unsupported(BridgeOp::CustomBodyDraw)
            && !(any_permitted
                && self
                    .bridge
                    .capabilities()
                    .live
                    .contains(Capability::CustomBodyDraw))
        {
            self.note_op_report(OpReport::unsupported(BridgeOp::CustomBodyDraw));
        }

        if self.active_custom_bodies.is_empty() || !any_permitted {
            if self.last_custom_mesh_nonempty {
                let _ = backlot_native::global_custom_mesh_queue().publish_with(|dst| {
                    dst.clear_for_tick(
                        tick,
                        [
                            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
                            0.0, 1.0,
                        ],
                        [0.0; 3],
                    );
                });
                self.last_custom_mesh_nonempty = false;
            }
            return drawn;
        }

        let (vw, vh) = backlot_native::global_overlay_queue().viewport_size();
        let Some((cam_proj, cam_eye)) =
            camera_projection_from_snapshot(&self.main_snapshot, vw, vh)
        else {
            return drawn;
        };
        let view_proj = cam_proj.view_proj.to_cols_array();
        let deform_buf = self.runner.active_deform_buffer();
        let morph_map = self.runner.active_morph_weights();
        let mut bone_tfs_scratch: Vec<(u16, TransformPod)> = Vec::with_capacity(64);
        let mut drew_any = false;

        let published = backlot_native::global_custom_mesh_queue().publish_with(|dst| {
            dst.clear_for_tick(tick, view_proj, cam_eye);
            for (draw_slot, (&actor_h, entry)) in self
                .active_custom_bodies
                .iter()
                .take(backlot_native::MAX_TIER2_ACTORS)
                .enumerate()
            {
                let Some(actor_snap) = self
                    .main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == actor_h)
                else {
                    continue;
                };
                bone_tfs_scratch.clear();
                bone_tfs_scratch.push((SKEL_ROOT, actor_snap.root));
                bone_tfs_scratch.extend_from_slice(self.main_snapshot.bones_for(actor_snap));

                let weights = morph_map.get(&actor_h).copied().unwrap_or_default();
                let skinned = skin_and_morph_bmesh_from_pods(&entry.asset, &bone_tfs_scratch, &weights);
                if skinned.is_empty() || entry.asset.indices.is_empty() {
                    continue;
                }

                let (cutaway_plane, flags) = if entry.cutaway_mode {
                    let axis = vec3_normalize_or(
                        quat_rotate_vec3(actor_snap.root.rotation, [1.0, 0.0, 0.0]),
                        [1.0, 0.0, 0.0],
                    );
                    let pelvis_pos = bone_tfs_scratch
                        .iter()
                        .find_map(|&(id, tf)| (id == SKEL_PELVIS).then_some(tf.position))
                        .unwrap_or(actor_snap.root.position);
                    let d = vec3_dot(axis, pelvis_pos);
                    (
                        [axis[0], axis[1], axis[2], d],
                        backlot_native::CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE,
                    )
                } else {
                    ([0.0; 4], 0)
                };
                if !backlot_native::should_draw_post_present_actor(policy, flags) {
                    continue;
                }

                let base_v_off = dst.vertices.len() as u32;
                let base_i_off = dst.indices.len() as u32;
                dst.vertices.reserve(skinned.len());
                for v in &skinned {
                    dst.vertices.push(backlot_native::NativeDeformVertexPod::with_region_and_material(
                        v.pos,
                        v.normal,
                        v.region_mask,
                        v.material_id,
                    ));
                }
                dst.indices.reserve(entry.asset.indices.len());
                for &idx in &entry.asset.indices {
                    dst.indices.push(base_v_off + idx);
                }

                dst.actors.push(backlot_native::CustomMeshActorDraw {
                    actor_slot: draw_slot as u32,
                    vertex_offset: base_v_off,
                    vertex_count: skinned.len() as u32,
                    index_offset: base_i_off,
                    index_count: entry.asset.indices.len() as u32,
                    cutaway_plane,
                    flags,
                });

                if let Some(src_entry) = deform_buf.actors.iter().find(|e| e.actor_id == actor_h) {
                    for pod in deform_buf
                        .iter_primitives_for_slot(src_entry.actor_slot)
                        .take(backlot_native::MAX_TIER2_PRIMITIVES_PER_ACTOR)
                    {
                        let mut npod =
                            backlot_native::NativeDeformFieldPod::from_bytes(&pod.to_bytes());
                        npod.actor_slot = draw_slot as u32;
                        dst.deform_fields.push(npod);
                    }
                }
                drew_any = true;
                drawn[draw_slot] = true;
            }
        });
        self.last_custom_mesh_nonempty = drew_any;
        if published {
            drawn
        } else {
            // No free slot: the renderer still holds an older packet, so nothing new is shown.
            [false; backlot_native::MAX_TIER2_ACTORS]
        }
    }

    /// Return the most recent [`VoiceParamUpdate`] dispatched to [`AudioEngine::set_foley_params`].
    pub fn last_voice_param_update(&self) -> VoiceParamUpdate {
        self.last_voice_param_update
    }

    /// Enable or disable live [`FirstPersonStabilizer`] camera horizon/bob filtering and local head culling.
    pub fn set_first_person_stabilizer(&mut self, enabled: bool) {
        self.fp_stabilizer_enabled = enabled;
        #[cfg(feature = "menu")]
        {
            self.first_person_stabilizer = enabled;
            self.ui_ctrl.creator.sliders.first_person_stabilizer = enabled;
        }
        let player = self.main_snapshot.player_handle;
        if enabled {
            self.fp_stabilizer.reset();
            let cfg = self.fp_stabilizer.config();
            if player.is_valid() {
                self.runner.enable_first_person(player, cfg);
                self.pending_init_cmds
                    .push(SceneCommand::SetFirstPersonHeadVisibility {
                        actor: player,
                        visible: !cfg.hide_local_head,
                        near_clip_m: cfg.near_clip_m,
                    });
            }
        } else {
            self.fp_stabilizer.reset();
            self.last_fp_camera = None;
            self.runner.disable_first_person(&mut self.pending_init_cmds);
            if player.is_valid() {
                self.pending_init_cmds
                    .push(SceneCommand::SetFirstPersonHeadVisibility {
                        actor: player,
                        visible: true,
                        near_clip_m: 0.15,
                    });
            }
            if self.fp_cam_was_enabled {
                self.fp_cam_was_enabled = false;
                if !self.live_freecam_active {
                    self.pending_init_cmds.push(SceneCommand::CameraInput(
                        CameraInputCommand::EnableFreeCam {
                            enabled: false,
                            position: [0.0; 3],
                            rotation_deg: [0.0; 3],
                            fov_deg: 65.0,
                        },
                    ));
                }
            }
        }
    }

    /// Update clamped free-look `(yaw_deg, pitch_deg)` angles for the active first-person stabilizer.
    pub fn set_first_person_free_look(&mut self, yaw_deg: f32, pitch_deg: f32) {
        self.fp_free_look_yaw_deg = yaw_deg;
        self.fp_free_look_pitch_deg = pitch_deg;
        self.runner.set_first_person_free_look(yaw_deg, pitch_deg);
    }

    /// Return the latest horizon-stabilized [`FirstPersonCameraOutput`] if active.
    pub fn first_person_camera(&self) -> Option<FirstPersonCameraOutput> {
        self.last_fp_camera.or_else(|| self.runner.first_person_camera())
    }

    /// Set the active [`BacklotPaths`] for user profile persistence & export (also set automatically
    /// by [`Self::load_from_paths`]).
    pub fn set_backlot_paths(&mut self, paths: BacklotPaths) {
        self.last_backlot_paths = Some(paths);
    }

    /// Path of the most recently saved Tier-1 user calibration TOML (`SaveUserBodyCalibration`).
    #[cfg(feature = "menu")]
    pub fn last_saved_user_body_profile_path(&self) -> Option<&std::path::Path> {
        self.last_saved_user_body_profile_path.as_deref()
    }

    /// Path of the most recently exported author `body_profile.toml` (`ExportAuthorBodyProfile`).
    #[cfg(feature = "menu")]
    pub fn last_exported_body_profile_path(&self) -> Option<&std::path::Path> {
        self.last_exported_body_profile_path.as_deref()
    }

    /// Configure an optional path where trapped FFI panics automatically flush the crash ring.
    pub fn set_crash_log_path(&mut self, path: impl Into<std::path::PathBuf>) {
        self.crash_log_path = Some(path.into());
    }

    /// Configure the path where `menu_settings.json` is automatically saved when menu actions occur.
    #[cfg(feature = "menu")]
    pub fn set_menu_settings_path(&mut self, path: impl Into<std::path::PathBuf>) {
        self.menu_settings_path = Some(path.into());
    }

    /// Configure the Tier 2 fixed-timestep `OnTickSim` frequency in Hz (clamped to `10.0..=30.0`, default `20.0`).
    pub fn set_sim_tick_hz(&mut self, hz: f32) {
        if hz.is_finite() {
            self.sim_tick_hz = hz.clamp(MIN_SIM_TICK_HZ, MAX_SIM_TICK_HZ);
        }
    }

    /// Current Tier 2 fixed-timestep `OnTickSim` frequency in Hz.
    pub fn sim_tick_hz(&self) -> f32 {
        self.sim_tick_hz
    }

    /// Diagnostic counters `(full_query_rebuilds, hot_query_refreshes)` for hook dispatch profiling.
    pub fn hook_query_counters(&self) -> (u64, u64) {
        (self.hook_query_full_rebuilds, self.hook_query_hot_refreshes)
    }

    /// Block until the off-thread 1Hz `backlot-cast` worker finishes all requested ticks and mutations.
    pub fn flush_cast_worker(&self) {
        let mut ctrl = match self.worker_shared.control.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        while !ctrl.worker_exited
            && (ctrl.completed_epoch < ctrl.requested_epoch
                || ctrl.acked_mutation_seq < ctrl.sent_mutation_seq
                || !ctrl.pending_mutations.is_empty()
                || !ctrl.pending_requests.is_empty())
        {
            ctrl = match self.worker_shared.done.wait(ctrl) {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
        }
    }

    fn enqueue_cast_mutation(&mut self, mutation: CastMutation) {
        let seq = {
            let mut ctrl = match self.worker_shared.control.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            ctrl.sent_mutation_seq = ctrl.sent_mutation_seq.saturating_add(1);
            let seq = ctrl.sent_mutation_seq;
            ctrl.pending_mutations.push_back((seq, mutation));
            self.worker_shared.wake.notify_all();
            seq
        };
        self.local_mutation_seq = seq;
        self.hook_query_cold_dirty = true;
    }

    pub fn set_cast_custom_meter(
        &mut self,
        actor_seed: u64,
        key: impl Into<String>,
        state: CustomMeterState,
    ) -> InternedId {
        let key_str = key.into();
        let id = Arc::make_mut(&mut self.cached_cast_view).apply_custom_meter(
            actor_seed,
            &key_str,
            state,
        );
        self.enqueue_cast_mutation(CastMutation::SetCustomMeter {
            actor_seed,
            key: key_str,
            state,
        });
        id
    }

    pub fn save_cast_sidecar(
        &self,
        path: &Path,
        save_slot_hash: u64,
    ) -> Result<SidecarEnvelope, PersistenceError> {
        self.flush_cast_worker();
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut ctrl = match self.worker_shared.control.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            ctrl.pending_requests.push_back(WorkerRequest::SaveSidecar {
                path: path.to_path_buf(),
                save_slot_hash,
                sim_time_sec: self.main_snapshot.sim_time_sec,
                quests: self.quests.snapshot_states(),
                active_schedules: self.schedules.snapshot_active(),
                reply: tx,
            });
            self.worker_shared.wake.notify_all();
        }
        rx.recv().unwrap_or_else(|_| {
            Err(PersistenceError::InvalidData(
                "cast worker unavailable".into(),
            ))
        })
    }

    pub fn load_cast_sidecar(&mut self, path: &Path) -> Result<SidecarEnvelope, PersistenceError> {
        self.flush_cast_worker();
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut ctrl = match self.worker_shared.control.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            ctrl.pending_requests.push_back(WorkerRequest::LoadSidecar {
                path: path.to_path_buf(),
                current_tick: self.last_tick,
                reply: tx,
            });
            self.worker_shared.wake.notify_all();
        }
        let (env, used_bak) = rx.recv().unwrap_or_else(|_| {
            Err(PersistenceError::InvalidData(
                "cast worker unavailable".into(),
            ))
        })?;
        self.last_cosave_backup_used = used_bak;
        if used_bak {
            self.log_msg(
                "WARN",
                "cosave",
                "primary .simstate failed validation; recovered rolling .bak save",
            );
            self.push_toast_warning(
                "Cosave Recovered",
                "Primary save damaged; loaded rolling .simstate.bak backup.",
            );
        }
        self.quests.restore_states(env.payload.quests.clone());
        self.schedules
            .restore_active(env.payload.active_schedules.clone());
        if let Ok(rv) = self.worker_shared.read_view.lock() {
            self.local_mutation_seq = self.local_mutation_seq.max(rv.0);
            self.cached_cast_view = Arc::clone(&rv.1);
        }
        self.last_1hz_sim_time_sec = None;
        Ok(env)
    }

    pub fn cosave_recovered_from_backup(&self) -> bool {
        self.last_cosave_backup_used
    }

    pub fn last_selftest_summary(&self) -> Option<&LiveBootSelfTestSummary> {
        self.last_selftest_summary.as_ref()
    }

    pub fn last_addresslib_mismatch(&self) -> Option<&str> {
        self.last_addresslib_mismatch.as_deref()
    }

    pub fn record_boot_selftest_report(&mut self, report: &BootSelfTestReport) {
        self.last_selftest_summary = Some(report.to_ipc_summary());
        let mismatch = report
            .checks
            .iter()
            .find(|c| c.name == "addresslib_pe_match" && !c.passed)
            .map(|c| c.detail.clone());
        self.last_addresslib_mismatch = mismatch.clone();
        if let Some(detail) = mismatch {
            self.push_toast_warning("AddressLib Mismatch", detail);
        }
    }

    #[cfg(feature = "menu")]
    pub fn push_toast(
        &mut self,
        severity: ToastSeverity,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> u64 {
        self.toasts
            .push_dedup(severity, title, body, backlot_menu::DEFAULT_TOAST_TTL_SEC)
    }

    /// Surface a core hot-reload or rollback notification toast to the in-game overlay.
    pub fn notify_core_reload(&mut self, title: &str, body: &str, is_error: bool) {
        if is_error {
            self.push_toast_error(title, body);
        } else {
            self.push_toast_success(title, body);
        }
    }

    #[cfg(feature = "menu")]
    fn push_toast_warning(&mut self, title: impl Into<String>, body: impl Into<String>) {
        let _ = self.push_toast(ToastSeverity::Warning, title, body);
    }

    #[cfg(not(feature = "menu"))]
    fn push_toast_warning(&mut self, _title: &str, _body: impl Into<String>) {
        let _ = _body;
    }

    #[cfg(feature = "menu")]
    fn push_toast_success(&mut self, title: impl Into<String>, body: impl Into<String>) {
        let _ = self.push_toast(ToastSeverity::Success, title, body);
    }

    #[cfg(not(feature = "menu"))]
    fn push_toast_success(&mut self, _title: &str, _body: impl Into<String>) {
        let _ = _body;
    }

    #[cfg(feature = "menu")]
    fn push_toast_info(&mut self, title: impl Into<String>, body: impl Into<String>) {
        let _ = self.push_toast(ToastSeverity::Info, title, body);
    }

    #[cfg(not(feature = "menu"))]
    fn push_toast_info(&mut self, _title: &str, _body: impl Into<String>) {
        let _ = _body;
    }

    #[cfg(feature = "menu")]
    fn push_toast_error(&mut self, title: impl Into<String>, body: impl Into<String>) {
        let _ = self.push_toast(ToastSeverity::Error, title, body);
    }

    #[cfg(not(feature = "menu"))]
    fn push_toast_error(&mut self, _title: &str, _body: impl Into<String>) {
        let _ = _body;
    }

    pub fn save_nudges(&self, path: &Path) -> std::io::Result<()> {
        self.nudges.save_atomic(path)
    }

    pub fn load_nudges(&mut self, path: &Path) -> std::io::Result<()> {
        self.nudges = AlignmentNudgeStore::load_or_default(path)?;
        Ok(())
    }

    /// Atomically persist `self.crash_ring.to_json_pretty()` via a `.tmp` sibling, sync, and rename.
    pub fn flush_crash_ring_to_file(&self, path: &Path) -> std::io::Result<()> {
        let json = self.crash_ring.to_json_pretty();
        backlot_bridge::write_file_atomic(path, json.as_bytes())
    }

    fn flush_pending_and_scratch_commands(&mut self, tick: TickId) {
        self.stamped_scratch.clear();
        for command in self.pending_init_cmds.drain(..) {
            self.stamped_scratch.push(StampedCommand {
                issued_tick: tick,
                command,
            });
        }
        for command in self.cmd_scratch.drain(..) {
            self.stamped_scratch.push(StampedCommand {
                issued_tick: tick,
                command,
            });
        }
        self.execute_stamped_commands(tick, false);
        self.cmd_scratch.clear();
        self.stamped_scratch.clear();
    }

    /// Attach a rotating structured logger so boot, pack, plugin, and Lua diagnostics persist
    /// automatically to `logs/backlot.log`.
    pub fn set_logger(&mut self, logger: Arc<StructuredFileLogger>) {
        self.logger = Some(logger);
    }

    fn log_msg(&self, level: &str, target: &str, msg: &str) {
        if let Some(logger) = &self.logger {
            let _ = logger.log(level, target, msg);
        }
    }

    /// What the bridge can really do right now. Computed by the bridge from its own state on
    /// every call (see [`Capability`]); nothing here is cached.
    pub fn live_capabilities(&self) -> CapabilitySet {
        self.bridge.capabilities().live
    }

    /// Every op the backend has refused or failed so far in this session.
    pub fn reported_ops(&self) -> OpReport {
        self.reported_ops
    }

    /// How many op-report lines have been logged: one per distinct op and outcome, however
    /// many ticks the op was asked for.
    pub fn op_report_lines_logged(&self) -> u32 {
        self.op_report_lines_logged
    }

    /// Reports each op the backend refused or failed the first time it happens in a session.
    ///
    /// Called every tick with the bridge's report. The usual case, nothing new, is a pair of
    /// integer operations: no allocation, no lock, no log line.
    fn note_op_report(&mut self, report: OpReport) {
        let fresh = report.minus(self.reported_ops);
        if fresh.is_empty() {
            return;
        }
        self.reported_ops.merge(fresh);
        self.log_fresh_op_report(fresh);
    }

    /// Cold path of [`Self::note_op_report`]: runs at most twice per [`BridgeOp`] per session.
    #[cold]
    fn log_fresh_op_report(&mut self, fresh: OpReport) {
        for op in fresh.unsupported_ops() {
            self.op_report_lines_logged = self.op_report_lines_logged.saturating_add(1);
            let reason = match op {
                BridgeOp::PreviewAppearanceLocked => Some("Preview or shared-origin scene preserves this actor's clothing."),
                BridgeOp::OutfitCaptureUnavailable => Some("Scene wardrobe change blocked because exact outfit recovery is unavailable."),
                _ => None,
            };
            if let Some(reason) = reason {
                self.log_msg("WARN", "bridge", reason);
                continue;
            }
            warn!(
                op = op.name(),
                capability = op.capability().name(),
                "op is not supported by the live backend"
            );
            self.log_msg(
                "WARN",
                "bridge",
                &format!(
                    "'{}' is not supported by the live backend right now and had no effect \
                     (capability '{}'). Reported once per session.",
                    op.name(),
                    op.capability().name()
                ),
            );
        }
        for op in fresh.failed_ops() {
            self.op_report_lines_logged = self.op_report_lines_logged.saturating_add(1);
            if op == BridgeOp::OutfitRestore {
                self.log_msg("WARN", "bridge", "Outfit restore failed. The original actor or exact component readback could not be verified.");
                continue;
            }
            warn!(op = op.name(), "op failed in the live backend");
            self.log_msg(
                "WARN",
                "bridge",
                &format!(
                    "'{}' is supported but did not take effect (target not resolved, or the \
                     game refused the call). Reported once per session.",
                    op.name()
                ),
            );
        }
    }

    fn log_quarantined_packs(&self, packs: &[QuarantinedPack]) {
        for q in packs {
            let mut summary = String::new();
            for (idx, issue) in q.issues.iter().take(4).enumerate() {
                if idx > 0 {
                    summary.push_str("; ");
                }
                summary.push_str(&format!("[{}] {}", issue.code, issue.message));
            }
            if q.issues.len() > 4 {
                summary.push_str(&format!("; (+{} more)", q.issues.len() - 4));
            }
            self.log_msg(
                "WARN",
                "pack_loader",
                &format!(
                    "quarantined pack `{}` ({}): {}",
                    q.pack_id.as_deref().unwrap_or("<unknown>"),
                    q.path.display(),
                    summary
                ),
            );
        }
    }

    /// Drain pending Lua `host.log` messages and hook/circuit-breaker diagnostics into the logger.
    pub fn flush_plugin_diagnostics(&mut self) {
        let diags = self.hooks.drain_diagnostics();
        for d in diags {
            self.log_msg(
                d.level,
                &format!("hook:{}", d.plugin_id),
                &format!("[tick={}] {}", d.tick, d.message),
            );
        }
        let mut logs = Vec::new();
        for set in &self.loaded_plugins {
            logs.extend(set.drain_lua_logs());
        }
        for entry in logs {
            self.log_msg(
                entry.level,
                &format!("plugin:{}", entry.plugin_name),
                &entry.message,
            );
        }
    }

    /// Collect all plugin load failures recorded during plugin directory loading.
    pub fn plugin_load_failures(&self) -> Vec<&backlot_sdk::PluginLoadFailure> {
        self.loaded_plugins
            .iter()
            .flat_map(|s| s.failures.iter())
            .collect()
    }

    /// Collect all hotkey registration conflicts detected during plugin loading.
    pub fn hotkey_conflicts(&self) -> Vec<&backlot_sdk::HotkeyConflict> {
        self.loaded_plugins
            .iter()
            .flat_map(|s| s.hotkey_conflicts.iter())
            .collect()
    }

    /// Load `.lua` and native C-ABI plugins from `dir`, wiring hooks, retaining loaded
    /// native libraries and Lua sandboxes for the lifetime of the host, and merging
    /// declarative UI and menu entries.
    pub fn load_plugins_from_dir(&mut self, dir: &Path) -> std::io::Result<&LoadedPluginSet> {
        self.load_plugins_from_dir_with_filter(dir, &PluginLoadFilter::default())
    }

    /// Filtered variant of [`Self::load_plugins_from_dir`] used for Safe Mode, mod bisection,
    /// and Lua-only hot-reloading.
    pub fn load_plugins_from_dir_with_filter(
        &mut self,
        dir: &Path,
        filter: &PluginLoadFilter,
    ) -> std::io::Result<&LoadedPluginSet> {
        #[cfg(feature = "menu")]
        let set = backlot_sdk::load_plugins_from_dir_filtered(
            dir,
            &mut self.hooks,
            &mut self.menu_host,
            &self.user_overrides.plugin_config,
            Arc::clone(&self.address_table),
            Arc::clone(&self.rpc),
            self.mod_storage_root.as_deref(),
            filter,
        )?;
        #[cfg(not(feature = "menu"))]
        let set = {
            let mut scratch_menu = backlot_sdk::MenuHost::new();
            backlot_sdk::load_plugins_from_dir_filtered(
                dir,
                &mut self.hooks,
                &mut scratch_menu,
                &self.user_overrides.plugin_config,
                Arc::clone(&self.address_table),
                Arc::clone(&self.rpc),
                self.mod_storage_root.as_deref(),
                filter,
            )?
        };
        Ok(self.finalize_loaded_plugin_set(set))
    }

    fn finalize_loaded_plugin_set(&mut self, set: LoadedPluginSet) -> &LoadedPluginSet {
        for entry in &set.load_logs {
            self.log_msg(
                entry.level,
                &format!("plugin:{}", entry.plugin_name),
                &entry.message,
            );
        }
        for fail in &set.failures {
            self.log_msg(
                "ERROR",
                "plugin_loader",
                &format!(
                    "failed to load {:?} plugin `{}`: {}",
                    fail.kind,
                    fail.path.display(),
                    fail.error
                ),
            );
        }
        if !set.failures.is_empty() {
            self.push_toast_error(
                "Plugin Load Error",
                format!("{} plugin(s) failed to load; inspect logs.", set.failures.len()),
            );
        }
        for c in &set.hotkey_conflicts {
            self.log_msg(
                "WARN",
                "hotkeys",
                &format!(
                    "hotkey conflict (vk=0x{:02X} mods=0x{:02X}): kept action=0x{:x} (owner={}), skipped action=0x{:x} (owner={})",
                    c.chord.vk_code,
                    c.chord.modifiers,
                    c.existing_action,
                    c.existing_owner,
                    c.requested_action,
                    c.requested_owner,
                ),
            );
        }
        if !set.hotkey_conflicts.is_empty() {
            self.push_toast_warning(
                "Hotkey Conflict",
                format!(
                    "{} keybind conflict(s) detected; check Keybinds tab.",
                    set.hotkey_conflicts.len()
                ),
            );
        }
        self.ui_registry.merge_from(set.ui.clone());
        set.drain_lua_console_into(&mut self.dev_console);
        for reg in set.hotkeys.all() {
            let _ = self.hotkeys.register(reg.clone());
        }
        self.loaded_plugins.push(set);
        self.hook_query_cold_dirty = true;
        self.crash_ring
            .push(self.last_tick, "plugins_loaded", "backlot-sdk");
        self.loaded_plugins
            .last()
            .expect("loaded_plugins cannot be empty after push")
    }

    /// Hot-reload only `.lua` plugins from `plugins_dir` (preserving loaded native DLLs intact)
    /// with RAII cleanup of prior Lua owners and fault-isolated error logging.
    pub fn reload_lua_plugins_from_dir(
        &mut self,
        plugins_dir: &Path,
    ) -> std::io::Result<LuaHotReloadReport> {
        let mut unloaded_owners = Vec::new();
        for set in &mut self.loaded_plugins {
            unloaded_owners.extend(set.drain_lua_plugins_for_unload(&mut self.hooks));
        }
        self.release_plugin_owners(&unloaded_owners);
        self.loaded_plugins
            .retain(|set| !set.loaded.is_empty() || !set.native_plugins.is_empty());

        if plugins_dir.is_dir() {
            let _ = self.bclip_library.load_loose_clips_dir(&plugins_dir.join("clips"));
            if let Ok(entries) = std::fs::read_dir(plugins_dir) {
                for entry in entries.filter_map(Result::ok) {
                    let p = entry.path();
                    if p.is_dir() && p.file_name().and_then(|n| n.to_str()) != Some("clips") {
                        let _ = self.bclip_library.load_loose_clips_dir(&p.join("clips"));
                    }
                }
            }
        }

        if !plugins_dir.exists() {
            return Ok(LuaHotReloadReport::default());
        }
        let filter = PluginLoadFilter {
            include_lua: true,
            include_native: false,
            skip_ids: self.user_overrides.disabled_plugins.clone(),
        };
        let set = self.load_plugins_from_dir_with_filter(plugins_dir, &filter)?;
        let report = LuaHotReloadReport {
            reloaded_count: set.loaded.len(),
            failure_count: set.failures.len(),
        };
        self.log_msg(
            if report.failure_count > 0 { "WARN" } else { "INFO" },
            "hot_reload",
            &format!(
                "reloaded {} Lua plugin(s) ({} failure(s))",
                report.reloaded_count, report.failure_count
            ),
        );
        Ok(report)
    }

    #[cfg(not(feature = "menu"))]
    fn preserves_appearance(&self, actor: EntityHandle) -> bool {
        self.runner.preserves_appearance(actor)
    }

    fn allow_garment_write(&mut self, actor: EntityHandle) -> bool {
        if !self.preserves_appearance(actor) {
            return true;
        }
        self.note_op_report(OpReport::unsupported(BridgeOp::PreviewAppearanceLocked));
        false
    }

    fn execute_stamped_commands(&mut self, tick: TickId, notify: bool) {
        // Commands may predate a preview started on this same tick.
        let mut batch = std::mem::take(&mut self.stamped_scratch);
        batch.retain(|stamped| match stamped.command {
            SceneCommand::SetGarmentState { actor, .. }
            | SceneCommand::SwapVariation { actor, .. }
            | SceneCommand::ApplyGarmentAction { actor, .. } => self.allow_garment_write(actor),
            _ => true,
        });
        let dropped = self.bridge.execute_commands(tick, &batch);
        let report = self.bridge.take_op_report();
        self.note_op_report(report);
        // The bridge reports refusals per operation, not per actor. Never publish
        // a speculative cache entry or hook if this batch cannot confirm the write.
        let uncertain = dropped != 0 || [
            BridgeOp::GarmentState, BridgeOp::GarmentCategoryAction,
            BridgeOp::GarmentUncategorizedSlot, BridgeOp::GarmentExpressionSquash,
            BridgeOp::GarmentSubMeshMask, BridgeOp::OutfitCaptureUnavailable,
            BridgeOp::OutfitRestore,
        ].into_iter().any(|op| report.is_failed(op) || report.is_unsupported(op));
        if !uncertain {
            // Keep hook work bounded even for a plugin that floods the command queue.
            let mut remaining = 32;
            for (index, stamped) in batch.iter().enumerate() {
                let SceneCommand::SetGarmentState { actor, slot, state, .. } = stamped.command else {
                    continue;
                };
                let previous = self.garment_states.insert((actor, slot), state);
                if notify && remaining > 0 && previous != Some(state)
                    && !BridgeOp::is_garment_action_record(&batch, index)
                {
                    remaining -= 1;
                    let event = HookEvent::new(
                        HookKind::OnGarmentStateChanged, tick, 0,
                        pack_opaque_handle(actor.raw, actor.gen),
                        (u64::from(slot) << 8) | u64::from(state),
                    );
                    // This tick's commands have run. Use the hot query view and the
                    // terminal hook depth so a callback cannot feed back into itself.
                    let _ = self.dispatch_hook_into_depth(&event, false, 4, true, 0.0);
                }
            }
        }
        self.stamped_scratch = batch;
    }

    fn resolve_garment_variant(&self, actor: EntityHandle, slot_u8: u8, state_u8: u8) -> (i32, i32, f32) {
        let (Some(slot), Some(state)) = (GarmentSlot::from_u8(slot_u8), GarmentState::from_u8(state_u8))
        else {
            return (-1, -1, 0.0);
        };
        let model_hash = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == actor)
            .map(|a| a.archetype_hash)
            .filter(|&h| h != 0);
        self.manifests
            .current()
            .garments
            .lookup_any_for_slot(model_hash, slot, state)
            .map(|v| (v.drawable_id, v.texture_id, v.thickness_mm))
            .unwrap_or((-1, -1, 0.0))
    }

    pub fn set_address_lib_and_crossmap(
        &mut self,
        image_base: u64,
        addr_lib: Option<&AddressLib>,
        crossmap: Option<&NativeCrossmap>,
    ) {
        let table = Arc::new(AddressLookupTable {
            image_base,
            rvas: addr_lib.map(|l| l.entries().clone()).unwrap_or_default(),
            native_crossmap: crossmap.map(|c| c.entries().clone()).unwrap_or_default(),
        });
        self.address_table = Arc::clone(&table);
        for set in &self.loaded_plugins {
            set.set_address_table(Arc::clone(&table));
        }
    }

    pub fn dispatch_key_press(&mut self, chord: KeyChord, tick: TickId) -> usize {
        let actions = self.hotkeys.dispatch_key_press(chord);
        let count = actions.len();
        for action_id_hash in actions {
            let ev = HookEvent::new(HookKind::OnHotkey, tick, 0, 0, action_id_hash);
            let _ = self.dispatch_hook_into(&ev, false);
        }
        count
    }

    #[cfg(feature = "menu")]
    pub fn save_menu_settings(&self, path: &Path) -> std::io::Result<()> {
        save_menu_settings_atomic(path, &self.menu_host, &self.hotkeys)
    }

    #[cfg(feature = "menu")]
    pub fn load_menu_settings(&mut self, path: &Path) -> std::io::Result<usize> {
        let snap = load_menu_settings(path)?;
        let count = self.menu_host.apply_item_values(&snap.item_values);
        self.hotkeys.apply_user_overrides(&snap.hotkey_overrides);
        self.hook_query_cold_dirty = true;
        Ok(count)
    }

    fn build_ipc_profiler_entries(&self) -> Vec<LivePluginProfileEntry> {
        let mut entries: Vec<LivePluginProfileEntry> = self
            .hooks
            .profiler_snapshot()
            .into_iter()
            .map(|p| LivePluginProfileEntry {
                avg_us: p.avg_us(),
                ema_us: p.ema_us(),
                max_us: p.max_us(),
                plugin_id: p.plugin_id,
                plugin_id_hash: p.plugin_id_hash,
                call_count: p.call_count,
                error_count: p.error_count,
                disabled_hooks: p.disabled_hooks,
                last_error: p.last_error,
            })
            .collect();
        for (kind, suffix) in [
            (HookKind::OnTickSim, "on_tick_sim"),
            (HookKind::OnFrame, "on_frame"),
            (HookKind::OnGarmentStateChanged, "on_garment_state_changed"),
            (HookKind::OnApproachFailed, "on_approach_failed"),
        ] {
            for h in self.hooks.hook_profiler_snapshot_for_kind(kind) {
                entries.push(LivePluginProfileEntry {
                    avg_us: h.avg_us(),
                    ema_us: h.ema_us(),
                    max_us: h.max_us(),
                    plugin_id: format!("{}::{suffix}", h.plugin_id),
                    plugin_id_hash: h.plugin_id_hash,
                    call_count: h.call_count,
                    error_count: h.error_count,
                    disabled_hooks: u32::from(h.disabled),
                    last_error: h.last_error,
                });
            }
        }
        entries.sort_by(|a, b| {
            b.ema_us
                .total_cmp(&a.ema_us)
                .then_with(|| a.plugin_id.cmp(&b.plugin_id))
        });
        entries
    }

    pub fn sync_ipc_profiler(&self, ipc_state: &Mutex<LiveIpcState>) {
        let entries = self.build_ipc_profiler_entries();
        if let Ok(mut guard) = ipc_state.lock() {
            guard.profiler = entries;
        }
    }

    pub fn set_perf_hud_visible(&mut self, visible: bool) {
        self.perf_hud_visible = visible;
    }

    pub fn is_perf_hud_visible(&self) -> bool {
        self.perf_hud_visible
    }

    pub fn toggle_perf_hud(&mut self) -> bool {
        self.perf_hud_visible = !self.perf_hud_visible;
        self.perf_hud_visible
    }

    pub fn set_safe_mode(&mut self, active: bool, reason: Option<String>) {
        self.safe_mode_active = active;
        self.safe_mode_reason = reason;
    }

    pub fn is_safe_mode_active(&self) -> bool {
        self.safe_mode_active
    }

    pub fn perf_summary(&self) -> LivePerfSummary {
        let queue = backlot_native::global_overlay_queue();
        self.perf_tracker.to_live_summary(
            queue.present_count(),
            queue.gpu_draws_completed(),
            self.last_overlay_command_count,
            queue.viewport_size(),
            self.safe_mode_active,
        )
    }

    pub fn streaming_snapshot(&self) -> LiveStreamingSnapshot {
        let resident: BTreeSet<u64> = self
            .main_snapshot
            .loaded_anim_dicts
            .iter()
            .copied()
            .collect();
        let raw_entries = self.manifests.ledger.entries_snapshot();
        let tracked_dict_count = raw_entries.len();
        let dicts = raw_entries
            .into_iter()
            .take(64)
            .map(|(dict, refcount, pinned)| LiveStreamDictEntry {
                dict_hash_hex: format!("0x{dict:016x}"),
                refcount,
                active_scene_pinned: pinned,
                resident_in_snapshot: resident.contains(&dict),
            })
            .collect();
        LiveStreamingSnapshot {
            tick: self.last_tick,
            tracked_dict_count,
            resident_dict_count: self.main_snapshot.loaded_anim_dicts.len(),
            loaded_bclip_count: self.bclip_library.len(),
            vfs_mount_count: self.vfs_snapshot.len(),
            vfs_patched_doc_count: self
                .vfs_snapshot
                .entries
                .values()
                .filter(|e| e.owner_pack == "backlot.vfs.patched")
                .count(),
            pool_bump_count: self.pool_plan.capacities.len(),
            quarantined_pack_ids: self
                .quarantined_packs
                .iter()
                .take(32)
                .map(|q| {
                    q.pack_id
                        .clone()
                        .unwrap_or_else(|| q.path.display().to_string())
                })
                .collect(),
            dicts,
        }
    }

    pub fn sync_ipc_perf(&self, ipc_state: &Mutex<LiveIpcState>) {
        let summary = self.perf_summary();
        if let Ok(mut guard) = ipc_state.lock() {
            guard.perf_summary = summary;
        }
    }

    fn build_ipc_recent_logs(&self) -> Option<(Vec<LiveLogEntry>, u64)> {
        let logger = self.logger.as_ref()?;
        let (entries, latest) = logger.recent_entries(0, None, 128);
        let mapped: Vec<LiveLogEntry> = entries
            .into_iter()
            .map(|e| LiveLogEntry {
                seq: e.seq,
                ts_ms: e.ts_ms,
                level: e.level,
                target: e.target,
                msg: e.msg,
            })
            .collect();
        Some((mapped, latest))
    }

    pub fn sync_ipc_logs(&self, ipc_state: &Mutex<LiveIpcState>) {
        let Some((mapped, latest)) = self.build_ipc_recent_logs() else {
            return;
        };
        if let Ok(mut guard) = ipc_state.lock() {
            guard.recent_logs = mapped;
            guard.latest_log_seq = latest;
        }
    }

    pub fn sync_ipc_streaming(&self, ipc_state: &Mutex<LiveIpcState>) {
        let snap = self.streaming_snapshot();
        if let Ok(mut guard) = ipc_state.lock() {
            guard.streaming_stats = snap;
        }
    }

    #[cfg(feature = "menu")]
    pub fn sync_creator_overlay_timeline(&mut self) {
        self.ui_ctrl.creator.timeline.paused = self.runner.is_paused();
        self.ui_ctrl.creator.timeline.playback_rate = self.runner.playback_rate();
        if let Some((sid, node_id, norm_phase)) = self.creator_timeline() {
            self.ui_ctrl.creator.timeline.active_scene_id = Some(sid);
            self.ui_ctrl.creator.timeline.active_node_id = node_id;
            self.ui_ctrl.creator.timeline.normalized_phase = norm_phase;
        } else {
            self.ui_ctrl.creator.timeline.active_scene_id = None;
            self.ui_ctrl.creator.timeline.active_node_id.clear();
            self.ui_ctrl.creator.timeline.normalized_phase = 0.0;
        }
    }

    #[cfg(feature = "menu")]
    fn calibration_target_actor_identity(&self) -> (AnatomyIdentityKey, SkeletonMetrics) {
        let actor = self
            .main_snapshot
            .lock_on_target
            .and_then(|t| self.main_snapshot.actors.iter().find(|a| a.handle == t))
            .or_else(|| {
                self.main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == self.main_snapshot.player_handle)
            })
            .or_else(|| self.main_snapshot.actors.first());
        match actor {
            Some(a) => (actor_anatomy_key(a), a.skeleton),
            None => (AnatomyIdentityKey::default(), SkeletonMetrics::preset_average()),
        }
    }

    #[cfg(feature = "menu")]
    fn calibration_base_directional(
        &mut self,
        key: AnatomyIdentityKey,
        skel: SkeletonMetrics,
    ) -> DirectionalBodyMetricsMm {
        if let Some((cached_key, dir)) = self.body_cal_base {
            if cached_key == key {
                return dir;
            }
        }
        let resolved = self
            .runner
            .body_profiles()
            .resolve_readonly(key, skel, &[]);
        let dir = resolved.directional_mm;
        self.body_cal_base = Some((key, dir));
        dir
    }

    #[cfg(feature = "menu")]
    fn build_calibrated_body_profile_spec(
        &mut self,
        is_author_export: bool,
    ) -> (AnatomyIdentityKey, BodyProfileSpec) {
        let (key, skel) = self.calibration_target_actor_identity();
        let base_dir = self.calibration_base_directional(key, skel);
        let deltas = self.body_cal_deltas;
        let add_u16 = |base: u16, delta: i16, lo: u16, hi: u16| -> u16 {
            (i32::from(base) + i32::from(delta)).clamp(i32::from(lo), i32::from(hi)) as u16
        };
        let metrics_mm = BodyMetricsMmSpec {
            chest_anterior_mm: Some(add_u16(base_dir.chest_anterior_mm, deltas[0], 25, 450)),
            chest_posterior_mm: Some(add_u16(base_dir.chest_posterior_mm, deltas[1], 25, 350)),
            chest_width_mm: Some(base_dir.chest_width_mm),
            belly_anterior_mm: Some(add_u16(base_dir.belly_anterior_mm, deltas[2], 25, 500)),
            belly_posterior_mm: Some(base_dir.belly_posterior_mm),
            waist_width_mm: Some(base_dir.waist_width_mm),
            pelvis_anterior_mm: Some(add_u16(base_dir.pelvis_anterior_mm, deltas[3], 25, 400)),
            pelvis_posterior_mm: Some(base_dir.pelvis_posterior_mm),
            hip_width_mm: Some(add_u16(base_dir.hip_width_mm, deltas[4], 120, 750)),
            shoulder_width_mm: Some(base_dir.shoulder_width_mm),
            arm_radius_mm: Some(add_u16(base_dir.arm_radius_mm, deltas[5], 18, 160)),
            thigh_radius_mm: Some(add_u16(base_dir.thigh_radius_mm, deltas[5], 28, 220)),
            ..BodyMetricsMmSpec::default()
        };

        let mut matcher = BodyProfileMatch::default();
        if key.ped_model_hash != 0 {
            matcher.ped_model_hashes.push(key.ped_model_hash);
        }
        if key.base_body_upper_hash != 0 {
            matcher.base_body_upper_hashes.push(key.base_body_upper_hash);
        }
        if key.base_body_lower_hash != 0 {
            matcher.base_body_lower_hashes.push(key.base_body_lower_hash);
        }
        if key.skeleton_sig_hash != 0 {
            matcher.skeleton_sig_hashes.push(key.skeleton_sig_hash);
        }
        if matcher.ped_model_hashes.is_empty()
            && matcher.base_body_upper_hashes.is_empty()
            && matcher.base_body_lower_hashes.is_empty()
            && matcher.skeleton_sig_hashes.is_empty()
        {
            matcher.ped_model_hashes.push(key.ped_model_hash);
        }

        let mut sockets = BTreeMap::new();
        let sock_name = self.ui_ctrl.creator.selected_socket_name.trim().to_string();
        let sock_nudge = self.ui_ctrl.creator.socket_offset_nudge_mm;
        if !sock_name.is_empty() && sock_nudge != [0, 0, 0] {
            let mut sock = self
                .manifests
                .current()
                .resolve_socket("", &sock_name)
                .cloned()
                .unwrap_or_else(|| SocketSpec {
                    parent_bone: "SKEL_Spine3".to_string(),
                    proxy_part: Some("chest".to_string()),
                    ..SocketSpec::default()
                });
            sock.offset_local[0] += f32::from(sock_nudge[0]) / 1000.0;
            sock.offset_local[1] += f32::from(sock_nudge[1]) / 1000.0;
            sock.offset_local[2] += f32::from(sock_nudge[2]) / 1000.0;
            sockets.insert(sock_name, sock);
        }

        let slug = key.file_slug();
        let body = if is_author_export {
            BodyProfileMeta {
                id: format!("author.{slug}"),
                name: format!("Author Body Profile ({slug})"),
                version: "1.0.0".to_string(),
                description: Some(format!(
                    "Drop-in body_profile.toml exported via Backlot [F9] Live Body Calibrator ({})",
                    encode_anatomy_key_tag(key)
                )),
            }
        } else {
            BodyProfileMeta {
                id: format!("user.{slug}"),
                name: format!("User Calibration ({slug})"),
                version: "1.0.0".to_string(),
                description: Some(format!(
                    "User Tier-1 calibration saved via Backlot [F9] ({})",
                    encode_anatomy_key_tag(key)
                )),
            }
        };

        let spec = BodyProfileSpec {
            schema_version: 1,
            body,
            matcher,
            metrics_mm,
            weight_morph: Default::default(),
            aux_bones: BTreeMap::new(),
            sockets,
            custom_landmarks: BTreeMap::new(),
            soft_tissue_profiles: BTreeMap::new(),
            spring_bones: Vec::new(),
            sdf_overrides: BTreeMap::new(),
            garment_refit: Default::default(),
            body_swap: None,
            material_feedback: None,
        };
        (key, spec)
    }

    #[cfg(feature = "menu")]
    fn sync_creator_body_cal_deltas(&mut self) {
        for (idx, region) in BodyCalibrationRegion::ALL.iter().enumerate() {
            self.ui_ctrl
                .creator
                .set_body_region_delta_mm(*region, self.body_cal_deltas[idx]);
        }
    }

    #[cfg(feature = "menu")]
    fn resolve_user_dir_for_calibration(&self) -> std::path::PathBuf {
        if let Some(paths) = &self.last_backlot_paths {
            paths.user_dir.clone()
        } else {
            BacklotPaths::resolve(".", None).user_dir
        }
    }

    #[cfg(feature = "menu")]
    pub fn process_creator_overlay_actions(&mut self) -> usize {
        let actions = self.ui_ctrl.creator.drain_actions();

        // Preserve direct field edits on `ui_ctrl.creator` when no corresponding action is queued.
        let has_adjust_action = actions
            .iter()
            .any(|a| matches!(a, CreatorOverlayAction::AdjustBodyRegionMm { .. }));
        if !has_adjust_action {
            for (idx, region) in BodyCalibrationRegion::ALL.iter().enumerate() {
                self.body_cal_deltas[idx] = self.ui_ctrl.creator.body_region_delta_mm(*region);
            }
        }

        let mut handled = 0usize;
        let mut live_body_dirty = false;

        for action in actions {
            handled += 1;
            if !self.allow_creator_playback(&action) {
                self.sync_creator_overlay_timeline();
                self.push_toast_warning("Playback locked", "Another scene is running");
                continue;
            }
            match action {
                CreatorOverlayAction::TogglePause => {
                    let next = !self.runner.is_paused();
                    self.runner.set_paused(next);
                    self.push_toast_info(
                        "Creator Overlay",
                        if next { "Scene playback PAUSED" } else { "Scene playback PLAYING" },
                    );
                }
                CreatorOverlayAction::StepFrame => {
                    self.runner.request_step_frame();
                    self.push_toast_info("Creator Overlay", "Stepped 1 scene frame");
                }
                CreatorOverlayAction::SetPlaybackRate(rate) => {
                    self.runner.set_playback_rate(rate);
                }
                CreatorOverlayAction::SetPhaseWarp(code) => {
                    let profile = PhaseWarpProfile::from_u8(code).unwrap_or_default();
                    if let Some(sid) = self.preview_instance() {
                        let _ = self.runner.set_scene_phase_warp(sid, profile);
                    } else {
                        self.runner.set_scene_phase_warp_all(profile);
                    }
                }
                CreatorOverlayAction::JumpToNode { scene_id, node_id } => {
                    let _ = self.runner.jump_to_node(
                        scene_id,
                        &node_id,
                        &self.main_snapshot,
                        self.cached_cast_view.as_ref(),
                        Some(&self.nudges),
                        Some(&self.bclip_library),
                        &mut self.pending_init_cmds,
                    );
                }
                CreatorOverlayAction::CycleGarmentState { slot, state } => {
                    let target = self.main_snapshot.player_handle;
                    if target.is_valid() && self.allow_garment_write(target) {
                        let (drawable, texture, thickness_mm) =
                            self.resolve_garment_variant(target, slot, state);
                        self.pending_init_cmds.push(SceneCommand::SetGarmentState {
                            actor: target,
                            slot,
                            state,
                            drawable,
                            texture,
                            thickness_mm,
                        });
                    }
                }
                CreatorOverlayAction::ToggleFirstPersonStabilizer(on) => {
                    self.set_first_person_stabilizer(on);
                    self.push_toast_info(
                        "1P Head Stabilizer",
                        if on { "Enabled" } else { "Disabled" },
                    );
                }
                CreatorOverlayAction::HotReloadPacks => {
                    if let Some(paths) = self.last_backlot_paths.clone() {
                        let res = self.load_from_paths(&paths, self.last_tick);
                        if res.is_ok() {
                            self.sync_builtin_system_tabs();
                            self.push_toast_success(
                                "Hot Reload",
                                format!(
                                    "Reloaded {} pack(s), {} plugin(s)",
                                    self.loaded_pack_count(),
                                    self.loaded_plugin_count()
                                ),
                            );
                        } else if let Err(err) = res {
                            self.push_toast_warning("Hot Reload Failed", err);
                        }
                    }
                }
                CreatorOverlayAction::SaveNudges => {
                    if let Some(paths) = &self.last_backlot_paths {
                        let _ = self.save_nudges(&paths.user_dir.join("nudges.json"));
                        self.push_toast_success("Creator Overlay", "Saved alignment nudges");
                    }
                }
                CreatorOverlayAction::ToggleBodyProxyWireframe => {
                    // Single source of truth: `CreatorOverlayState::activate_selected/adjust_horizontal`
                    // already flipped `show_body_proxy` before pushing this action; if a caller pushed
                    // the action directly without pre-flipping, flip `show_body_proxy` once here.
                    if self.ui_ctrl.creator.show_body_proxy == self.body_proxy_wireframe_on {
                        self.ui_ctrl.creator.show_body_proxy =
                            !self.ui_ctrl.creator.show_body_proxy;
                    }
                    self.body_proxy_wireframe_on = self.ui_ctrl.creator.show_body_proxy;
                    self.push_toast_info(
                        "Body Proxy Wireframe",
                        if self.body_proxy_wireframe_on { "ON" } else { "OFF" },
                    );
                }
                CreatorOverlayAction::ToggleCorridorDebugWireframe => {
                    if self.ui_ctrl.creator.show_corridor_debug == self.corridor_debug_wireframe_on {
                        self.ui_ctrl.creator.show_corridor_debug =
                            !self.ui_ctrl.creator.show_corridor_debug;
                    }
                    self.corridor_debug_wireframe_on = self.ui_ctrl.creator.show_corridor_debug;
                    self.push_toast_info(
                        "Corridor & Ground Debug",
                        if self.corridor_debug_wireframe_on {
                            "ON"
                        } else {
                            "OFF"
                        },
                    );
                }
                CreatorOverlayAction::AdjustBodyRegionMm { region, delta_mm } => {
                    let idx = match region {
                        BodyCalibrationRegion::ChestAnterior => 0,
                        BodyCalibrationRegion::ChestPosterior => 1,
                        BodyCalibrationRegion::BellyAnterior => 2,
                        BodyCalibrationRegion::PelvisAnterior => 3,
                        BodyCalibrationRegion::HipWidth => 4,
                        BodyCalibrationRegion::LimbRadius => 5,
                    };
                    let (lo, hi) = region.clamp_bounds_mm();
                    self.body_cal_deltas[idx] =
                        self.body_cal_deltas[idx].saturating_add(delta_mm).clamp(lo, hi);
                    // Auto-enable 3D Body Proxy wireframe so slider tweaks immediately show live
                    // green/amber/cyan torso ellipsoids and limb capsules growing/shrinking on Arthur.
                    self.ui_ctrl.creator.show_body_proxy = true;
                    self.body_proxy_wireframe_on = true;
                    live_body_dirty = true;
                }
                CreatorOverlayAction::ResetBodyCalibration => {
                    let key = self.calibration_target_actor_identity().0;
                    self.saved_user_body_profiles.remove(&key);
                    let user_dir = self.resolve_user_dir_for_calibration();
                    let saved_file = user_dir
                        .join("body_profiles")
                        .join(format!("{}.toml", key.file_slug()));
                    if saved_file.is_file() {
                        let _ = std::fs::remove_file(&saved_file);
                    }
                    self.body_cal_deltas = [0; 6];
                    self.body_cal_base = None;
                    self.ui_ctrl.creator.reset_body_calibration();
                    self.rebuild_runner_body_profiles();
                    live_body_dirty = false;
                    self.push_toast_info("Body Calibrator", "Reset body calibration to baseline");
                }
                CreatorOverlayAction::SaveUserBodyCalibration => {
                    self.sync_creator_body_cal_deltas();
                    let (key, spec) = self.build_calibrated_body_profile_spec(false);
                    let slug = key.file_slug();
                    let user_dir = self.resolve_user_dir_for_calibration();
                    let dest_path = user_dir
                        .join("body_profiles")
                        .join(format!("{slug}.toml"));
                    match serialize_body_profile_toml_safe(&spec)
                        .and_then(|toml_txt| {
                            parse_body_profile_toml(&toml_txt)
                                .map_err(|e| format!("body_profile validation error: {e}"))?;
                            write_file_atomic(&dest_path, toml_txt.as_bytes())
                                .map_err(|e| format!("failed to write {}: {e}", dest_path.display()))
                        }) {
                        Ok(()) => {
                            self.saved_user_body_profiles.insert(key, spec.clone());
                            self.runner
                                .body_profiles_mut()
                                .register_user_calibration(key, spec);
                            self.last_saved_user_body_profile_path = Some(dest_path.clone());
                            self.body_cal_base = None;
                            self.body_cal_deltas = [0; 6];
                            self.ui_ctrl.creator.reset_body_calibration();
                            live_body_dirty = false;
                            self.push_toast_success(
                                "User Body Calibration Saved",
                                dest_path.display().to_string(),
                            );
                        }
                        Err(err) => {
                            self.push_toast_warning("Body Calibration Save Failed", err);
                        }
                    }
                }
                CreatorOverlayAction::ExportAuthorBodyProfile => {
                    self.sync_creator_body_cal_deltas();
                    let (key, spec) = self.build_calibrated_body_profile_spec(true);
                    let slug = key.file_slug();
                    let user_dir = self.resolve_user_dir_for_calibration();
                    let dest_path = user_dir
                        .join("exports")
                        .join(format!("body_profile_{slug}.toml"));
                    match serialize_body_profile_toml_safe(&spec)
                        .and_then(|toml_txt| {
                            parse_body_profile_toml(&toml_txt)
                                .map_err(|e| format!("exported body_profile lint error: {e}"))?;
                            write_file_atomic(&dest_path, toml_txt.as_bytes())
                                .map_err(|e| format!("failed to write {}: {e}", dest_path.display()))
                        }) {
                        Ok(()) => {
                            self.last_exported_body_profile_path = Some(dest_path.clone());
                            self.push_toast_success(
                                "Exported Author body_profile.toml",
                                dest_path.display().to_string(),
                            );
                        }
                        Err(err) => {
                            self.push_toast_warning("Body Profile Export Failed", err);
                        }
                    }
                }
            }
        }

        self.body_proxy_wireframe_on = self.ui_ctrl.creator.show_body_proxy;
        self.corridor_debug_wireframe_on = self.ui_ctrl.creator.show_corridor_debug;

        if live_body_dirty {
            self.sync_creator_body_cal_deltas();
            let (key, live_spec) = self.build_calibrated_body_profile_spec(false);
            self.runner
                .body_profiles_mut()
                .register_user_calibration(key, live_spec);
        }

        let dy_mm = self.ui_ctrl.creator.sliders.nudge_dy_mm;
        let dz_mm = self.ui_ctrl.creator.sliders.nudge_dz_mm;
        if (dy_mm - self.last_nudge_dy_mm).abs() > 1e-4
            || (dz_mm - self.last_nudge_dz_mm).abs() > 1e-4
        {
            self.last_nudge_dy_mm = dy_mm;
            self.last_nudge_dz_mm = dz_mm;
            let key = self.resolve_nudge_key("");
            let mut nudge = self.nudges.get(key);
            nudge.dy_m = dy_mm / 1000.0;
            nudge.dz_m = dz_mm / 1000.0;
            self.nudges.set(key, nudge);
            handled += 1;
        }

        let spring_scale = self.ui_ctrl.creator.sliders.spring_freq_scale;
        if (spring_scale - self.last_spring_scale).abs() > 1e-4 {
            self.last_spring_scale = spring_scale;
            self.runner
                .active_scene_ids(&mut self.active_scene_ids_scratch);
            for idx in 0..self.active_scene_ids_scratch.len() {
                let sid = self.active_scene_ids_scratch[idx];
                let _ = self.runner.set_spring_bone_scale(sid, spring_scale);
            }
            handled += 1;
        }

        handled
    }

    /// Resolve a Studio IPC `scene_id` (canonical `<pack>:<scene>` or short `<scene>`) to a
    /// [`NudgeKey`] using the matching active scene's actor pair if running, falling back to the
    /// primary actor pair in the current world snapshot (or `(0, 0)` when no actors are present).
    pub fn resolve_nudge_key(&self, scene_id: &str) -> NudgeKey {
        let snap = self.manifests.current();
        let direct_hash = hash_canonical_str(scene_id);
        let scene_hash = if snap.scenes.contains_key(&direct_hash) {
            direct_hash
        } else {
            snap.scenes
                .iter()
                .find_map(|(&h, spec)| (spec.id == scene_id).then_some(h))
                .unwrap_or(direct_hash)
        };

        let actor_skel = |handle: EntityHandle| -> Option<u64> {
            self.main_snapshot
                .actors
                .iter()
                .find(|a| a.handle == handle)
                .map(|a| a.skeleton.hash)
        };

        // 1. Prefer an active scene matching `scene_hash`.
        let mut active_ids = Vec::new();
        self.runner.active_scene_ids(&mut active_ids);
        for sid in active_ids {
            let Some(info) = self.runner.active_scene_info(sid) else {
                continue;
            };
            if info.scene_hash != scene_hash {
                continue;
            }
            let mut ordered_handles: Vec<EntityHandle> = Vec::with_capacity(2);
            let mut ordered_skels: Vec<u64> = Vec::with_capacity(2);
            {
                let mut push_handle = |h: EntityHandle| {
                    if ordered_skels.len() < 2 && !ordered_handles.contains(&h) {
                        if let Some(sk) = actor_skel(h) {
                            ordered_handles.push(h);
                            ordered_skels.push(sk);
                        }
                    }
                };

                if let Some(spec) = snap.scenes.get(&scene_hash) {
                    for role in &spec.roles {
                        if let Some(&h) = info.role_bindings.get(&role.slot) {
                            push_handle(h);
                        }
                    }
                }
                for slot in ["initiator", "target"] {
                    if let Some(&h) = info.role_bindings.get(slot) {
                        push_handle(h);
                    }
                }
                for &h in info.role_bindings.values() {
                    push_handle(h);
                }
            }
            if !ordered_skels.is_empty() {
                return NudgeKey {
                    scene_hash,
                    skel_a: ordered_skels[0],
                    skel_b: ordered_skels.get(1).copied().unwrap_or(0),
                };
            }
        }

        // 2. Fall back to the primary actor pair in the current world snapshot.
        let (skel_a, skel_b) = if self.main_snapshot.actors.len() >= 2 {
            let primary = self
                .main_snapshot
                .actors
                .iter()
                .find(|a| a.handle == self.main_snapshot.player_handle)
                .unwrap_or(&self.main_snapshot.actors[0]);
            let secondary = self
                .main_snapshot
                .lock_on_target
                .and_then(|target| {
                    self.main_snapshot
                        .actors
                        .iter()
                        .find(|a| a.handle == target && a.handle != primary.handle)
                })
                .or_else(|| {
                    self.main_snapshot
                        .actors
                        .iter()
                        .find(|a| a.handle != primary.handle)
                })
                .unwrap_or(&self.main_snapshot.actors[1]);
            (primary.skeleton.hash, secondary.skeleton.hash)
        } else if let Some(only) = self.main_snapshot.actors.first() {
            (only.skeleton.hash, 0)
        } else {
            (0, 0)
        };

        NudgeKey {
            scene_hash,
            skel_a,
            skel_b,
        }
    }

    fn apply_ipc_nudges_batch(&mut self, pending: BTreeMap<String, (f32, f32)>) -> usize {
        let count = pending.len();
        for (scene_id, (dy_mm, dz_mm)) in pending {
            let key = self.resolve_nudge_key(&scene_id);
            let mut nudge = self.nudges.get(key);
            nudge.dy_m = dy_mm / 1000.0;
            nudge.dz_m = dz_mm / 1000.0;
            self.nudges.set(key, nudge);
        }
        if count > 0 {
            self.crash_ring
                .push(self.last_tick, "ipc_nudges_applied", "backlot-asi");
        }
        count
    }

    /// Drain all pending alignment nudges queued over Studio IPC into `self.nudges`.
    /// Returns the number of nudge updates applied.
    pub fn sync_ipc_nudges(&mut self, ipc_state: &Mutex<LiveIpcState>) -> usize {
        let pending = match ipc_state.lock() {
            Ok(mut guard) => std::mem::take(&mut guard.nudges),
            Err(poisoned) => std::mem::take(&mut poisoned.into_inner().nudges),
        };
        self.apply_ipc_nudges_batch(pending)
    }

    /// Build a live Studio world summary from the most recently captured `WorldSnapshot`.
    pub fn live_world_summary(&self) -> LiveWorldSummary {
        let actors = self
            .main_snapshot
            .actors
            .iter()
            .map(|actor| LiveActorSummary {
                handle_raw: actor.handle.raw,
                handle_gen: actor.handle.gen,
                pos: actor.root.position,
                bone_count: actor.bone_slice.1,
                in_combat: actor.flags.contains(ActorStateFlags::IN_COMBAT),
            })
            .collect();
        LiveWorldSummary {
            tick: self.main_snapshot.tick,
            sim_time_sec: self.main_snapshot.sim_time_sec,
            actors,
            loaded_dict_count: self.main_snapshot.loaded_anim_dicts.len(),
            player_handle_raw: self.main_snapshot.player_handle.raw,
            focused_handle_raw: self
                .main_snapshot
                .lock_on_target
                .map(|h| h.raw)
                .unwrap_or(0),
            camera_pos: self.main_snapshot.listener_transform.map(|t| t.position),
            camera_fov_deg: self.main_snapshot.camera_fov_deg,
            backend_mode: self.bridge.backend_mode_label().to_string(),
        }
    }

    /// Publish the latest `LiveWorldSummary` and native trace ring into `LiveIpcState`.
    pub fn sync_ipc_snapshot(&self, ipc_state: &Mutex<LiveIpcState>) {
        let summary = self.live_world_summary();
        let traces = self.bridge.recent_native_traces(128);
        if let Ok(mut guard) = ipc_state.lock() {
            guard.snapshot = summary;
            guard.native_traces = traces;
        }
    }

    fn build_ipc_telemetry_payload(&mut self) -> LiveTelemetryPayload {
        self.runner
            .active_scene_ids(&mut self.active_scene_ids_scratch);
        let mut corridors = Vec::new();
        for &sid in &self.active_scene_ids_scratch {
            for (corridor_id, tel) in self.runner.all_corridor_telemetry(sid) {
                corridors.push(LiveCorridorTelemetryEntry {
                    scene_id: sid,
                    corridor_id,
                    depth_m: tel.depth_m,
                    normalized_depth: tel.normalized_depth,
                    radial_offset_m: tel.radial_offset_m,
                    radial_strain: tel.radial_strain,
                    axial_velocity_mps: tel.axial_velocity_mps,
                    entry_contact: tel.entry_contact,
                });
            }
        }

        let mut leases = Vec::new();
        let mut layer_traces = Vec::new();
        for actor in &self.main_snapshot.actors {
            for lease in self.leases.leases_for(actor.handle) {
                leases.push(LiveLeaseEntry {
                    scene_id: lease.owner_id,
                    actor_raw: actor.handle.raw,
                    actor_gen: actor.handle.gen,
                    role: format!("{:?}", lease.scope),
                    lease_state: "Active".into(),
                    current_node: String::new(),
                });
            }
            if let Some(tr) = self.layer_runner.trace_for_actor(actor.handle) {
                for c in &tr.candidates {
                    layer_traces.push(LiveLayerTraceEntry {
                        actor_raw: actor.handle.raw,
                        actor_gen: actor.handle.gen,
                        pack_id: c.pack_id.clone(),
                        layer_id: c.layer_id.clone(),
                        slot: format!("{:?}", c.slot),
                        priority: c.priority,
                        matched: c.matched,
                        selected: c.selected,
                        reason: c.condition_trace.detail.clone(),
                    });
                }
            }
        }

        LiveTelemetryPayload {
            tick: self.main_snapshot.tick,
            sim_time_sec: self.main_snapshot.sim_time_sec,
            corridors,
            leases,
            layer_traces,
        }
    }

    /// Publish live corridor, lease, and conditional-layer telemetry into `LiveIpcState.telemetry`.
    pub fn sync_ipc_telemetry(&mut self, ipc_state: &Mutex<LiveIpcState>) {
        let payload = self.build_ipc_telemetry_payload();
        if let Ok(mut guard) = ipc_state.lock() {
            guard.telemetry = payload;
        }
    }

    fn apply_ipc_devtools_batch(
        &mut self,
        batch: DrainedIpcDevtools,
        paths: &BacklotPaths,
    ) -> usize {
        if batch.is_empty() {
            return 0;
        }
        let mut applied = 0usize;
        if batch.hot_reload {
            self.runner.active_scene_ids(&mut self.active_scene_ids_scratch);
            let active_sids: Vec<_> = self.active_scene_ids_scratch.clone();
            for sid in active_sids {
                let _ = self.abort_scene(sid);
            }
            if self.load_from_paths(paths, self.last_tick).is_ok() {
                #[cfg(feature = "menu")]
                self.sync_builtin_system_tabs();
                self.push_toast_success(
                    "IPC Hot Reload",
                    format!(
                        "Reloaded {} pack(s), {} plugin(s)",
                        self.loaded_pack_count(),
                        self.loaded_plugin_count()
                    ),
                );
                applied += 1;
            }
        }
        for (name_or_hash, args, tx) in batch.native_calls {
            let result = self.bridge.invoke_live_native(&name_or_hash, &args);
            let _ = tx.send(result);
            applied += 1;
        }
        for (actor_raw, set_write_enabled, tx) in batch.skeleton_inspects {
            let result = self
                .bridge
                .inspect_live_skeleton(actor_raw, set_write_enabled);
            let _ = tx.send(result);
            applied += 1;
        }
        for (actor_raw, prop_models, tx) in batch.rig_calibrations {
            let result = self.bridge.export_rig_calibration(actor_raw, &prop_models);
            let _ = tx.send(result);
            applied += 1;
        }
        for (actor_handle, bmesh_path, hide_vanilla, cutaway_mode, tx) in batch.custom_bodies {
            let resp =
                self.apply_custom_body_request(actor_handle, bmesh_path, hide_vanilla, cutaway_mode);
            let _ = tx.send(resp);
            applied += 1;
        }
        for (scene_id, actor_handles, tx) in batch.scene_starts {
            let resp = self.apply_start_scene_ipc(&scene_id, &actor_handles);
            let _ = tx.send(resp);
            applied += 1;
        }
        for (scene_id, tx) in batch.scene_stops {
            let resp = self.apply_stop_scene_ipc(scene_id);
            let _ = tx.send(resp);
            applied += 1;
        }
        for (scene_id, actor_handle, bone_name, target_world, stiffness_scale, release, tx) in
            batch.direct_touch_grabs
        {
            let resp = self.apply_direct_touch_grab_ipc(
                scene_id,
                actor_handle,
                &bone_name,
                target_world,
                stiffness_scale,
                release,
            );
            let _ = tx.send(resp);
            applied += 1;
        }
        for (scene_id, actor_handle, bone_name, impulse_ns, tx) in batch.direct_touch_impulses {
            let resp = self.apply_direct_touch_impulse_ipc(
                scene_id,
                actor_handle,
                &bone_name,
                impulse_ns,
            );
            let _ = tx.send(resp);
            applied += 1;
        }
        for (
            scene_id,
            tether_id,
            actor_handle,
            bone_name,
            anchor_world,
            max_length_m,
            compliance,
            remove,
            tx,
        ) in batch.xpbd_tethers
        {
            let resp = self.apply_xpbd_tether_ipc(
                scene_id,
                tether_id,
                actor_handle,
                &bone_name,
                anchor_world,
                max_length_m,
                compliance,
                remove,
            );
            let _ = tx.send(resp);
            applied += 1;
        }
        for req in batch.pose_composers {
            let resp = self.apply_pose_composer_ipc(&req);
            let _ = req.reply.send(resp);
            applied += 1;
        }
        for (actor_raw, bones, additive, clear, tx) in batch.pre_expr_test_poses {
            let resp = self.apply_pre_expr_test_pose_ipc(actor_raw, &bones, additive, clear);
            let _ = tx.send(resp);
            applied += 1;
        }
        for (action, preset, outfit_preset, distance_m, tx) in batch.test_actors {
            let resp = self.apply_test_actor_ipc(
                &action,
                preset.as_deref(),
                outfit_preset,
                distance_m,
            );
            let _ = tx.send(resp);
            applied += 1;
        }
        for (anchor_pos, anchor_heading_deg, tx) in batch.bench_stage_resets {
            let resp = self.apply_reset_bench_stage_ipc(anchor_pos, anchor_heading_deg);
            let _ = tx.send(resp);
            applied += 1;
        }
        for vk in batch.injected_keys {
            let _ = backlot_native::global_overlay_queue()
                .push_key(backlot_native::OverlayKeyEvent::key(vk, true, false));
            let _ = backlot_native::global_overlay_queue()
                .push_key(backlot_native::OverlayKeyEvent::key(vk, false, true));
            applied += 1;
        }
        for (scene_id, node_id, match_mode) in batch.jumps {
            if match_mode != 0 {
                let mode = EntryMatchMode::from_u8(match_mode).unwrap_or_default();
                let _ = self.runner.jump_to_node_with_match(
                    scene_id,
                    &node_id,
                    mode,
                    Some(&self.bclip_library),
                    &self.main_snapshot,
                );
            } else {
                let _ = self.runner.jump_to_node(
                    scene_id,
                    &node_id,
                    &self.main_snapshot,
                    self.cached_cast_view.as_ref(),
                    Some(&self.nudges),
                    Some(&self.bclip_library),
                    &mut self.pending_init_cmds,
                );
            }
            applied += 1;
        }
        for (actor_raw, slot, state) in batch.garments {
            let actor = self
                .main_snapshot
                .actors
                .iter()
                .find(|a| {
                    u64::from(a.handle.raw) == actor_raw
                        || pack_opaque_handle(a.handle.raw, a.handle.gen) == actor_raw
                })
                .map(|a| a.handle)
                .unwrap_or(EntityHandle {
                    raw: actor_raw as u32,
                    gen: 0,
                });
            if !self.allow_garment_write(actor) {
                continue;
            }
            let (drawable, texture, thickness_mm) =
                self.resolve_garment_variant(actor, slot, state);
            self.pending_init_cmds.push(SceneCommand::SetGarmentState {
                actor,
                slot,
                state,
                drawable,
                texture,
                thickness_mm,
            });
            applied += 1;
        }
        applied
    }

    /// Drain pending DevTools IPC actions (`JumpToNode`, `HotReloadPacks`, `SetGarmentState`).
    pub fn process_ipc_devtools_actions(
        &mut self,
        ipc_state: &Mutex<LiveIpcState>,
        paths: &BacklotPaths,
    ) -> usize {
        let batch = match ipc_state.lock() {
            Ok(mut guard) => DrainedIpcDevtools::take_from(&mut guard),
            Err(poisoned) => DrainedIpcDevtools::take_from(&mut poisoned.into_inner()),
        };
        self.apply_ipc_devtools_batch(batch, paths)
    }

    fn apply_ipc_dumps_batch(
        &mut self,
        pending: Vec<DumpKind>,
        logs_dir: &Path,
    ) -> Vec<(DumpKind, std::io::Result<std::path::PathBuf>)> {
        if pending.is_empty() {
            return Vec::new();
        }

        let _ = std::fs::create_dir_all(logs_dir);

        // Deduplicate repeated dump kinds queued within the same tick while preserving order.
        let mut unique = Vec::with_capacity(pending.len());
        for kind in pending {
            if !unique.contains(&kind) {
                unique.push(kind);
            }
        }

        let mut results = Vec::with_capacity(unique.len());
        for kind in unique {
            let out_path = logs_dir.join(dump_filename(kind));
            let res = match kind {
                DumpKind::Natives => {
                    let dump = self.build_native_table_dump();
                    write_native_table_dump(&out_path, &dump)
                }
                DumpKind::Skeleton => {
                    let dump = self.build_skeleton_rig_dump();
                    write_skeleton_rig_dump(&out_path, &dump)
                }
                DumpKind::AnimDicts => {
                    let dump = self.build_anim_dict_dump();
                    write_anim_dict_dump(&out_path, &dump)
                }
                DumpKind::Anchors => {
                    let chains: Vec<&str> = if self.target_profile.engine_gen == "rage8" {
                        RDR2_TESTBED_SIGNATURE_CHAINS.iter().map(|c| c.symbol).collect()
                    } else {
                        RAGE9_SIGNATURE_CHAINS.iter().map(|c| c.symbol).collect()
                    };
                    let domains: Vec<&str> = backlot_scan::DiscoveryDomain::ALL
                        .iter()
                        .map(|d| d.as_str())
                        .collect();
                    let payload = serde_json::json!({
                        "schema_version": 1,
                        "game_id": self.target_profile.game_id,
                        "engine_gen": self.target_profile.engine_gen,
                        "image_base": self.address_table.image_base,
                        "domains": domains,
                        "signature_chains": chains,
                        "resolved_rva_count": self.address_table.rvas.len(),
                    });
                    write_json_dump(&out_path, &payload)
                }
                DumpKind::Databinding => {
                    let payload = serde_json::json!({
                        "schema_version": 1,
                        "tick": self.last_tick,
                        "databinding_entries": self.sniffer_log.databinding_entries,
                        "uiapp_transitions": self.sniffer_log.uiapp_transitions,
                    });
                    write_json_dump(&out_path, &payload)
                }
                DumpKind::Events => {
                    let payload = serde_json::json!({
                        "schema_version": 1,
                        "tick": self.last_tick,
                        "stats": self.event_pipeline.stats(),
                        "rule_count": self.event_pipeline.rule_count(),
                        "events": self.sniffer_log.event_entries,
                    });
                    write_json_dump(&out_path, &payload)
                }
            };
            if res.is_ok() {
                self.crash_ring
                    .push(self.last_tick, "ipc_dump_written", "backlot-asi");
            }
            results.push((kind, res.map(|()| out_path)));
        }
        results
    }

    /// Drain pending Studio `TriggerDump` requests from `LiveIpcState.dump_requests` and write
    /// structured JSON diagnostics atomically into `logs_dir`.
    pub fn process_ipc_dumps(
        &mut self,
        ipc_state: &Mutex<LiveIpcState>,
        logs_dir: &Path,
    ) -> Vec<(DumpKind, std::io::Result<std::path::PathBuf>)> {
        let pending = match ipc_state.lock() {
            Ok(mut guard) => std::mem::take(&mut guard.dump_requests),
            Err(poisoned) => std::mem::take(&mut poisoned.into_inner().dump_requests),
        };
        self.apply_ipc_dumps_batch(pending, logs_dir)
    }

    fn build_native_table_dump(&self) -> NativeTableDump {
        let mut natives = Vec::new();
        if !self.address_table.native_crossmap.is_empty() {
            for (&canonical_hash, &current_hash) in &self.address_table.native_crossmap {
                let handler_rva = self
                    .address_table
                    .rvas
                    .get(&current_hash)
                    .copied()
                    .or_else(|| self.address_table.rvas.get(&canonical_hash).copied())
                    .unwrap_or(0);
                natives.push(NativeDumpEntry {
                    hash: current_hash,
                    handler_rva,
                    name: Some(format!("0x{canonical_hash:016x}")),
                });
            }
        } else {
            for (&id, &rva) in &self.address_table.rvas {
                natives.push(NativeDumpEntry {
                    hash: id,
                    handler_rva: rva,
                    name: None,
                });
            }
        }
        NativeTableDump {
            schema_version: 1,
            game_build: format!(
                "{}:{}",
                self.target_profile.game_id, self.target_profile.engine_gen
            ),
            natives,
        }
    }

    fn build_skeleton_rig_dump(&self) -> SkeletonRigDump {
        let primary_actor = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle)
            .or_else(|| self.main_snapshot.actors.first());

        let (rig_name, bone_ids): (String, Vec<u16>) = if let Some(actor) = primary_actor {
            let live_bones = self.main_snapshot.bones_for(actor);
            if !live_bones.is_empty() {
                (
                    format!("actor_{}_skel_{:016x}", actor.handle.raw, actor.skeleton.hash),
                    live_bones.iter().map(|&(id, _)| id).collect(),
                )
            } else {
                (
                    format!("actor_{}_skel_{:016x}", actor.handle.raw, actor.skeleton.hash),
                    RAGE9_BIPED_V1_BONES.iter().map(|&(_, id)| id).collect(),
                )
            }
        } else {
            (
                "rage9_biped_v1".into(),
                RAGE9_BIPED_V1_BONES.iter().map(|&(_, id)| id).collect(),
            )
        };

        let mut parent_by_bone: BTreeMap<u16, i16> = BTreeMap::new();
        for (idx, &bone_id) in bone_ids.iter().enumerate() {
            for &child in canonical_bone_children(bone_id) {
                parent_by_bone.insert(child, idx as i16);
            }
        }

        let bones = bone_ids
            .into_iter()
            .enumerate()
            .map(|(idx, bone_id)| SkeletonBoneDump {
                bone_id,
                index: idx as u16,
                parent_index: parent_by_bone.get(&bone_id).copied().unwrap_or(-1),
                name: bone_id_to_name(bone_id)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("bone_{bone_id}")),
            })
            .collect();

        SkeletonRigDump {
            schema_version: 1,
            rig_name,
            bones,
        }
    }

    fn build_anim_dict_dump(&self) -> AnimDictTableDump {
        let mut dict_clips: BTreeMap<u64, (String, std::collections::BTreeSet<String>)> =
            BTreeMap::new();
        let snap = self.manifests.current();

        for spec in snap.scenes.values() {
            for node in &spec.nodes {
                for clip in &node.clips {
                    if !clip.anim_dict.is_empty() {
                        let hash = joaat(&clip.anim_dict) as u64;
                        let entry = dict_clips
                            .entry(hash)
                            .or_insert_with(|| (clip.anim_dict.clone(), Default::default()));
                        if !clip.anim_clip.is_empty() {
                            entry.1.insert(clip.anim_clip.clone());
                        }
                    }
                }
            }
        }
        for ov_list in snap.overrides.values() {
            for ov in ov_list {
                for clip in &ov.clip_replacements {
                    if !clip.anim_dict.is_empty() {
                        let hash = joaat(&clip.anim_dict) as u64;
                        let entry = dict_clips
                            .entry(hash)
                            .or_insert_with(|| (clip.anim_dict.clone(), Default::default()));
                        if !clip.anim_clip.is_empty() {
                            entry.1.insert(clip.anim_clip.clone());
                        }
                    }
                }
            }
        }
        for (_, layer) in &snap.anim_layers {
            if !layer.anim_dict.is_empty() {
                let hash = joaat(&layer.anim_dict) as u64;
                let entry = dict_clips
                    .entry(hash)
                    .or_insert_with(|| (layer.anim_dict.clone(), Default::default()));
                if !layer.anim_clip.is_empty() {
                    entry.1.insert(layer.anim_clip.clone());
                }
            }
        }
        for &dict_hash in &self.main_snapshot.loaded_anim_dicts {
            dict_clips
                .entry(dict_hash)
                .or_insert_with(|| (format!("0x{dict_hash:08x}"), Default::default()));
        }

        let dicts = dict_clips
            .into_iter()
            .map(|(dict_hash, (dict_name, clips))| AnimDictDumpEntry {
                dict_hash,
                dict_name,
                clip_count: clips.len() as u32,
            })
            .collect();

        AnimDictTableDump {
            schema_version: 1,
            dicts,
        }
    }

    fn load_loose_clips_from_paths(&mut self, paths: &BacklotPaths) {
        let _ = self
            .bclip_library
            .load_loose_clips_dir(&paths.backlot_root.join("clips"));
        let _ = self
            .bclip_library
            .load_loose_clips_dir(&paths.plugins_dir.join("clips"));
        if let Ok(entries) = std::fs::read_dir(&paths.plugins_dir) {
            for entry in entries.filter_map(Result::ok) {
                let p = entry.path();
                if p.is_dir() && p.file_name().and_then(|n| n.to_str()) != Some("clips") {
                    let _ = self.bclip_library.load_loose_clips_dir(&p.join("clips"));
                }
            }
        }
    }

    /// Load `UserOverrides`, quarantined packs (applying overrides), and plugins from
    /// canonical `BacklotPaths`.
    pub fn load_from_paths(&mut self, paths: &BacklotPaths, tick: TickId) -> Result<(), String> {
        self.load_from_paths_with_options(paths, tick, &BTreeSet::new(), false)
    }

    /// Filtered variant of [`Self::load_from_paths`] supporting Safe Mode & mod bisection exclusions.
    pub fn load_from_paths_with_options(
        &mut self,
        paths: &BacklotPaths,
        tick: TickId,
        skip_ids: &BTreeSet<String>,
        skip_third_party_mods: bool,
    ) -> Result<(), String> {
        self.last_backlot_paths = Some(paths.clone());
        #[cfg(feature = "menu")]
        self.load_bodies(&paths.user_dir, skip_third_party_mods);
        self.user_overrides = load_user_overrides(&paths.user_overrides_path())
            .map_err(|e| format!("failed to load user overrides: {e}"))?;

        if skip_third_party_mods {
            self.quarantined_packs.clear();
            #[cfg(feature = "menu")]
            self.discovered_pack_ids.clear();
            self.bclip_library.clear();
            self.local_sdf_library = Arc::new(LocalSdfLibrary::new());
            self.runner.set_local_sdf_library(None);
            self.loaded_author_body_profiles.clear();
            self.load_user_body_profiles_from_dir(&paths.user_dir);
            self.rebuild_runner_body_profiles();
            self.rebuild_vfs_from_packs(&[], &BTreeMap::new())
                .map_err(|e| e.to_string())?;
            self.unload_loaded_plugins();
            self.mod_storage_root = Some(paths.user_dir.join("mods"));
            self.log_msg(
                "WARN",
                "safe_mode",
                "Safe Mode active: skipped loading packs and plugins",
            );
            return Ok(());
        }

        self.reload_packs_from_paths_with_skip(paths, skip_ids, tick)?;

        self.unload_loaded_plugins();
        self.mod_storage_root = Some(paths.user_dir.join("mods"));
        if paths.plugins_dir.exists() {
            let mut plugin_skip_ids = skip_ids.clone();
            plugin_skip_ids.extend(self.user_overrides.disabled_plugins.iter().cloned());
            let filter = PluginLoadFilter {
                include_lua: true,
                include_native: true,
                skip_ids: plugin_skip_ids,
            };
            self.load_plugins_from_dir_with_filter(&paths.plugins_dir, &filter)
                .map_err(|e| format!("failed to load plugins: {e}"))?;
        }

        #[cfg(feature = "menu")]
        {
            let menu_settings = paths.user_dir.join("menu_settings.json");
            self.menu_settings_path = Some(menu_settings.clone());
            if menu_settings.is_file() {
                let _ = self.load_menu_settings(&menu_settings);
            }
        }

        Ok(())
    }

    fn reload_packs_from_paths_with_skip(
        &mut self,
        paths: &BacklotPaths,
        skip_ids: &BTreeSet<String>,
        tick: TickId,
    ) -> Result<(), String> {
        let mut merged_overrides = self.user_overrides.clone();
        merged_overrides
            .disabled_packs
            .extend(skip_ids.iter().cloned());

        if paths.packs_dir.exists() {
            let qset = load_packs_quarantined(&paths.packs_dir)
                .map_err(|e| format!("failed to scan packs directory: {}", e.message))?;
            self.quarantined_packs = qset.quarantined;
            self.log_quarantined_packs(&self.quarantined_packs);
            if !self.quarantined_packs.is_empty() {
                self.push_toast_warning(
                    "Pack Quarantined",
                    format!(
                        "{} pack(s) quarantined due to errors; check Mods tab.",
                        self.quarantined_packs.len()
                    ),
                );
            }
            #[cfg(feature = "menu")]
            {
                self.discovered_pack_ids = qset
                    .loaded
                    .packs
                    .iter()
                    .map(|p| p.pack.id.clone())
                    .collect();
            }
            let pack_dirs = Self::pack_dirs_from_manifests(&qset.loaded);
            let filtered = apply_user_overrides(qset.loaded.packs, &merged_overrides);
            self.apply_loaded_packs_with_dirs(&filtered, &pack_dirs, tick)
                .map_err(|e| e.to_string())?;
        } else {
            self.quarantined_packs.clear();
            #[cfg(feature = "menu")]
            self.discovered_pack_ids.clear();
            self.bclip_library.clear();
            self.local_sdf_library = Arc::new(LocalSdfLibrary::new());
            self.runner.set_local_sdf_library(None);
            self.loaded_author_body_profiles.clear();
            self.rebuild_vfs_from_packs(&[], &BTreeMap::new())
                .map_err(|e| e.to_string())?;
        }

        self.load_user_body_profiles_from_dir(&paths.user_dir);
        self.rebuild_runner_body_profiles();
        self.load_loose_clips_from_paths(paths);
        Ok(())
    }

    fn load_user_body_profiles_from_dir(&mut self, user_dir: &Path) {
        let dir = user_dir.join("body_profiles");
        if !dir.is_dir() {
            return;
        }
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut entries: Vec<std::path::PathBuf> = read_dir
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("toml"))
            .collect();
        entries.sort();
        for path in entries {
            match load_body_profile_from_file(&path) {
                Ok(spec) => {
                    let key = parse_anatomy_key_from_spec_and_path(&spec, &path);
                    self.saved_user_body_profiles.insert(key, spec);
                }
                Err(err) => {
                    self.log_msg(
                        "WARN",
                        "body_profile",
                        &format!("skipped user body profile `{}`: {err}", path.display()),
                    );
                }
            }
        }
    }

    fn rebuild_runner_body_profiles(&mut self) {
        let mut reg = BodyProfileRegistry::default();
        for bp in &self.loaded_author_body_profiles {
            reg.register_author_profile(bp.clone());
        }
        for (&key, bp) in &self.saved_user_body_profiles {
            reg.register_user_calibration(key, bp.clone());
        }
        *self.runner.body_profiles_mut() = reg;
    }

    /// Build shared live inspector strings + recent log feed for both the F4 menu tab and F9 overlay.
    #[cfg(feature = "menu")]
    fn live_inspector_telemetry(
        &self,
        max_logs: usize,
    ) -> (String, String, String, String, Vec<(String, String)>, usize) {
        let player_actor = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle);
        let cash_dollars = self.main_snapshot.player_cash_cents as f64 / 100.0;
        let player_line = match player_actor {
            Some(p) => format!(
                "{}:{} model=0x{:08X} pos=({:.1},{:.1},{:.1}) ${:.2} Honor={}",
                p.handle.raw,
                p.handle.gen,
                p.archetype_hash as u32,
                p.root.position[0],
                p.root.position[1],
                p.root.position[2],
                cash_dollars,
                self.main_snapshot.world_reputation,
            ),
            None => format!(
                "None | ${:.2} Honor={}",
                cash_dollars, self.main_snapshot.world_reputation
            ),
        };

        let focus_line = self
            .main_snapshot
            .lock_on_target
            .and_then(|t| self.main_snapshot.actors.iter().find(|a| a.handle == t))
            .map(|npc| {
                let dist_m = player_actor.map_or(0.0, |p| {
                    let dx = npc.root.position[0] - p.root.position[0];
                    let dy = npc.root.position[1] - p.root.position[1];
                    let dz = npc.root.position[2] - p.root.position[2];
                    (dx * dx + dy * dy + dz * dz).sqrt()
                });
                format!(
                    "{}:{} model=0x{:08X} ({:.1},{:.1},{:.1}) dist={:.2}m",
                    npc.handle.raw,
                    npc.handle.gen,
                    npc.archetype_hash as u32,
                    npc.root.position[0],
                    npc.root.position[1],
                    npc.root.position[2],
                    dist_m,
                )
            })
            .unwrap_or_else(|| "None".to_string());

        let direct_n = self.direct_clips.active_clip_refs().len();
        let anim_line = match self.runner.primary_scene_timeline() {
            Some((sid, node_id, phase)) => format!(
                "Playing scene={sid} node={node_id} phase={:.2} | clips={direct_n}",
                phase
            ),
            None if direct_n > 0 => format!("Playing direct clips={direct_n}"),
            None => "Idle (0 active)".to_string(),
        };

        let prof_snap = self.hooks.profiler_snapshot();
        let err_plugins: Vec<_> = prof_snap.iter().filter(|p| p.error_count > 0).collect();
        let error_plugin_count = err_plugins.len();
        let lua_err_line = if err_plugins.is_empty() {
            "None (0 errors)".to_string()
        } else {
            let total_errs: u64 = err_plugins.iter().map(|p| p.error_count).sum();
            let sample = err_plugins
                .iter()
                .find_map(|p| p.last_error.as_deref())
                .unwrap_or("runtime error");
            let short: String = sample.chars().take(120).collect();
            format!("{error_plugin_count} plugin(s), {total_errs} err: {short}")
        };

        let mut logs: Vec<(String, String)> = Vec::new();
        if let Some(logger) = &self.logger {
            let (entries, _) = logger.recent_entries(0, None, max_logs);
            for e in entries.into_iter().rev() {
                logs.push((e.level.clone(), format!("[{}] {}: {}", e.level, e.target, e.msg)));
            }
        }
        if logs.is_empty() {
            for l in self.dev_console.lines().iter().rev().take(max_logs) {
                logs.push((l.level.clone(), format!("[{}] {}", l.level, l.text)));
            }
        }

        (
            player_line,
            focus_line,
            anim_line,
            lua_err_line,
            logs,
            error_plugin_count,
        )
    }

    /// Populate/refresh the built-in Backlot Pause Menu system tabs (`Mods & Packs`,
    /// `Keybinds & Conflicts`, `Health & Diagnostics`, and `Inspector & Logs`) cleanly.
    #[cfg(feature = "menu")]
    pub fn sync_builtin_system_tabs(&mut self) {
        let owner = hash_canonical_str("backlot.system");
        self.menu_host.clear_owner(owner);
        self.builtin_pack_toggle_map.clear();

        let tab_mods = hash_canonical_str("backlot.sys.mods");
        let tab_keys = hash_canonical_str("backlot.sys.keybinds");
        let tab_health = hash_canonical_str("backlot.sys.health");
        let tab_inspector = hash_canonical_str("backlot.sys.inspector");
        for (id_hash, title, priority) in [
            (tab_mods, "Mods & Packs", -100),
            (tab_keys, "Keybinds & Conflicts", -110),
            (tab_health, "Health & Diagnostics", -120),
            (tab_inspector, "Inspector & Logs", -130),
        ] {
            let _ = self.menu_host.register_tab(MenuTab {
                id_hash,
                owner_id: owner,
                title: title.to_string(),
                priority,
            });
        }

        self.register_preview_tab(owner);
        self.register_bodies_tab(owner);
        let mut remaining = backlot_menu::MAX_MENU_ITEMS.saturating_sub(self.menu_host.item_count());
        let mut push_sys_item =
            |menu: &mut backlot_menu::MenuHost, item: MenuItem| -> bool {
                if remaining == 0 {
                    return false;
                }
                if menu.register_item(item).is_ok() {
                    remaining = remaining.saturating_sub(1);
                    true
                } else {
                    false
                }
            };

        // 1) Mods & Packs tab
        let hot_reload_id = hash_canonical_str("backlot.sys.action.hot_reload");
        if push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hot_reload_id,
                tab_id_hash: tab_mods,
                owner_id: owner,
                label: "Hot-Reload Packs & Lua".to_string(),
                value: MenuValue::Action,
                priority: 1000,
            },
        ) {
            self.menu_host.set_item_value_label(
                hot_reload_id,
                format!(
                    "{}p / {}m",
                    self.loaded_pack_count(),
                    self.loaded_plugin_count()
                ),
            );
        }
        let mut pack_prio = 900i32;
        for pid in self.discovered_pack_ids.iter().take(24) {
            let item_id = hash_canonical_str(&format!("backlot.sys.pack.{pid}"));
            let enabled = !self.user_overrides.disabled_packs.contains(pid);
            if push_sys_item(
                &mut self.menu_host,
                MenuItem {
                    id_hash: item_id,
                    tab_id_hash: tab_mods,
                    owner_id: owner,
                    label: format!("Pack: {pid}"),
                    value: MenuValue::Toggle(enabled),
                    priority: pack_prio,
                },
            ) {
                self.builtin_pack_toggle_map.insert(item_id, pid.clone());
            }
            pack_prio -= 1;
        }
        let mut q_prio = 700i32;
        for (idx, q) in self.quarantined_packs.iter().take(12).enumerate() {
            let pid = q.pack_id.as_deref().unwrap_or("<invalid-pack>");
            let _ = push_sys_item(
                &mut self.menu_host,
                MenuItem {
                    id_hash: hash_canonical_str(&format!("backlot.sys.qpack.{idx}.{pid}")),
                    tab_id_hash: tab_mods,
                    owner_id: owner,
                    label: format!("Pack: {pid}"),
                    value: MenuValue::ReadOnly("[QUARANTINED]".to_string()),
                    priority: q_prio,
                },
            );
            q_prio -= 1;
        }
        let prof_snap = self.hooks.profiler_snapshot();
        let mut plug_prio = 500i32;
        for set in &self.loaded_plugins {
            for rec in &set.loaded {
                let disabled = prof_snap
                    .iter()
                    .any(|p| p.plugin_id_hash == rec.plugin_id_hash && p.disabled_hooks > 0);
                let _ = push_sys_item(
                    &mut self.menu_host,
                    MenuItem {
                        id_hash: hash_canonical_str(&format!(
                            "backlot.sys.plugin.{}",
                            rec.plugin_id_hash
                        )),
                        tab_id_hash: tab_mods,
                        owner_id: owner,
                        label: format!("Plugin: {}", rec.name),
                        value: MenuValue::ReadOnly(if disabled {
                            "[DISABLED]".to_string()
                        } else {
                            "[OK]".to_string()
                        }),
                        priority: plug_prio,
                    },
                );
                plug_prio -= 1;
            }
        }

        // 2) Keybinds & Conflicts tab
        let resolve_conflicts_id = hash_canonical_str("backlot.sys.action.resolve_conflicts");
        let conflicts: Vec<backlot_sdk::HotkeyConflict> =
            self.hotkey_conflicts().into_iter().cloned().collect();
        if push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: resolve_conflicts_id,
                tab_id_hash: tab_keys,
                owner_id: owner,
                label: "Auto-Resolve Conflicts".to_string(),
                value: MenuValue::Action,
                priority: 1000,
            },
        ) {
            self.menu_host.set_item_value_label(
                resolve_conflicts_id,
                if conflicts.is_empty() {
                    "Clean".to_string()
                } else {
                    format!("{} conflict(s)", conflicts.len())
                },
            );
        }
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.action.reset_keybinds"),
                tab_id_hash: tab_keys,
                owner_id: owner,
                label: "Reset Keybind Overrides".to_string(),
                value: MenuValue::Action,
                priority: 990,
            },
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.keys.conflict_count"),
                tab_id_hash: tab_keys,
                owner_id: owner,
                label: "Conflicts Detected".to_string(),
                value: MenuValue::ReadOnly(conflicts.len().to_string()),
                priority: 980,
            },
        );
        let mut c_prio = 900i32;
        for (idx, c) in conflicts.iter().take(12).enumerate() {
            let _ = push_sys_item(
                &mut self.menu_host,
                MenuItem {
                    id_hash: hash_canonical_str(&format!("backlot.sys.keys.conflict.{idx}")),
                    tab_id_hash: tab_keys,
                    owner_id: owner,
                    label: format!("Conflict: {} vs {}", c.existing_owner, c.requested_owner),
                    value: MenuValue::ReadOnly(format!(
                        "vk=0x{:02X} m=0x{:X}",
                        c.chord.vk_code, c.chord.modifiers
                    )),
                    priority: c_prio,
                },
            );
            c_prio -= 1;
        }
        let mut b_prio = 700i32;
        for reg in self.hotkeys.all().into_iter().take(16) {
            let is_conflicting = conflicts.iter().any(|c| {
                c.existing_action == reg.action_id_hash
                    || c.requested_action == reg.action_id_hash
                    || (reg.active_chord.is_bound() && c.chord == reg.active_chord)
            });
            let val = if reg.active_chord.is_bound() {
                let base = format!(
                    "vk=0x{:02X} m=0x{:X}",
                    reg.active_chord.vk_code, reg.active_chord.modifiers
                );
                if is_conflicting {
                    format!("{base} [CONFLICT]")
                } else {
                    base
                }
            } else if is_conflicting {
                "[UNBOUND] [CONFLICT]".to_string()
            } else {
                "[UNBOUND]".to_string()
            };
            let _ = push_sys_item(
                &mut self.menu_host,
                MenuItem {
                    id_hash: hash_canonical_str(&format!(
                        "backlot.sys.keys.bind.{}",
                        reg.action_id_hash
                    )),
                    tab_id_hash: tab_keys,
                    owner_id: owner,
                    label: format!("Bind: {}", reg.label),
                    value: MenuValue::ReadOnly(val),
                    priority: b_prio,
                },
            );
            b_prio -= 1;
        }

        // 3) Health & Diagnostics tab
        let safe_next = self
            .last_backlot_paths
            .as_ref()
            .map(|p| load_safe_mode_state(&safe_mode_path(&p.data_root)).forced_enabled)
            .unwrap_or(self.safe_mode_active);
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.action.perf_hud"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Perf HUD [F10]".to_string(),
                value: MenuValue::Toggle(self.perf_hud_visible),
                priority: 1000,
            },
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.camera.auto_unlock"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Unlock Camera During Scenes".to_string(),
                value: MenuValue::Toggle(self.scene_camera_auto_unlock),
                priority: 995,
            },
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.action.safe_mode_next_boot"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Safe Mode (Next Boot)".to_string(),
                value: MenuValue::Toggle(safe_next),
                priority: 990,
            },
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.action.reopen_welcome"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Reopen Welcome Guide".to_string(),
                value: MenuValue::Action,
                priority: 980,
            },
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.action.run_selftest"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Run Boot Self-Test Now".to_string(),
                value: MenuValue::Action,
                priority: 970,
            },
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.health.safe_mode_now"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Safe Mode Active".to_string(),
                value: MenuValue::ReadOnly(if self.safe_mode_active {
                    "YES".to_string()
                } else {
                    "NO".to_string()
                }),
                priority: 950,
            },
        );
        let selftest_text = match &self.last_selftest_summary {
            Some(s) => format!(
                "{}/{} {}",
                s.total_checks.saturating_sub(s.failed_checks),
                s.total_checks,
                if s.passed { "PASS" } else { "FAIL" }
            ),
            None => "Not Run".to_string(),
        };
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.health.selftest"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Boot Self-Test".to_string(),
                value: MenuValue::ReadOnly(selftest_text),
                priority: 940,
            },
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.health.cosave"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Cosave Recovery".to_string(),
                value: MenuValue::ReadOnly(if self.last_cosave_backup_used {
                    "Restored .bak".to_string()
                } else {
                    "Normal".to_string()
                }),
                priority: 930,
            },
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.health.addrlib"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "AddressLib Status".to_string(),
                value: MenuValue::ReadOnly(
                    self.last_addresslib_mismatch
                        .clone()
                        .unwrap_or_else(|| "OK".to_string()),
                ),
                priority: 920,
            },
        );
        let counts_text = format!(
            "{} / {} / {}",
            self.loaded_pack_count(),
            self.loaded_plugin_count(),
            self.quarantined_packs.len()
        );
        let _ = push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: hash_canonical_str("backlot.sys.health.counts"),
                tab_id_hash: tab_health,
                owner_id: owner,
                label: "Packs / Plugins / Quarantined".to_string(),
                value: MenuValue::ReadOnly(counts_text),
                priority: 910,
            },
        );

        // 4) Live Inspector & Log Console tab
        let (player_line, focus_line, anim_line, lua_err_line, recent_logs, error_plugin_count) =
            self.live_inspector_telemetry(8);
        let refresh_id = hash_canonical_str("backlot.sys.action.refresh_inspector");
        if push_sys_item(
            &mut self.menu_host,
            MenuItem {
                id_hash: refresh_id,
                tab_id_hash: tab_inspector,
                owner_id: owner,
                label: "Refresh Inspector & Logs".to_string(),
                value: MenuValue::Action,
                priority: 1000,
            },
        ) {
            self.menu_host.set_item_value_label(
                refresh_id,
                format!("t={} | {} err", self.last_tick, error_plugin_count),
            );
        }
        for (id_key, label, val, priority) in [
            ("backlot.sys.insp.player", "Player", player_line, 950),
            ("backlot.sys.insp.focus", "Focus NPC", focus_line, 940),
            ("backlot.sys.insp.anim", "Scene / Anim", anim_line, 930),
            ("backlot.sys.insp.lua_err", "Lua / Plugin Errors", lua_err_line, 920),
        ] {
            let _ = push_sys_item(
                &mut self.menu_host,
                MenuItem {
                    id_hash: hash_canonical_str(id_key),
                    tab_id_hash: tab_inspector,
                    owner_id: owner,
                    label: label.to_string(),
                    value: MenuValue::ReadOnly(val),
                    priority,
                },
            );
        }
        if recent_logs.is_empty() {
            let _ = push_sys_item(
                &mut self.menu_host,
                MenuItem {
                    id_hash: hash_canonical_str("backlot.sys.insp.log.empty"),
                    tab_id_hash: tab_inspector,
                    owner_id: owner,
                    label: "Log Feed".to_string(),
                    value: MenuValue::ReadOnly("(no log entries yet)".to_string()),
                    priority: 800,
                },
            );
        } else {
            for (idx, (_, line)) in recent_logs.into_iter().enumerate() {
                let _ = push_sys_item(
                    &mut self.menu_host,
                    MenuItem {
                        id_hash: hash_canonical_str(&format!("backlot.sys.insp.log.{idx}")),
                        tab_id_hash: tab_inspector,
                        owner_id: owner,
                        label: format!("Log #{idx}"),
                        value: MenuValue::ReadOnly(line),
                        priority: 800 - (idx as i32),
                    },
                );
            }
        }
        self.ui_ctrl.drawer.clamp_to_host(&self.menu_host);
    }

    #[cfg(feature = "menu")]
    fn handle_builtin_system_action(&mut self, item_id_hash: u64) {
        if self.handle_preview_action(item_id_hash) || self.handle_bodies_action(item_id_hash) {
            self.sync_builtin_system_tabs();
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.action.hot_reload") {
            if let Some(paths) = self.last_backlot_paths.clone() {
                let pack_res =
                    self.reload_packs_from_paths_with_skip(&paths, &BTreeSet::new(), self.last_tick);
                let lua_res = self.reload_lua_plugins_from_dir(&paths.plugins_dir);
                match (pack_res, lua_res) {
                    (Ok(()), Ok(rep)) => {
                        self.push_toast_success(
                            "Hot-Reload Complete",
                            format!(
                                "Loaded {} pack(s), {} Lua plugin(s).",
                                self.loaded_pack_count(),
                                rep.reloaded_count
                            ),
                        );
                    }
                    (Err(e), _) => self.push_toast_error("Hot-Reload Failed", e),
                    (_, Err(e)) => self.push_toast_error("Lua Reload Failed", e.to_string()),
                }
            }
            self.sync_builtin_system_tabs();
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.action.resolve_conflicts") {
            let cleared = self.hotkeys.auto_resolve_conflicts();
            for set in &mut self.loaded_plugins {
                set.hotkey_conflicts.clear();
            }
            if let Some(path) = self.menu_settings_path.clone() {
                let _ = self.save_menu_settings(&path);
            }
            self.push_toast_success(
                "Conflicts Resolved",
                format!("Unbound {cleared} colliding secondary keybind(s)."),
            );
            self.sync_builtin_system_tabs();
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.action.reset_keybinds") {
            self.hotkeys.reset_all_to_defaults();
            for set in &mut self.loaded_plugins {
                set.hotkey_conflicts.clear();
            }
            if let Some(path) = self.menu_settings_path.clone() {
                let _ = self.save_menu_settings(&path);
            }
            self.push_toast_success("Keybinds Reset", "Restored default plugin hotkey chords.");
            self.sync_builtin_system_tabs();
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.action.perf_hud") {
            let on = self
                .menu_host
                .get_toggle(item_id_hash)
                .unwrap_or(!self.perf_hud_visible);
            self.set_perf_hud_visible(on);
            let _ = self.push_toast(
                ToastSeverity::Info,
                "Perf HUD",
                if on { "Overlay enabled." } else { "Overlay hidden." },
            );
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.camera.auto_unlock") {
            let on = self
                .menu_host
                .get_toggle(item_id_hash)
                .unwrap_or(!self.scene_camera_auto_unlock);
            self.set_scene_camera_auto_unlock(on);
            let _ = self.push_toast(
                ToastSeverity::Info,
                "Scene Camera",
                if on {
                    "Auto-unlock camera during animations enabled."
                } else {
                    "Auto-unlock camera during animations disabled."
                },
            );
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.action.safe_mode_next_boot") {
            let enable = self.menu_host.get_toggle(item_id_hash).unwrap_or(true);
            if let Some(paths) = &self.last_backlot_paths {
                let sm_path = safe_mode_path(&paths.data_root);
                let mut st = load_safe_mode_state(&sm_path);
                st.forced_enabled = enable;
                let _ = save_safe_mode_state_atomic(&sm_path, &st);
            }
            self.push_toast_warning(
                "Safe Mode",
                if enable {
                    "Safe Mode armed for next startup."
                } else {
                    "Safe Mode disarmed for next startup."
                },
            );
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.action.reopen_welcome") {
            self.menu_host.welcome_guide_mut().reopen();
            let _ = self.push_toast(
                ToastSeverity::Info,
                "Welcome Guide",
                "Quick-start welcome banner reopened.",
            );
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.action.run_selftest") {
            let ctx = if let Some(paths) = &self.last_backlot_paths {
                let addresslib_path = [
                    paths.backlot_root.join("addresslib.blal"),
                    paths.backlot_root.join("addresslib.json"),
                ]
                .into_iter()
                .find(|p| p.is_file());
                BootSelfTestContext {
                    bridge_name: "RuntimeHost".into(),
                    bridge_tier: "live".into(),
                    bridge_has_basic_caps: true,
                    addresslib_path,
                    expected_pe_timestamp: None,
                    saves_dir: Some(paths.saves_dir.clone()),
                    logs_dir: Some(paths.logs_dir.clone()),
                }
            } else {
                BootSelfTestContext::default()
            };
            let report = run_boot_selftest_with_context(&ctx);
            if let Some(paths) = &self.last_backlot_paths {
                let _ = write_boot_selftest_atomic(
                    &paths.logs_dir.join("boot_selftest.json"),
                    &report,
                );
            }
            self.record_boot_selftest_report(&report);
            let passed_n = report.checks.iter().filter(|c| c.passed).count();
            if report.passed {
                self.push_toast_success(
                    "Boot Self-Test Passed",
                    format!("{passed_n}/{} checks healthy.", report.checks.len()),
                );
            } else {
                self.push_toast_warning(
                    "Boot Self-Test Warnings",
                    format!("{passed_n}/{} checks passed.", report.checks.len()),
                );
            }
            self.sync_builtin_system_tabs();
            return;
        }
        if item_id_hash == hash_canonical_str("backlot.sys.action.refresh_inspector") {
            let _ = self.push_toast(
                ToastSeverity::Info,
                "Inspector Refreshed",
                format!("Tick {} snapshot & recent logs synced.", self.last_tick),
            );
            self.sync_builtin_system_tabs();
            return;
        }
        if let Some(pack_id) = self.builtin_pack_toggle_map.get(&item_id_hash).cloned() {
            let enabled = self.menu_host.get_toggle(item_id_hash).unwrap_or(true);
            let Some(paths) = self.last_backlot_paths.clone() else {
                self.push_toast_error("Pack Toggle Failed", "Pack directory unavailable");
                self.sync_builtin_system_tabs();
                return;
            };
            let previous = self.user_overrides.disabled_packs.clone();
            if enabled {
                self.user_overrides.disabled_packs.remove(&pack_id);
            } else {
                self.user_overrides.disabled_packs.insert(pack_id.clone());
            }
            if let Err(err) = self.reload_packs_from_paths_with_skip(
                &paths,
                &BTreeSet::new(),
                self.last_tick,
            ) {
                self.user_overrides.disabled_packs = previous;
                self.push_toast_error("Pack Toggle Failed", format!("{pack_id}: {err}"));
                self.sync_builtin_system_tabs();
                return;
            }
            if let Err(err) =
                save_user_overrides_atomic(&paths.user_overrides_path(), &self.user_overrides)
            {
                self.push_toast_error(
                    "Pack Setting Not Saved",
                    format!("{pack_id} changed for this session only: {err}"),
                );
                self.sync_builtin_system_tabs();
                return;
            }
            self.push_toast_success(
                "Pack Toggled",
                format!(
                    "{pack_id}: {}",
                    if enabled { "enabled" } else { "disabled" }
                ),
            );
            self.sync_builtin_system_tabs();
        }
    }

    pub fn bclip_library_mut(&mut self) -> &mut BclipLibrary {
        &mut self.bclip_library
    }

    /// Drain dynamic UI, menu, and native hotkey updates produced by retained Lua and native plugins.
    pub fn drain_plugin_ui(&mut self) {
        #[cfg(feature = "menu")]
        let prev_items = self.menu_host.item_count();
        for set in &self.loaded_plugins {
            set.drain_all_ui_into(&mut self.ui_registry);
            set.drain_native_hotkeys_into(&mut self.hotkeys);
            set.drain_rpc_exports_into(&self.rpc);
            set.drain_lua_console_into(&mut self.dev_console);
            #[cfg(feature = "menu")]
            set.drain_all_menu_into(&mut self.menu_host);
        }
        #[cfg(feature = "menu")]
        if let Some(ext) = self.external_menu_asi {
            for (_tab, item, _owner) in ext.drain_actions() {
                let _ = self.menu_host.activate_item(item);
            }
        }
        #[cfg(feature = "menu")]
        if self.menu_host.item_count() != prev_items {
            self.hook_query_cold_dirty = true;
        }
    }

    fn release_plugin_owners(&mut self, owner_hashes: &[u64]) {
        for &pid_hash in owner_hashes {
            self.rpc.clear_owner(pid_hash);
            self.hotkeys.clear_owner(pid_hash);
            self.ui_registry.clear_owner(pid_hash);
            self.dev_console.unregister_owner(pid_hash);
            self.text_prompts.clear_owner(pid_hash);
            #[cfg(feature = "menu")]
            {
                self.menu_host.clear_owner(pid_hash);
                if let Some(ext) = self.external_menu_asi {
                    ext.clear_owner(pid_hash);
                }
            }
            let _ = self
                .leases
                .release_owner(pid_hash, &mut self.pending_init_cmds);
            let _ = self.direct_clips.stop_all_for_owner(
                pid_hash,
                Some(&mut self.manifests.ledger),
                &mut self.pending_init_cmds,
            );
        }
        if !owner_hashes.is_empty() {
            self.hook_query_cold_dirty = true;
        }
    }

    /// Unload all currently loaded plugins with RAII cleanup across hooks, hotkeys,
    /// UI surfaces, menu host, external Menu ASI, and entity leases.
    pub fn unload_loaded_plugins(&mut self) {
        let sets = std::mem::take(&mut self.loaded_plugins);
        for mut set in sets {
            let owners: Vec<u64> = set.loaded.iter().map(|r| r.plugin_id_hash).collect();
            self.release_plugin_owners(&owners);
            set.unload(&mut self.hooks);
        }
        self.hook_query_cold_dirty = true;
    }

    /// Play a standalone `.bclip` or `dict:clip` animation directly on `actor`.
    pub fn play_clip(
        &mut self,
        actor: EntityHandle,
        clip_ref: &str,
        opts: DirectClipOptions,
    ) -> Result<u64, String> {
        self.play_clip_owned(actor, 0, clip_ref, opts)
    }

    /// Owned version of [`RuntimeHost::play_clip`] automatically stopped on plugin unload.
    pub fn play_clip_owned(
        &mut self,
        actor: EntityHandle,
        owner_id: u64,
        clip_ref: &str,
        opts: DirectClipOptions,
    ) -> Result<u64, String> {
        self.play_clip_owned_into(actor, owner_id, clip_ref, opts, false)
    }

    fn play_clip_owned_into(
        &mut self,
        actor: EntityHandle,
        owner_id: u64,
        clip_ref: &str,
        opts: DirectClipOptions,
        in_tick: bool,
    ) -> Result<u64, String> {
        let out_cmds = if in_tick {
            &mut self.cmd_scratch
        } else {
            &mut self.pending_init_cmds
        };
        if let Some((dict_s, clip_s)) = clip_ref
            .trim()
            .split_once('|')
            .or_else(|| clip_ref.trim().split_once(':'))
        {
            let d = dict_s.trim();
            let c = clip_s.trim();
            if !d.is_empty() && !c.is_empty() {
                out_cmds.push(
                    NativeCommand::RegisterAnimNames {
                        dict_names: vec![(u64::from(joaat(d)), d.to_string())],
                        clip_names: vec![(u64::from(joaat(c)), c.to_string())],
                    }
                    .into(),
                );
            }
        }
        self.direct_clips.play_clip(
            actor,
            owner_id,
            clip_ref,
            opts,
            Some(&self.bclip_library),
            Some(&mut self.manifests.ledger),
            out_cmds,
        )
    }

    pub fn stop_clip(&mut self, actor: EntityHandle, blend_out_sec: Option<f32>) -> bool {
        self.stop_clip_into(actor, blend_out_sec, false)
    }

    fn stop_clip_into(
        &mut self,
        actor: EntityHandle,
        blend_out_sec: Option<f32>,
        in_tick: bool,
    ) -> bool {
        let out_cmds = if in_tick {
            &mut self.cmd_scratch
        } else {
            &mut self.pending_init_cmds
        };
        self.direct_clips.stop_clip(
            actor,
            blend_out_sec,
            Some(&mut self.manifests.ledger),
            out_cmds,
        )
    }

    pub fn is_playing_clip(&self, actor: EntityHandle, clip_filter: Option<&str>) -> bool {
        self.direct_clips.is_playing_clip(actor, clip_filter)
    }

    pub fn last_completed_prompts(&self) -> &[u64] {
        &self.last_completed_prompts
    }

    pub fn last_evaluated_events(&self) -> &[InterceptedGameEvent] {
        &self.last_evaluated_events
    }

    /// Register or replace a persistent branching [`QuestSpec`].
    pub fn register_quest(&mut self, spec: QuestSpec) {
        self.quests.register_quest(spec);
    }

    /// Start (or restart if `restart`) a registered quest at current simulation time.
    pub fn start_quest(&mut self, quest_id: &str, restart: bool) -> bool {
        self.quests
            .start_quest(quest_id, self.main_snapshot.sim_time_sec, restart)
    }

    /// Mark an objective completed inside a started quest.
    pub fn complete_quest_objective(&mut self, quest_id: &str, objective_id: &str) -> bool {
        self.quests.complete_objective(quest_id, objective_id)
    }

    /// Force-advance a registered quest to `next_stage`.
    pub fn advance_quest_stage(&mut self, quest_id: &str, next_stage: &str) -> bool {
        self.quests
            .force_stage(quest_id, next_stage, self.main_snapshot.sim_time_sec)
    }

    /// Read current runtime state for a registered quest.
    pub fn quest_state(&self, quest_id: &str) -> Option<&QuestRuntimeState> {
        self.quests.state(quest_id)
    }

    /// Register or replace a 24-hour AI [`ActorScheduleSpec`].
    pub fn register_actor_schedule(&mut self, spec: ActorScheduleSpec) {
        self.schedules.register_schedule(spec);
    }

    /// Remove an actor's 24-hour AI schedule.
    pub fn unregister_actor_schedule(&mut self, actor_seed: u64) -> bool {
        self.schedules.unregister_schedule(actor_seed)
    }

    /// Register or replace a named [`SpatialZoneSpec`] for runtime entry/exit event tracking.
    pub fn register_spatial_zone(&mut self, zone: SpatialZoneSpec) {
        self.spatial_zones.insert(zone.id.clone(), zone);
    }

    /// Remove a registered spatial zone and clear any occupied tracking for it.
    pub fn unregister_spatial_zone(&mut self, zone_id: &str) -> bool {
        self.zones_occupied.remove(zone_id);
        self.spatial_zones.remove(zone_id).is_some()
    }

    /// Execute a line in the in-game developer console (`DevConsoleState`), handling built-ins
    /// and forwarding plugin-registered custom commands as `backlot:console_cmd:<name>`.
    pub fn execute_console_command(&mut self, line: &str, tick: TickId) -> ConsoleCommandResult {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return ConsoleCommandResult {
                ok: true,
                lines: Vec::new(),
            };
        }
        self.dev_console.push_history(trimmed);
        self.dev_console.print_line("CMD", format!("> {trimmed}"));

        let tokens = DevConsoleState::tokenize_command_line(trimmed);
        let Some(cmd_raw) = tokens.first() else {
            return ConsoleCommandResult {
                ok: true,
                lines: Vec::new(),
            };
        };
        let cmd = cmd_raw.to_ascii_lowercase();
        let mut ok = true;
        let mut out_lines = Vec::new();

        match cmd.as_str() {
            "help" => {
                for (name, desc) in BUILT_IN_COMMANDS {
                    out_lines.push(format!("  {name:<12} - {desc}"));
                }
                for c in self.dev_console.custom_commands() {
                    out_lines.push(format!("  {:<12} - {}", c.name, c.help));
                }
            }
            "clear" => {
                self.dev_console.clear_output();
                return ConsoleCommandResult {
                    ok: true,
                    lines: out_lines,
                };
            }
            "mods" => {
                out_lines.push(format!(
                    "packs={} plugins={} quarantined={}",
                    self.loaded_pack_count(),
                    self.loaded_plugin_count(),
                    self.quarantined_packs.len()
                ));
                for set in &self.loaded_plugins {
                    for rec in &set.loaded {
                        out_lines.push(format!("  plugin: {} ({:?})", rec.name, rec.kind));
                    }
                }
            }
            "exports" => {
                out_lines.push(format!("registered RPC exports: {}", self.rpc.export_count()));
            }
            "emit" => {
                if tokens.len() < 2 {
                    ok = false;
                    out_lines.push("usage: emit <topic> [payload]".into());
                } else {
                    let topic = &tokens[1];
                    let payload_hash = tokens.get(2).map_or(0, |p| hash_canonical_str(p));
                    let player_opaque = self.current_player_opaque();
                    self.emit_system_custom_event(
                        tick,
                        "backlot.console",
                        topic,
                        player_opaque,
                        payload_hash,
                    );
                    out_lines.push(format!("emitted custom event `{topic}`"));
                }
            }
            "call" => {
                if tokens.len() < 3 {
                    ok = false;
                    out_lines.push("usage: call <plugin_id> <fn_name> [payload]".into());
                } else {
                    let ph = hash_canonical_str(&tokens[1]);
                    let fh = hash_canonical_str(&tokens[2]);
                    let payload = tokens.get(3).map(String::as_str).unwrap_or("");
                    match self.rpc.call_export(ph, fh, payload) {
                        Ok(res) => out_lines.push(format!("=> {res}")),
                        Err(status) => {
                            ok = false;
                            out_lines.push(format!("rpc error: {status:?}"));
                        }
                    }
                }
            }
            "profile" => {
                let mut stats = self.hooks.profiler_snapshot();
                stats.sort_by_key(|a| std::cmp::Reverse(a.max_ns));
                if stats.is_empty() {
                    out_lines.push("no hook invocations recorded yet".into());
                } else {
                    for s in stats.iter().take(10) {
                        out_lines.push(format!(
                            "  {}: calls={} ema_us={:.1} max_us={} errs={}",
                            s.plugin_id,
                            s.call_count,
                            s.ema_us(),
                            s.max_us(),
                            s.error_count
                        ));
                    }
                }
            }
            "perf" | "resmon" => {
                let next = match tokens.get(1).map(|s| s.to_ascii_lowercase()).as_deref() {
                    Some("on" | "1" | "true" | "show") => true,
                    Some("off" | "0" | "false" | "hide") => false,
                    _ => !self.perf_hud_visible,
                };
                self.perf_hud_visible = next;
                let summary = self.perf_summary();
                out_lines.push(format!(
                    "perf HUD: {} (tick_ema={:.0}us, budget={:.1}%, safe_mode={})",
                    if next { "ON" } else { "OFF" },
                    summary.total_ema_us,
                    summary.budget_percent,
                    self.safe_mode_active
                ));
            }
            "selftest" => {
                let rep = run_boot_selftest();
                ok = rep.passed;
                out_lines.push(format!(
                    "boot_selftest: passed={} checks={} elapsed_us={}",
                    rep.passed,
                    rep.checks.len(),
                    rep.total_elapsed_us
                ));
            }
            "audio" => {
                out_lines.push(format!(
                    "audio: active_voices={} radio_stations={} audio_overrides={}",
                    self.audio.active_voice_count(),
                    self.radio.station_count(),
                    self.audio_overrides.rule_count()
                ));
            }
            "radio" => {
                if let Some(arg) = tokens.get(1) {
                    if arg.eq_ignore_ascii_case("off") {
                        let _ = self.radio.tune(None);
                        out_lines.push("radio tuned off".into());
                    } else if self.radio.tune(Some(arg)) {
                        if let Some(np) = self.radio.now_playing(self.main_snapshot.game_clock_sec)
                        {
                            out_lines.push(format!(
                                "tuned `{}`: {} - {} ({:.1}s)",
                                np.station_id, np.artist, np.title, np.offset_sec
                            ));
                        } else {
                            out_lines.push(format!("tuned station `{arg}`"));
                        }
                    } else {
                        ok = false;
                        out_lines.push(format!("unknown radio station `{arg}`"));
                    }
                } else {
                    let active = self.radio.active_station_id().unwrap_or("off").to_string();
                    let names: Vec<String> = self.radio.stations().map(|s| s.id.clone()).collect();
                    out_lines.push(format!("active={active} stations=[{}]", names.join(", ")));
                }
            }
            "quests" => {
                let states = self.quests.snapshot_states();
                if states.is_empty() {
                    out_lines.push("no registered quests".into());
                } else {
                    for (qid, st) in states {
                        out_lines.push(format!(
                            "  {qid}: stage={} started={} completed={} failed={}",
                            st.current_stage, st.started, st.completed, st.failed
                        ));
                    }
                }
            }
            "vfs" => {
                out_lines.push(format!(
                    "vfs: mounts={} pool_entries={} mlo_carve_outs={}",
                    self.vfs_snapshot.len(),
                    self.pool_plan.capacities.len(),
                    self.mlo_carve_outs.len()
                ));
            }
            _ => {
                if self.dev_console.get_custom_command(&cmd).is_some() {
                    let topic = format!("backlot:console_cmd:{cmd}");
                    let payload_hash = if tokens.len() > 1 {
                        hash_canonical_str(&tokens[1..].join(" "))
                    } else {
                        0
                    };
                    let player_opaque = self.current_player_opaque();
                    self.emit_system_custom_event(
                        tick,
                        "backlot.console",
                        &topic,
                        player_opaque,
                        payload_hash,
                    );
                    out_lines.push(format!("dispatched `{cmd}`"));
                } else {
                    ok = false;
                    out_lines.push(format!("unknown command `{cmd}` (run `help`)"));
                }
            }
        }

        let level = if ok { "INFO" } else { "ERROR" };
        for l in &out_lines {
            self.dev_console.print_line(level, l.clone());
        }
        ConsoleCommandResult {
            ok,
            lines: out_lines,
        }
    }

    /// Accept and submit the currently active `m.ask_text(...)` modal prompt.
    pub fn submit_text_prompt(
        &mut self,
        text: impl Into<String>,
        tick: TickId,
    ) -> Option<TextPromptResult> {
        let res = self.text_prompts.submit_active(text.into())?;
        self.text_prompt_results
            .insert(res.prompt_id_hash, res.text.clone());
        self.hook_query_cold_dirty = true;
        let player_opaque = self.current_player_opaque();
        self.emit_system_custom_event(
            tick,
            "backlot.ui",
            "backlot:text_prompt_submitted",
            player_opaque,
            res.prompt_id_hash,
        );
        Some(res)
    }

    /// Cancel the currently active `m.ask_text(...)` modal prompt.
    pub fn cancel_text_prompt(&mut self, tick: TickId) -> Option<TextPromptResult> {
        let res = self.text_prompts.cancel_active()?;
        let player_opaque = self.current_player_opaque();
        self.emit_system_custom_event(
            tick,
            "backlot.ui",
            "backlot:text_prompt_cancelled",
            player_opaque,
            res.prompt_id_hash,
        );
        Some(res)
    }

    fn resolve_and_decode_audio(
        &self,
        path_or_id: &str,
    ) -> Result<(AudioClipBuffer, Option<ResolvedAudioOverride>), backlot_audio::AudioError> {
        let ovr = self.audio_overrides.resolve(path_or_id, None, self.last_tick);
        let effective = ovr
            .as_ref()
            .map_or(path_or_id, |o| o.replacement_path.as_str());

        let bytes = if effective.contains(':') {
            match self.resolve_virtual_asset(effective) {
                Ok(Some(b)) => b,
                Ok(None) => {
                    return Err(backlot_audio::AudioError::Io(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!("virtual audio path `{effective}` not found"),
                    )));
                }
                Err(e) => {
                    return Err(backlot_audio::AudioError::InvalidWav(e.to_string()));
                }
            }
        } else {
            let rel = backlot_vfs::validate_relative_source_path(effective)
                .map_err(|e| backlot_audio::AudioError::InvalidWav(e.to_string()))?;
            let mut found = None;
            for base_dir in self.pack_root_dirs.values().map(std::path::PathBuf::as_path).chain(
                self.loaded_plugins
                    .iter()
                    .flat_map(|s| s.loaded.iter())
                    .filter_map(|r| r.path.parent()),
            ) {
                let candidate = base_dir.join(&rel);
                if candidate.is_file() {
                    found = Some(candidate);
                    break;
                }
            }
            let Some(path) = found else {
                return Err(backlot_audio::AudioError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("audio asset `{effective}` not found in loaded packs or plugins"),
                )));
            };
            let meta = std::fs::metadata(&path)?;
            if meta.len() as usize > backlot_audio::MAX_AUDIO_FILE_BYTES {
                return Err(backlot_audio::AudioError::TooLarge {
                    size: meta.len() as usize,
                    max: backlot_audio::MAX_AUDIO_FILE_BYTES,
                });
            }
            std::fs::read(&path)?
        };

        let clip = AudioClipBuffer::from_ogg_or_pcm_fallback(&bytes)?;
        Ok((clip, ovr))
    }

    #[cfg(feature = "menu")]
    fn push_databinding_op_command(&mut self, op: DatabindingOp) {
        let cmd = match op {
            DatabindingOp::EnsureContainer { parent_path, name } => {
                MenuUiCommand::ApplyDatabindingOp {
                    op: "add_container".into(),
                    path: if parent_path.is_empty() {
                        name.clone()
                    } else {
                        format!("{parent_path}.{name}")
                    },
                    value_str: name,
                    value_bool: false,
                    value_i32: 0,
                }
            }
            DatabindingOp::ClearList { list_path } => MenuUiCommand::ApplyDatabindingOp {
                op: "add_ui_item_list".into(),
                path: list_path,
                value_str: String::new(),
                value_bool: false,
                value_i32: 0,
            },
            DatabindingOp::InsertTabRow {
                list_path,
                tab_id_hash,
                title,
                container_name,
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "insert_ui_item".into(),
                path: format!("{list_path}.{container_name}"),
                value_str: title,
                value_bool: true,
                value_i32: (tab_id_hash & 0x7FFF_FFFF) as i32,
            },
            DatabindingOp::InsertToggleRow {
                list_path,
                item_id_hash,
                label,
                value,
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "add_bool".into(),
                path: format!("{list_path}.item_{item_id_hash:016x}"),
                value_str: label,
                value_bool: value,
                value_i32: 0,
            },
            DatabindingOp::InsertSliderRow {
                list_path,
                item_id_hash,
                label,
                value,
                ..
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "add_int".into(),
                path: format!("{list_path}.item_{item_id_hash:016x}"),
                value_str: label,
                value_bool: false,
                value_i32: (value * 100.0).round() as i32,
            },
            DatabindingOp::InsertChoiceRow {
                list_path,
                item_id_hash,
                label,
                selected,
                ..
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "add_int".into(),
                path: format!("{list_path}.item_{item_id_hash:016x}"),
                value_str: label,
                value_bool: false,
                value_i32: selected as i32,
            },
            DatabindingOp::InsertActionRow {
                list_path,
                item_id_hash,
                label,
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "add_string".into(),
                path: format!("{list_path}.item_{item_id_hash:016x}"),
                value_str: label,
                value_bool: false,
                value_i32: 0,
            },
            DatabindingOp::InsertReadOnlyRow {
                list_path,
                item_id_hash,
                text,
                ..
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "add_string".into(),
                path: format!("{list_path}.item_{item_id_hash:016x}"),
                value_str: text,
                value_bool: false,
                value_i32: 0,
            },
            DatabindingOp::WriteBool {
                item_id_hash,
                value,
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "write_bool".into(),
                path: format!("{}.item_{item_id_hash:016x}", self.native_mcm.root_path),
                value_str: String::new(),
                value_bool: value,
                value_i32: 0,
            },
            DatabindingOp::WriteFloat {
                item_id_hash,
                value,
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "write_int".into(),
                path: format!("{}.item_{item_id_hash:016x}", self.native_mcm.root_path),
                value_str: String::new(),
                value_bool: false,
                value_i32: (value * 100.0).round() as i32,
            },
            DatabindingOp::WriteInt {
                item_id_hash,
                value,
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "write_int".into(),
                path: format!("{}.item_{item_id_hash:016x}", self.native_mcm.root_path),
                value_str: String::new(),
                value_bool: false,
                value_i32: value,
            },
            DatabindingOp::WriteString {
                item_id_hash,
                value,
            } => MenuUiCommand::ApplyDatabindingOp {
                op: "write_string".into(),
                path: format!("{}.item_{item_id_hash:016x}", self.native_mcm.root_path),
                value_str: value,
                value_bool: false,
                value_i32: 0,
            },
        };
        self.cmd_scratch.push(cmd.into());
    }

    fn discard_stale_cast_outputs(&mut self) {
        self.stamped_scratch.clear();
        self.cast_cmd_consumer
            .drain_into(&mut self.stamped_scratch);
        self.stamped_scratch.clear();
        self.proposals_scratch.clear();
        let mut props = match self.worker_shared.proposals.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        props.clear();
    }

    /// Hot-swap active pack manifests, flush dict refcount diffs to the bridge, and return the new generation.
    pub fn swap_packs(&mut self, next_packs: &[PackManifest], tick: TickId) -> u64 {
        if let Err(err) = self.rebuild_vfs_from_packs(next_packs, &BTreeMap::new()) {
            self.log_msg("WARN", "vfs", &format!("Pack swap rejected: {err}"));
            return self.manifests.current().generation;
        }
        self.commit_packs(next_packs, tick)
    }

    fn load_pack_sdfs_into(
        &mut self,
        sdf_lib: &mut LocalSdfLibrary,
        pack_id: &str,
        base_dir: &Path,
    ) {
        let sdfs_dir = base_dir.join("sdfs");
        if !sdfs_dir.is_dir() {
            return;
        }
        let mut stack = vec![sdfs_dir];
        while let Some(cur) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&cur) else {
                continue;
            };
            let mut entries: Vec<std::path::PathBuf> =
                rd.filter_map(Result::ok).map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|e| e.to_str()) == Some("bsdf") {
                    match LocalSdfGrid::load_from_file(&path) {
                        Ok(grid) => {
                            let rel = path
                                .strip_prefix(base_dir)
                                .unwrap_or(&path)
                                .to_string_lossy()
                                .replace('\\', "/");
                            let grid_arc = Arc::new(grid);
                            sdf_lib.insert_for_pack(pack_id, &rel, Arc::clone(&grid_arc));
                            sdf_lib.insert(&rel, grid_arc);
                        }
                        Err(err) => {
                            self.log_msg(
                                "WARN",
                                "local_sdf",
                                &format!(
                                    "pack `{pack_id}` skipped invalid .bsdf `{}`: {err}",
                                    path.display()
                                ),
                            );
                        }
                    }
                }
            }
        }
    }

    fn apply_loaded_packs_with_dirs(
        &mut self,
        filtered: &[PackManifest],
        pack_dirs: &BTreeMap<String, std::path::PathBuf>,
        tick: TickId,
    ) -> Result<u64, backlot_vfs::VfsError> {
        self.rebuild_vfs_from_packs(filtered, pack_dirs)?;
        self.bclip_library.clear();
        let mut sdf_lib = LocalSdfLibrary::new();
        self.loaded_author_body_profiles.clear();

        for pack in filtered {
            for bp in &pack.body_profiles {
                self.loaded_author_body_profiles.push(bp.clone());
            }
            if let Some(base_dir) = pack_dirs.get(&pack.pack.id).cloned() {
                let clips_dir = pack
                    .assets
                    .clips_dir
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("clips");
                if base_dir.join(clips_dir).is_dir() {
                    let _ = self
                        .bclip_library
                        .load_dir_for_pack(&pack.pack.id, &base_dir, clips_dir);
                }
                let mut missing_logged: BTreeSet<String> = BTreeSet::new();
                for scene in &pack.scenes {
                    for node in &scene.nodes {
                        for clip in &node.clips {
                            if let Some(path) = clip.bclip_path.as_deref() {
                                if let Some(bclip) =
                                    self.bclip_library.get_for_pack(Some(&pack.pack.id), path)
                                {
                                    if bclip
                                        .header
                                        .flags
                                        .contains(backlot_stage::BclipFlags::TPOSE_REFERENCE)
                                    {
                                        let clip_hash = if clip.anim_clip.is_empty() {
                                            hash_canonical_str(path)
                                        } else {
                                            u64::from(backlot_bridge::joaat(&clip.anim_clip))
                                        };
                                        self.bridge.register_tpose_clip(clip_hash);
                                    }
                                } else if missing_logged.insert(path.to_string()) {
                                    self.log_msg(
                                        "WARN",
                                        "bclip",
                                        &format!(
                                            "pack `{}` missing bclip `{path}` (looked in `{}`)",
                                            pack.pack.id,
                                            base_dir.join(clips_dir).display()
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
                for ov in &pack.overrides {
                    for clip in &ov.clip_replacements {
                        if let Some(path) = clip.bclip_path.as_deref() {
                            if self
                                .bclip_library
                                .get_for_pack(Some(&pack.pack.id), path)
                                .is_none()
                                && missing_logged.insert(path.to_string())
                            {
                                self.log_msg(
                                    "WARN",
                                    "bclip",
                                    &format!(
                                        "pack `{}` missing override bclip `{path}` (looked in `{}`)",
                                        pack.pack.id,
                                        base_dir.join(clips_dir).display()
                                    ),
                                );
                            }
                        }
                    }
                }
                for layer in &pack.anim_layers {
                    if let Some(path) = layer.bclip_path.as_deref() {
                        if self
                            .bclip_library
                            .get_for_pack(Some(&pack.pack.id), path)
                            .is_none()
                            && missing_logged.insert(path.to_string())
                        {
                            self.log_msg(
                                "WARN",
                                "bclip",
                                &format!(
                                    "pack `{}` missing anim_layer bclip `{path}` (looked in `{}`)",
                                    pack.pack.id,
                                    base_dir.join(clips_dir).display()
                                ),
                            );
                        }
                    }
                }
                self.load_pack_sdfs_into(&mut sdf_lib, &pack.pack.id, &base_dir);

                let root_bp = base_dir.join("body_profile.toml");
                if root_bp.is_file() {
                    match load_body_profile_from_file(&root_bp) {
                        Ok(spec) => self.loaded_author_body_profiles.push(spec),
                        Err(err) => self.log_msg(
                            "WARN",
                            "body_profile",
                            &format!(
                                "pack `{}` skipped invalid body_profile.toml: {err}",
                                pack.pack.id
                            ),
                        ),
                    }
                }
                let bp_dir = base_dir.join("body_profiles");
                if bp_dir.is_dir() {
                    if let Ok(rd) = std::fs::read_dir(&bp_dir) {
                        let mut bp_paths: Vec<std::path::PathBuf> = rd
                            .filter_map(Result::ok)
                            .map(|e| e.path())
                            .filter(|p| {
                                p.is_file()
                                    && p.extension().and_then(|e| e.to_str()) == Some("toml")
                            })
                            .collect();
                        bp_paths.sort();
                        for p in bp_paths {
                            match load_body_profile_from_file(&p) {
                                Ok(spec) => self.loaded_author_body_profiles.push(spec),
                                Err(err) => self.log_msg(
                                    "WARN",
                                    "body_profile",
                                    &format!(
                                        "pack `{}` skipped `{}`: {err}",
                                        pack.pack.id,
                                        p.display()
                                    ),
                                ),
                            }
                        }
                    }
                }
            }
        }

        let sdf_arc = Arc::new(sdf_lib);
        self.local_sdf_library = Arc::clone(&sdf_arc);
        self.runner.set_local_sdf_library(if sdf_arc.is_empty() {
            None
        } else {
            Some(sdf_arc)
        });
        self.rebuild_runner_body_profiles();

        Ok(self.commit_packs(filtered, tick))
    }

    fn commit_packs(&mut self, next_packs: &[PackManifest], tick: TickId) -> u64 {
        let next_gen = self.manifests.swap_packs(next_packs, &mut self.cmd_scratch);
        self.register_pack_anim_names();
        self.bridge_anim_names_synced = false;
        self.hook_query_cold_dirty = true;
        self.register_pack_triggers();
        self.flush_pending_and_scratch_commands(tick);
        self.crash_ring.push(tick, "hot_reload_swap", "backlot-asi");
        next_gen
    }

    fn rebuild_vfs_from_packs(
        &mut self,
        packs: &[PackManifest],
        pack_dirs: &BTreeMap<String, std::path::PathBuf>,
    ) -> Result<(), backlot_vfs::VfsError> {
        let mut base_builder = VfsMountBuilder::new();
        let mut mounted_count = 0usize;
        let mut carve_outs = Vec::new();
        let mut pool_hints: Vec<PoolHintSpec> = Vec::new();
        let mut swap_sources: Vec<(&str, &[WorldSwapSpec])> = Vec::new();
        let mut audio_ovr_sources: Vec<(&str, &[backlot_audio::AudioOverrideSpec])> = Vec::new();
        let prev_station = self.radio.active_station_id().map(ToString::to_string);
        let mut grouped_patches: BTreeMap<String, Vec<(&str, MetaPatchSpec)>> = BTreeMap::new();

        for pack in packs {
            let pid = pack.pack.id.as_str();
            if let Some(dir) = pack_dirs.get(pid) {
                for m in &pack.vfs_mounts {
                    base_builder.mount_pack_file(pid, dir, m)?;
                    mounted_count += 1;
                }
            }
            for mlo in &pack.mlo_carve_outs {
                carve_outs.push(mlo.clone());
            }
            pool_hints.extend(pack.pool_hints.iter().cloned());
            if !pack.world_swaps.is_empty() {
                swap_sources.push((pid, &pack.world_swaps));
            }
            if !pack.audio_overrides.is_empty() {
                audio_ovr_sources.push((pid, &pack.audio_overrides));
            }
            for patch in &pack.meta_patches {
                let target = patch
                    .target_virtual_path
                    .as_deref()
                    .or_else(|| patch.domain.default_virtual_path());
                if let Some(vpath) = target {
                    if let Ok(norm) = backlot_vfs::normalize_virtual_path(vpath) {
                        grouped_patches
                            .entry(norm)
                            .or_default()
                            .push((pid, patch.clone()));
                    }
                }
            }
        }

        let plan = AutoPoolAdjuster::compute_plan(
            packs.len(),
            mounted_count,
            carve_outs.len(),
            &pool_hints,
        );
        for gp in plan.to_gameconfig_patches() {
            if let Some(vp) = &gp.target_virtual_path {
                if let Ok(norm) = backlot_vfs::normalize_virtual_path(vp) {
                    grouped_patches
                        .entry(norm)
                        .or_default()
                        .push(("backlot.autopool", gp));
                }
            }
        }

        let mut snap = base_builder.build();
        let mut lazy_patches: BTreeMap<String, Vec<backlot_vfs::PendingMetaPatchRule>> =
            BTreeMap::new();
        for (vpath, plist) in &grouped_patches {
            if let Some(raw_bytes) = snap.read_virtual(vpath)? {
                let txt = String::from_utf8_lossy(&raw_bytes);
                let trimmed = txt.trim_start();
                let refs: Vec<(&str, &MetaPatchSpec)> =
                    plist.iter().map(|(pid, p)| (*pid, p)).collect();
                let (is_xml, encoded) = if trimmed.starts_with('<') {
                    if let Ok((patched_xml, _)) =
                        backlot_vfs::patch_rage_xml_preserving_tree(&txt, &refs)
                    {
                        (true, patched_xml.into_bytes())
                    } else {
                        let mut doc = MetaDocument::from_rage_xml_str(&txt).unwrap_or_default();
                        let _ = doc.apply_patches(&refs);
                        (true, doc.to_rage_xml_string("BacklotMeta").into_bytes())
                    }
                } else if trimmed.starts_with('{') {
                    let mut doc = MetaDocument::from_json_bytes(&raw_bytes).unwrap_or_default();
                    let _ = doc.apply_patches(&refs);
                    (false, doc.to_json_bytes().unwrap_or_default())
                } else {
                    let mut doc = MetaDocument::from_toml_str(&txt).unwrap_or_default();
                    let _ = doc.apply_patches(&refs);
                    (false, doc.to_json_bytes().unwrap_or_default())
                };
                if let Some(entry) = snap.entries.get_mut(vpath).filter(|entry| entry.priority <= 1000) {
                    entry.owner_pack = "backlot.vfs.patched".to_string();
                    entry.priority = 1000;
                    entry.format = Some(if is_xml { "xml" } else { "json" }.to_string());
                    entry.origin = backlot_vfs::VfsOrigin::VirtualBytes(encoded);
                }
            } else {
                // VS3 Guardrail #2: NEVER construct an empty MetaDocument::new() that would shadow
                // an unmounted base game `.ymt`/`.meta`. Register lazy open-time patches over
                // RAGE's real underlying bytes via `BacklotFiDevice` instead.
                let list = lazy_patches.entry(vpath.clone()).or_default();
                for (pid, p) in plist {
                    list.push(backlot_vfs::PendingMetaPatchRule {
                        virtual_path: vpath.clone(),
                        pack_id: (*pid).to_string(),
                        patch: p.clone(),
                    });
                }
            }
        }

        #[cfg(feature = "menu")]
        self.append_native_assets(&mut snap)?;
        self.vfs_snapshot = Arc::new(self.fi_device.publish(snap, lazy_patches)?);
        for conflict in &self.vfs_snapshot.conflicts {
            self.log_msg(
                "WARN",
                "vfs",
                &format!(
                    "VFS conflict `{}`: `{}` shadowed `{}`",
                    conflict.normalized_path, conflict.winner_pack, conflict.overridden_pack
                ),
            );
        }
        self.log_msg(
            "INFO",
            "vfs",
            &format!(
                "VFS rebuilt: mounts={} patched_docs={} mlo_carve_outs={} world_swap_packs={}",
                self.vfs_snapshot.len(),
                grouped_patches.len(),
                carve_outs.len(),
                swap_sources.len()
            ),
        );

        self.radio.clear();
        for pack in packs {
            for st in &pack.radio_stations {
                self.radio.register_station(st.clone());
            }
        }
        if let Some(st) = prev_station {
            let _ = self.radio.tune(Some(&st));
        }
        self.pack_root_dirs.clone_from(pack_dirs);
        self.audio_overrides = AudioOverrideRegistry::from_pack_rules(audio_ovr_sources);
        self.audio_cue_cache.clear();
        self.index_pack_audio_cues(packs);
        self.attach_pack_foley_beds();
        self.world_swaps = WorldSwapEngine::from_pack_rules(swap_sources);
        self.mlo_carve_outs = carve_outs;
        self.pool_plan = plan;
        Ok(())
    }

    fn index_pack_audio_cues(&mut self, packs: &[PackManifest]) {
        self.audio_cue_names.clear();
        for pack in packs {
            for rule in &pack.audio_overrides {
                if !rule.target_sound_name.is_empty() {
                    self.audio_cue_names.insert(
                        hash_canonical_str(&rule.target_sound_name),
                        rule.target_sound_name.clone(),
                    );
                }
            }
            for scene in &pack.scenes {
                for node in &scene.nodes {
                    for kf in &node.keyframes {
                        if kf.kind == KeyframeKind::AudioCue {
                            if let Some(cue_name) =
                                kf.params.get("cue").and_then(|v| v.as_str())
                            {
                                if !cue_name.is_empty() {
                                    self.audio_cue_names.insert(
                                        hash_canonical_str(cue_name),
                                        cue_name.to_string(),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            for ov in &pack.overrides {
                for kf in &ov.audio_cues {
                    if kf.kind == KeyframeKind::AudioCue {
                        if let Some(cue_name) = kf.params.get("cue").and_then(|v| v.as_str()) {
                            if !cue_name.is_empty() {
                                self.audio_cue_names.insert(
                                    hash_canonical_str(cue_name),
                                    cue_name.to_string(),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    fn attach_pack_foley_beds(&mut self) {
        for (cue_id, kind) in [
            ("foley.breath", FoleyBedKind::Breath),
            ("foley.whisper", FoleyBedKind::Whisper),
            ("foley.friction", FoleyBedKind::Friction),
        ] {
            if self.audio_overrides.resolve(cue_id, None, self.last_tick).is_some() {
                if let Ok((clip, _)) = self.resolve_and_decode_audio(cue_id) {
                    self.audio.attach_foley_bed(kind, clip);
                    continue;
                }
            }
            self.audio.clear_foley_bed(kind);
        }
    }

    fn resolve_and_decode_audio_cached(
        &mut self,
        path_or_id: &str,
    ) -> Result<(AudioClipBuffer, Option<ResolvedAudioOverride>), backlot_audio::AudioError> {
        let ovr = self.audio_overrides.resolve(path_or_id, None, self.last_tick);
        let cache_key = ovr
            .as_ref()
            .map_or(path_or_id, |o| o.replacement_path.as_str())
            .to_string();
        if let Some(cached) = self.audio_cue_cache.get(&cache_key) {
            return Ok((cached.clone(), ovr));
        }
        let (clip, resolved_ovr) = self.resolve_and_decode_audio(path_or_id)?;
        if self.audio_cue_cache.len() >= MAX_AUDIO_CUE_CACHE_ENTRIES {
            if let Some(first_key) = self.audio_cue_cache.keys().next().cloned() {
                self.audio_cue_cache.remove(&first_key);
            }
        }
        self.audio_cue_cache.insert(cache_key, clip.clone());
        Ok((clip, resolved_ovr))
    }

    fn dispatch_audio_cue_command(&mut self, actor: EntityHandle, cue_hash: InternedId, volume: f32) {
        let Some(cue_name) = self.audio_cue_names.get(&cue_hash).cloned() else {
            return;
        };
        if let Ok((clip, ovr)) = self.resolve_and_decode_audio_cached(&cue_name) {
            let resolved_bus = ovr.as_ref().map_or(AudioBus::Sfx, |o| o.bus);
            let effective_vol =
                volume.clamp(0.0, 2.0) * ovr.as_ref().map_or(1.0, |o| o.volume_scale);
            let effective_pitch = ovr.as_ref().map_or(1.0, |o| o.pitch_scale);
            let effective_lipsync = ovr.as_ref().is_some_and(|o| o.enable_lipsync);
            let attachment = if actor.is_valid() {
                AudioAttachment::Entity {
                    handle: actor,
                    bone_id: None,
                    offset: [0.0; 3],
                }
            } else {
                AudioAttachment::NonSpatial
            };
            let _ = self.audio.play(AudioPlayRequest {
                clip,
                bus: resolved_bus,
                attachment,
                volume: effective_vol,
                pitch: effective_pitch,
                looping: false,
                enable_lipsync: effective_lipsync,
                ..AudioPlayRequest::default()
            });
        }
    }

    fn step_continuous_foley_audio(&mut self, dt: f32) {
        if self.post_tick_scene_ids_scratch.is_empty() {
            if self.foley_was_active {
                let quiet = VoiceParamUpdate::default();
                self.last_foley_params = FoleyParams::default();
                self.last_voice_param_update = quiet;
                self.audio.set_foley_params(quiet);
                self.foley_was_active = false;
            }
            return;
        }

        let mut max_corridor_vel = 0.0f32;
        let mut max_contact_pressure = 0.0f32;
        let mut primary_intensity = 0.35f32;
        let mut primary_actor: Option<EntityHandle> = None;

        for idx in 0..self.post_tick_scene_ids_scratch.len() {
            let sid = self.post_tick_scene_ids_scratch[idx];
            if idx == 0 {
                if let Some(info) = self.runner.active_scene_info(sid) {
                    primary_intensity = info.intensity.clamp(0.0, 1.0);
                    primary_actor = info
                        .role_bindings
                        .get("initiator")
                        .or_else(|| info.role_bindings.values().next())
                        .copied();
                }
            }
            for (_cid, tel) in self.runner.all_corridor_telemetry(sid) {
                // Raw velocity remains measurable on misses and vetoed exits.
                // Only contact or a still-active slide drives friction audio.
                if !tel.entry_contact && !tel.is_sliding {
                    continue;
                }
                let effective_vel = if tel.smoothed_axial_vel_mps.is_finite()
                    && (tel.is_sliding
                        || (tel.entry_contact && tel.smoothed_axial_vel_mps.abs() > 1e-4))
                {
                    tel.smoothed_axial_vel_mps.abs()
                } else if tel.axial_velocity_mps.is_finite() {
                    tel.axial_velocity_mps.abs()
                } else {
                    0.0
                };
                max_corridor_vel = max_corridor_vel.max(effective_vel);
                if tel.entry_contact {
                    let impact_boost = if tel.impact_impulse.is_finite() {
                        tel.impact_impulse.clamp(0.0, 1.0) * 0.35
                    } else {
                        0.0
                    };
                    let press = (tel.normalized_depth.clamp(0.0, 1.0).max(0.35) + impact_boost)
                        .clamp(0.0, 1.0);
                    max_contact_pressure = max_contact_pressure.max(press);
                }
            }
        }

        // Do NOT activate foley parameters on scenes that have neither real corridor contacts
        // nor attached pack foley audio beds (keeps SFW emotes like F7 Floss 100% clean/silent).
        let has_corridor_contact = max_contact_pressure > 0.0 || max_corridor_vel > 1e-4;
        let has_attached_beds = self.audio.has_any_foley_bed();
        if !has_corridor_contact && !has_attached_beds {
            if self.foley_was_active || self.last_voice_param_update != VoiceParamUpdate::default() {
                let quiet = VoiceParamUpdate::default();
                self.last_foley_params = FoleyParams::default();
                self.last_voice_param_update = quiet;
                self.audio.set_foley_params(quiet);
                self.foley_was_active = false;
            }
            return;
        }

        let view = self.cached_cast_view.as_ref();
        let (stamina, stress, engagement) = if let Some(actor) = primary_actor {
            (
                view.core_meter(actor, CoreMeter::Stamina).unwrap_or(0.8),
                view.core_meter(actor, CoreMeter::Stress).unwrap_or(0.15),
                view.core_meter(actor, CoreMeter::Engagement)
                    .unwrap_or(primary_intensity),
            )
        } else {
            (0.8, 0.15, primary_intensity)
        };

        // Estimate garment roughness/coverage from tracked actor garments (default 0.35).
        let garment_coverage = if let Some(actor) = primary_actor {
            let mut sum = 0.0f32;
            let mut cnt = 0u32;
            for (&(h, _slot), &state) in &self.garment_states {
                if h == actor {
                    let cov = match state {
                        0 => 1.0, // Dressed
                        1 => 0.65,
                        2 => 0.35,
                        _ => 0.08, // Removed
                    };
                    sum += cov;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                (sum / cnt as f32).clamp(0.05, 1.0)
            } else {
                0.35
            }
        } else {
            0.35
        };

        // NEVER feed generic limb-swinging velocity into friction_velocity_mps — use ONLY
        // real corridor/contact velocity so dancing arms cannot synthesize cloth-rub static.
        let contact_speed = max_corridor_vel;
        let cadence_hz = (0.4 + 2.0 * primary_intensity + 0.8 * max_corridor_vel).clamp(0.0, 3.0);
        let partner = Some(PartnerAffectSignals {
            speed_mps: contact_speed,
            cadence_hz,
            is_paused: self.runner.is_paused(),
            arousal: (0.25 + 0.65 * primary_intensity).clamp(0.0, 1.0),
            breathing_phase_rad: self.breathing_foley_state.phase_rad,
            contact_pressure: max_contact_pressure,
        });

        self.affect_state.step_coupled(
            contact_speed,
            cadence_hz,
            stamina,
            stress,
            engagement,
            partner,
            dt,
        );
        let foley = self.breathing_foley_state.step_into(
            &self.affect_state,
            partner,
            contact_speed,
            garment_coverage,
            dt,
            &mut self.breathing_overrides_scratch,
        );
        let update = VoiceParamUpdate {
            breath_rate_hz: foley.breath_rate_hz,
            breath_depth: foley.breath_intensity,
            whisper_gain: (foley.vocal_effort * 0.45 * self.affect_state.arousal).clamp(0.0, 1.0),
            friction_velocity_mps: max_corridor_vel,
            garment_roughness: garment_coverage,
            exertion: self.affect_state.exertion,
            arousal: self.affect_state.arousal,
        }
        .sanitized();

        self.last_foley_params = foley;
        self.last_voice_param_update = update;
        self.audio.set_foley_params(update);
        self.foley_was_active = true;
    }

    fn step_first_person_stabilizer_tick(&mut self, dt: f32) {
        if !self.fp_stabilizer_enabled || self.live_freecam_active {
            return;
        }
        let Some(player_snap) = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle)
            .or_else(|| self.main_snapshot.actors.first())
            .cloned()
        else {
            return;
        };
        let head_tf = self
            .main_snapshot
            .bones_for(&player_snap)
            .iter()
            .find_map(|&(bid, tf)| (bid == SKEL_HEAD).then_some(tf))
            .unwrap_or_else(|| {
                let head_z = (player_snap.skeleton.shoulder_height_mm as f32 / 1000.0) + 0.18;
                let off = quat_rotate_vec3(player_snap.root.rotation, [0.0, 0.0, head_z]);
                TransformPod {
                    position: vec3_add(player_snap.root.position, off),
                    rotation: player_snap.root.rotation,
                }
            });
        let out = self.fp_stabilizer.step(
            head_tf,
            self.fp_free_look_yaw_deg,
            self.fp_free_look_pitch_deg,
            dt,
        );
        self.last_fp_camera = Some(out);
        let rot_deg = canonical_quat_to_rage_cam_euler_deg(out.world_rot);
        let fov_deg = if self.main_snapshot.camera_fov_deg >= 10.0 {
            self.main_snapshot.camera_fov_deg.clamp(40.0, 110.0)
        } else {
            68.0
        };
        self.cmd_scratch
            .push(SceneCommand::SetFirstPersonHeadVisibility {
                actor: player_snap.handle,
                visible: !out.hide_local_head,
                near_clip_m: out.near_clip_m,
            });
        if !self.fp_cam_was_enabled {
            self.cmd_scratch
                .push(SceneCommand::CameraInput(CameraInputCommand::EnableFreeCam {
                    enabled: true,
                    position: out.world_pos,
                    rotation_deg: rot_deg,
                    fov_deg,
                }));
            self.fp_cam_was_enabled = true;
        } else {
            self.cmd_scratch.push(SceneCommand::CameraInput(
                CameraInputCommand::UpdateFreeCamPose {
                    position: out.world_pos,
                    rotation_deg: rot_deg,
                    fov_deg,
                },
            ));
        }
    }

    /// Resolve a virtual asset mounted by loaded packs or synthesized by load-time `.meta` patching.
    pub fn resolve_virtual_asset(
        &self,
        virtual_path: &str,
    ) -> Result<Option<Vec<u8>>, backlot_vfs::VfsError> {
        self.vfs_snapshot.read_virtual(virtual_path)
    }

    /// Resolve a deterministic BOS-style world prop/model swap at `world_pos`.
    pub fn resolve_world_swap(
        &self,
        source_model: &str,
        world_pos: [f32; 3],
        region: Option<&str>,
    ) -> Option<ResolvedWorldSwap> {
        self.world_swaps
            .resolve_by_name(source_model, world_pos, region)
    }

    fn register_pack_anim_names(&mut self) {
        let snap = self.manifests.current();
        let mut dict_names = BTreeMap::new();
        let mut clip_names = BTreeMap::new();
        let mut prop_names = BTreeMap::new();
        for spec in snap.scenes.values() {
            for node in &spec.nodes {
                for clip in &node.clips {
                    if !clip.anim_dict.is_empty() {
                        dict_names.insert(u64::from(joaat(&clip.anim_dict)), clip.anim_dict.clone());
                    }
                    if !clip.anim_clip.is_empty() {
                        clip_names.insert(u64::from(joaat(&clip.anim_clip)), clip.anim_clip.clone());
                    }
                }
                for kf in &node.keyframes {
                    if kf.kind == KeyframeKind::PropAttach {
                        if let Some(p) = kf.params.get("prop").and_then(|v| v.as_str()) {
                            let trimmed = p.trim();
                            if !trimmed.is_empty() {
                                prop_names.insert(hash_canonical_str(trimmed), trimmed.to_string());
                            }
                        }
                    }
                }
            }
        }
        for ovs in snap.overrides.values() {
            for ov in ovs {
                for kf in &ov.audio_cues {
                    if kf.kind == KeyframeKind::PropAttach {
                        if let Some(p) = kf.params.get("prop").and_then(|v| v.as_str()) {
                            let trimmed = p.trim();
                            if !trimmed.is_empty() {
                                prop_names.insert(hash_canonical_str(trimmed), trimmed.to_string());
                            }
                        }
                    }
                }
            }
        }
        for (_, clip) in self.bclip_library.iter() {
            for marker in &clip.markers {
                if marker.kind == BclipMarkerKind::PropAttach {
                    let raw = marker.name.trim();
                    let prop_str = if let Some(rest) = raw.strip_prefix("detach:") {
                        rest.trim()
                    } else if let Some((p, _)) = raw.split_once('@') {
                        p.trim()
                    } else {
                        raw
                    };
                    if !prop_str.is_empty() {
                        prop_names.insert(hash_canonical_str(prop_str), prop_str.to_string());
                    }
                }
            }
        }
        for (_, layer) in &snap.anim_layers {
            if !layer.anim_dict.is_empty() {
                dict_names.insert(u64::from(joaat(&layer.anim_dict)), layer.anim_dict.clone());
            }
            if !layer.anim_clip.is_empty() {
                clip_names.insert(u64::from(joaat(&layer.anim_clip)), layer.anim_clip.clone());
            }
        }
        if !dict_names.is_empty() || !clip_names.is_empty() {
            self.cmd_scratch.push(
                NativeCommand::RegisterAnimNames {
                    dict_names: dict_names.into_iter().collect(),
                    clip_names: clip_names.into_iter().collect(),
                }
                .into(),
            );
        }
        if !prop_names.is_empty() {
            self.cmd_scratch.push(
                NativeCommand::RegisterPropNames {
                    prop_names: prop_names.into_iter().collect(),
                }
                .into(),
            );
        }
    }

    fn register_pack_triggers(&mut self) {
        let owner_hash = hash_canonical_str("__backlot_pack_triggers__");
        self.ui_registry.clear_owner(owner_hash);
        let snap = self.manifests.current();
        for (&scene_hash, spec) in &snap.scenes {
            let Some(trig) = &spec.trigger else {
                continue;
            };
            let full_id = snap
                .scene_full_ids
                .get(&scene_hash)
                .map(String::as_str)
                .unwrap_or(&spec.id);
            let label = trig
                .prompt_label
                .clone()
                .unwrap_or_else(|| spec.display_name.clone());
            match trig.mode {
                TriggerMode::L2Prompt => {
                    let _ = self.ui_registry.register_prompt(InteractionPrompt::simple(
                        hash_canonical_str(&format!("trigger:{full_id}")),
                        owner_hash,
                        scene_hash,
                        label,
                        trig.input_hint.clone().unwrap_or_default(),
                        spec.priority as i32,
                    ));
                }
                TriggerMode::Radial => {
                    let cat = trig.radial_category.as_deref().unwrap_or("scenes");
                    let _ = self.ui_registry.register_radial_entry(RadialMenuEntry {
                        id_hash: hash_canonical_str(&format!("radial:{full_id}")),
                        plugin_id_hash: owner_hash,
                        category_hash: hash_canonical_str(cat),
                        action_hash: scene_hash,
                        label,
                        priority: spec.priority as i32,
                    });
                }
                TriggerMode::Manual | TriggerMode::Proximity => {}
            }
        }
    }

    fn pack_dirs_from_manifests(
        loaded: &backlot_stage::LoadedPackSet,
    ) -> BTreeMap<String, std::path::PathBuf> {
        loaded.packs.iter().zip(&loaded.manifest_paths)
            .filter_map(|(pack, path)| {
                path.parent().map(|dir| (pack.pack.id.clone(), dir.to_path_buf()))
            })
            .collect()
    }

    fn preload_issue(err: backlot_vfs::VfsError) -> backlot_stage::PackLoadIssue {
        backlot_stage::PackLoadIssue {
            code: "vfs_preload",
            pack_id: None,
            path: None,
            message: err.to_string(),
            hint: Some("Previous pack generation retained".into()),
        }
    }

    /// Poll a pack directory watcher and hot-swap active packs when manifests change.
    pub fn poll_pack_watcher(
        &mut self,
        watcher: &mut backlot_stage::PackDirWatcher,
        tick: TickId,
    ) -> Option<Result<u64, Vec<backlot_stage::PackLoadIssue>>> {
        match watcher.poll_reload()? {
            Ok(loaded) => {
                let dirs = Self::pack_dirs_from_manifests(&loaded);
                let packs = apply_user_overrides(loaded.packs, &self.user_overrides);
                match self.rebuild_vfs_from_packs(&packs, &dirs) {
                    Ok(()) => Some(Ok(self.commit_packs(&packs, tick))),
                    Err(err) => Some(Err(vec![Self::preload_issue(err)])),
                }
            }
            Err(issues) => Some(Err(issues)),
        }
    }

    /// Fault-tolerant hot-reload polling: quarantines broken packs, re-applies `user_overrides`,
    /// reloads `.bclip` libraries per pack, and swaps healthy packs.
    pub fn poll_pack_watcher_quarantined(
        &mut self,
        watcher: &mut backlot_stage::PackDirWatcher,
        tick: TickId,
    ) -> Option<Result<u64, backlot_stage::PackLoadIssue>> {
        let qset = match watcher.poll_reload_quarantined()? {
            Ok(q) => q,
            Err(e) => return Some(Err(e)),
        };
        self.quarantined_packs = qset.quarantined;
        self.log_quarantined_packs(&self.quarantined_packs);
        if !self.quarantined_packs.is_empty() {
            self.push_toast_warning(
                "Pack Quarantined",
                format!(
                    "{} pack(s) quarantined during reload; inspect logs.",
                    self.quarantined_packs.len()
                ),
            );
        }
        #[cfg(feature = "menu")]
        {
            self.discovered_pack_ids = qset
                .loaded
                .packs
                .iter()
                .map(|p| p.pack.id.clone())
                .collect();
        }
        let pack_dirs = Self::pack_dirs_from_manifests(&qset.loaded);
        let filtered = apply_user_overrides(qset.loaded.packs, &self.user_overrides);
        let gen = match self.apply_loaded_packs_with_dirs(&filtered, &pack_dirs, tick) {
            Ok(gen) => gen,
            Err(err) => return Some(Err(Self::preload_issue(err))),
        };
        if let Some(paths) = self.last_backlot_paths.clone() {
            self.load_user_body_profiles_from_dir(&paths.user_dir);
            self.rebuild_runner_body_profiles();
            self.load_loose_clips_from_paths(&paths);
        }
        Some(Ok(gen))
    }

    /// Deterministically abort all active scenes and flush restoration commands before native save/load.
    pub fn prepare_for_save_or_load(&mut self, tick: TickId) -> usize {
        #[cfg(feature = "menu")]
        self.release_bodies();
        self.runner
            .active_scene_ids(&mut self.active_scene_ids_scratch);
        self.abort_scenes_scratch.clear();
        self.abort_scenes_scratch
            .extend_from_slice(&self.active_scene_ids_scratch);
        let mut torn_down = 0usize;
        for i in 0..self.abort_scenes_scratch.len() {
            let sid = self.abort_scenes_scratch[i];
            if self
                .runner
                .abort_scene(&mut self.manifests, sid, &mut self.cmd_scratch)
            {
                torn_down += 1;
                self.dispatch_scene_end_into(sid, tick, true);
            }
        }
        #[cfg(feature = "menu")]
        self.drain_preview_for_save();
        self.runner
            .cancel_all_fading_releases(&mut self.cmd_scratch);
        self.direct_clips
            .stop_all(Some(&mut self.manifests.ledger), &mut self.cmd_scratch);
        self.leases.clear_all(&mut self.cmd_scratch);
        self.flush_pending_and_scratch_commands(tick);
        #[cfg(feature = "menu")]
        self.release_native_meshes();
        #[cfg(feature = "menu")]
        if let Err(reason) = self.remove_test_actor() {
            self.push_toast_warning("Test actor removal pending", reason);
        }
        self.flush_cast_worker();
        self.discard_stale_cast_outputs();
        if torn_down > 0 {
            self.crash_ring
                .push(tick, "save_load_teardown", "backlot-asi");
        }
        torn_down
    }

    /// Makes every vanilla actor that a custom body had hidden visible again, and empties the
    /// in-process custom-mesh queue. Issues natives, so it only works on the script fiber. An
    /// actor Backlot never actually hid gets no native at all.
    fn restore_hidden_vanilla_actors(&mut self) -> Outcome {
        let mut outcome = Outcome::NotNeeded;
        for (&actor, entry) in &mut self.active_custom_bodies {
            if entry.vanilla_hidden {
                if !Self::set_actor_native_visibility(&mut self.bridge, actor, true) {
                    outcome = Outcome::Failed("visibility rejected");
                } else if outcome == Outcome::NotNeeded {
                    outcome = Outcome::Restored;
                }
                entry.vanilla_hidden = false;
            }
        }
        self.clear_custom_meshes(self.last_tick);
        outcome
    }

    fn clear_custom_meshes(&mut self, tick: TickId) {
        if !self.active_custom_bodies.is_empty() {
            self.active_custom_bodies.clear();
            let _ = backlot_native::global_custom_mesh_queue().publish_with(|dst| {
                dst.clear_for_tick(
                    tick,
                    [
                        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
                        1.0,
                    ],
                    [0.0; 3],
                );
            });
        }
    }

    /// Puts the game back the way Backlot found it: ends every scene, flushes the restoration
    /// commands and un-hides vanilla actors. The caller must be on the script fiber, because
    /// off it the bridge rejects every native and the restore silently does nothing.
    pub fn restore_native_state(&mut self, tick: TickId) -> usize {
        let torn_down = self.prepare_for_save_or_load(tick);
        self.restore_hidden_vanilla_actors();
        torn_down
    }

    /// Stops everything Backlot is driving without touching the game. Scenes are aborted in
    /// memory only, and every queued command is discarded instead of executed.
    ///
    /// This is what a safety-gate trip runs: once Online or anti-cheat has been seen, restoring
    /// actors through natives would itself be a write into a protected session. Plugin scene-end
    /// hooks are not dispatched for the same reason.
    pub fn halt_without_native_output(&mut self, tick: TickId) -> usize {
        #[cfg(feature = "menu")]
        self.forget_bodies();
        self.runner
            .active_scene_ids(&mut self.active_scene_ids_scratch);
        self.abort_scenes_scratch.clear();
        self.abort_scenes_scratch
            .extend_from_slice(&self.active_scene_ids_scratch);
        let mut torn_down = 0usize;
        for i in 0..self.abort_scenes_scratch.len() {
            let sid = self.abort_scenes_scratch[i];
            if self
                .runner
                .abort_scene(&mut self.manifests, sid, &mut self.cmd_scratch)
            {
                torn_down += 1;
            }
        }
        #[cfg(feature = "menu")]
        self.reconcile_preview();
        self.runner.clear_fading_releases_silent();
        self.direct_clips
            .stop_all(Some(&mut self.manifests.ledger), &mut self.cmd_scratch);
        self.leases.clear_all(&mut self.cmd_scratch);
        self.cmd_scratch.clear();
        self.pending_init_cmds.clear();
        self.stamped_scratch.clear();
        self.flush_cast_worker();
        self.discard_stale_cast_outputs();
        // Forget hidden vanilla actors so `Drop` does not restore them through a native, and
        // empty the in-process custom-mesh queue so nothing of ours is left to draw.
        self.clear_custom_meshes(tick);
        self.crash_ring
            .push(tick, "safety_gate_halt", "backlot-asi");
        torn_down
    }

    /// Clean up any active scenes and reload persisted cast sidecar and optional alignment nudges after load.
    pub fn recover_after_load(
        &mut self,
        tick: TickId,
        sidecar_path: &Path,
        nudge_path: Option<&Path>,
    ) -> Result<SidecarEnvelope, PersistenceError> {
        self.prepare_for_save_or_load(tick);
        let env = self.load_cast_sidecar(sidecar_path)?;
        self.discard_stale_cast_outputs();
        if let Some(np) = nudge_path {
            match self.load_nudges(np) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.nudges = AlignmentNudgeStore::default();
                }
                Err(e) => return Err(PersistenceError::Io(e)),
            }
        }
        self.crash_ring
            .push(tick, "save_load_recovered", "backlot-asi");
        Ok(env)
    }

    /// Start a loaded scene directly over Studio IPC, resolving bare or `pack:scene` IDs and
    /// auto-binding `[player, focused_or_nearest_npc]` when `actor_handles` is empty.
    pub fn apply_start_scene_ipc(
        &mut self,
        scene_id: &str,
        actor_handles: &[u32],
    ) -> StudioIpcResponse {
        let trimmed = scene_id.trim();
        if trimmed.is_empty() {
            return StudioIpcResponse::ActionAck {
                ok: false,
                message: "StartScene requires a non-empty scene_id".into(),
            };
        }
        let resolved = {
            let snap = self.manifests.current();
            let direct_hash = hash_canonical_str(trimmed);
            snap.scenes
                .get(&direct_hash)
                .map(|s| (direct_hash, s.roles.iter().map(|r| r.slot.clone()).collect::<Vec<_>>()))
                .or_else(|| {
                    snap.scenes
                        .iter()
                        .find(|(_, s)| {
                            s.id.eq_ignore_ascii_case(trimmed)
                                || s.id.ends_with(&format!(":{trimmed}"))
                        })
                        .map(|(&h, s)| (h, s.roles.iter().map(|r| r.slot.clone()).collect::<Vec<_>>()))
                })
        };
        let Some((scene_hash, role_slots)) = resolved else {
            return StudioIpcResponse::ActionAck {
                ok: false,
                message: format!("scene `{trimmed}` not found in loaded manifests"),
            };
        };
        let mut role_bindings = BTreeMap::new();
        if actor_handles.is_empty() {
            if let Some(slot0) = role_slots.first() {
                if let Some(p) = self.resolve_custom_body_actor(1) {
                    role_bindings.insert(slot0.clone(), p);
                }
            }
            if let Some(slot1) = role_slots.get(1) {
                if let Some(t) = self.resolve_custom_body_actor(0) {
                    if !role_bindings.values().any(|&h| h == t) {
                        role_bindings.insert(slot1.clone(), t);
                    }
                }
            }
        } else {
            for (slot, &raw_h) in role_slots.iter().zip(actor_handles.iter()) {
                let h = match raw_h {
                    0 => self.resolve_custom_body_actor(0),
                    1 => self.resolve_custom_body_actor(1),
                    other => self.resolve_custom_body_actor(u64::from(other)),
                };
                if let Some(actor_h) = h {
                    role_bindings.insert(slot.clone(), actor_h);
                }
            }
        }
        if role_bindings.len() < role_slots.len() {
            return StudioIpcResponse::ActionAck {
                ok: false,
                message: format!(
                    "insufficient actors to bind scene `{trimmed}`: bound {}/{} roles",
                    role_bindings.len(),
                    role_slots.len()
                ),
            };
        }
        match self.start_scene(scene_hash, role_bindings.clone(), None) {
            Some(sid) => StudioIpcResponse::ActionAck {
                ok: true,
                message: format!("started scene `{trimmed}` (instance={sid}, roles={role_bindings:?})"),
            },
            None => StudioIpcResponse::ActionAck {
                ok: false,
                message: format!("runner rejected start_scene for `{trimmed}`"),
            },
        }
    }

    /// Stop one active scene by instance ID, or stop all active scenes when `scene_id` is `None`.
    pub fn apply_stop_scene_ipc(&mut self, scene_id: Option<u64>) -> StudioIpcResponse {
        match scene_id {
            Some(sid) => {
                let ok = self.abort_scene(sid);
                StudioIpcResponse::ActionAck {
                    ok,
                    message: if ok {
                        format!("stopped scene instance {sid}")
                    } else {
                        format!("scene instance {sid} is not active")
                    },
                }
            }
            None => {
                self.runner.active_scene_ids(&mut self.active_scene_ids_scratch);
                let sids = self.active_scene_ids_scratch.clone();
                let mut count = 0usize;
                for sid in sids {
                    if self.abort_scene(sid) {
                        count += 1;
                    }
                }
                StudioIpcResponse::ActionAck {
                    ok: true,
                    message: format!("stopped {count} active scene(s)"),
                }
            }
        }
    }

    /// Spawn, poll, query status, or remove the single bench/test actor on the live script fiber
    /// without blocking the fiber.
    pub fn apply_test_actor_ipc(
        &mut self,
        action: &str,
        preset: Option<&str>,
        outfit_preset: Option<i32>,
        distance_m: Option<f32>,
    ) -> StudioIpcResponse {
        if self.safe_mode_active {
            return StudioIpcResponse::TestActorStatus {
                ok: false,
                state: "error".into(),
                handle_raw: None,
                handle_gen: None,
                preset: self.ipc_test_actor_preset.clone(),
                message: "safe mode active".into(),
            };
        }
        match action.trim().to_ascii_lowercase().as_str() {
            "spawn" => {
                if self.runner.active_count() != 0
                    || self.runner.active_fading_release_count() != 0
                {
                    return StudioIpcResponse::TestActorStatus {
                        ok: false,
                        state: "error".into(),
                        handle_raw: None,
                        handle_gen: None,
                        preset: self.ipc_test_actor_preset.clone(),
                        message: "Stop scene first".into(),
                    };
                }
                let preset_id = preset
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("female_default")
                    .to_string();
                let spec = backlot_bridge::TestActorPreset {
                    preset_id: preset_id.clone(),
                    outfit_preset: outfit_preset.unwrap_or(0),
                    distance_m: distance_m
                        .unwrap_or(backlot_bridge::TEST_ACTOR_DEFAULT_DISTANCE_M),
                    lock_player_stage: false,
                };
                match self
                    .bridge
                    .test_actor(backlot_bridge::TestActorCommand::SpawnPreset(spec))
                {
                    Ok(backlot_bridge::TestActorStatus::Ready(handle)) => {
                        self.ipc_test_actor_preset = Some(preset_id.clone());
                        StudioIpcResponse::TestActorStatus {
                            ok: true,
                            state: "ready".into(),
                            handle_raw: Some(handle.raw),
                            handle_gen: Some(handle.gen),
                            preset: Some(preset_id),
                            message: format!("test actor #{} ready", handle.raw),
                        }
                    }
                    Ok(backlot_bridge::TestActorStatus::Loading) => {
                        self.ipc_test_actor_preset = Some(preset_id.clone());
                        StudioIpcResponse::TestActorStatus {
                            ok: true,
                            state: "loading".into(),
                            handle_raw: None,
                            handle_gen: None,
                            preset: Some(preset_id),
                            message: "test actor model loading".into(),
                        }
                    }
                    Ok(backlot_bridge::TestActorStatus::Empty) => {
                        self.ipc_test_actor_preset = None;
                        StudioIpcResponse::TestActorStatus {
                            ok: false,
                            state: "empty".into(),
                            handle_raw: None,
                            handle_gen: None,
                            preset: None,
                            message: "spawn returned empty".into(),
                        }
                    }
                    Err(reason) => StudioIpcResponse::TestActorStatus {
                        ok: false,
                        state: "error".into(),
                        handle_raw: None,
                        handle_gen: None,
                        preset: self.ipc_test_actor_preset.clone(),
                        message: reason.into(),
                    },
                }
            }
            "poll" | "status" => match self.bridge.test_actor(backlot_bridge::TestActorCommand::Poll)
            {
                Ok(backlot_bridge::TestActorStatus::Ready(handle)) => {
                    StudioIpcResponse::TestActorStatus {
                        ok: true,
                        state: "ready".into(),
                        handle_raw: Some(handle.raw),
                        handle_gen: Some(handle.gen),
                        preset: self.ipc_test_actor_preset.clone(),
                        message: format!("test actor #{} ready", handle.raw),
                    }
                }
                Ok(backlot_bridge::TestActorStatus::Loading) => {
                    StudioIpcResponse::TestActorStatus {
                        ok: true,
                        state: "loading".into(),
                        handle_raw: None,
                        handle_gen: None,
                        preset: self.ipc_test_actor_preset.clone(),
                        message: "test actor loading".into(),
                    }
                }
                Ok(backlot_bridge::TestActorStatus::Empty) => {
                    self.ipc_test_actor_preset = None;
                    StudioIpcResponse::TestActorStatus {
                        ok: true,
                        state: "empty".into(),
                        handle_raw: None,
                        handle_gen: None,
                        preset: None,
                        message: "no active test actor".into(),
                    }
                }
                Err(reason) => StudioIpcResponse::TestActorStatus {
                    ok: false,
                    state: "error".into(),
                    handle_raw: None,
                    handle_gen: None,
                    preset: self.ipc_test_actor_preset.clone(),
                    message: reason.into(),
                },
            },
            "remove" => {
                if self.runner.active_count() != 0
                    || self.runner.active_fading_release_count() != 0
                {
                    return StudioIpcResponse::TestActorStatus {
                        ok: false,
                        state: "error".into(),
                        handle_raw: None,
                        handle_gen: None,
                        preset: self.ipc_test_actor_preset.clone(),
                        message: "Stop scene first".into(),
                    };
                }
                #[cfg(feature = "menu")]
                if self.has_test_actor() {
                    return match self.remove_test_actor() {
                        Ok(()) => {
                            self.ipc_test_actor_preset = None;
                            StudioIpcResponse::TestActorStatus {
                                ok: true,
                                state: "empty".into(),
                                handle_raw: None,
                                handle_gen: None,
                                preset: None,
                                message: "test actor removed".into(),
                            }
                        }
                        Err(reason) => StudioIpcResponse::TestActorStatus {
                            ok: false,
                            state: "error".into(),
                            handle_raw: None,
                            handle_gen: None,
                            preset: self.ipc_test_actor_preset.clone(),
                            message: reason.into(),
                        },
                    };
                }
                match self
                    .bridge
                    .test_actor(backlot_bridge::TestActorCommand::Remove)
                {
                    Ok(backlot_bridge::TestActorStatus::Empty) => {
                        self.ipc_test_actor_preset = None;
                        StudioIpcResponse::TestActorStatus {
                            ok: true,
                            state: "empty".into(),
                            handle_raw: None,
                            handle_gen: None,
                            preset: None,
                            message: "test actor removed".into(),
                        }
                    }
                    Ok(backlot_bridge::TestActorStatus::Loading) => {
                        StudioIpcResponse::TestActorStatus {
                            ok: false,
                            state: "loading".into(),
                            handle_raw: None,
                            handle_gen: None,
                            preset: self.ipc_test_actor_preset.clone(),
                            message: "test actor removal pending".into(),
                        }
                    }
                    Ok(backlot_bridge::TestActorStatus::Ready(handle)) => {
                        StudioIpcResponse::TestActorStatus {
                            ok: false,
                            state: "ready".into(),
                            handle_raw: Some(handle.raw),
                            handle_gen: Some(handle.gen),
                            preset: self.ipc_test_actor_preset.clone(),
                            message: "test actor removal pending".into(),
                        }
                    }
                    Err(reason) => StudioIpcResponse::TestActorStatus {
                        ok: false,
                        state: "error".into(),
                        handle_raw: None,
                        handle_gen: None,
                        preset: self.ipc_test_actor_preset.clone(),
                        message: reason.into(),
                    },
                }
            }
            other => StudioIpcResponse::Error {
                message: format!(
                    "unknown test_actor action `{other}` (expected spawn, poll, remove, or status)"
                ),
            },
        }
    }

    /// Capture or restore a deterministic player stage anchor on the live script fiber.
    pub fn apply_reset_bench_stage_ipc(
        &mut self,
        anchor_pos: Option<[f32; 3]>,
        anchor_heading_deg: Option<f32>,
    ) -> StudioIpcResponse {
        if self.safe_mode_active {
            return StudioIpcResponse::BenchStageStatus {
                ok: false,
                anchor_pos: None,
                anchor_heading_deg: None,
                message: "safe mode active".into(),
            };
        }
        if self.runner.active_count() != 0 || self.runner.active_fading_release_count() != 0 {
            return StudioIpcResponse::BenchStageStatus {
                ok: false,
                anchor_pos: None,
                anchor_heading_deg: None,
                message: "Stop scene first".into(),
            };
        }
        match self
            .bridge
            .reset_bench_stage(anchor_pos, anchor_heading_deg)
        {
            Ok(anchor) => StudioIpcResponse::BenchStageStatus {
                ok: true,
                anchor_pos: Some(anchor.pos),
                anchor_heading_deg: Some(anchor.heading_deg),
                message: format!(
                    "stage anchored at [{:.2}, {:.2}, {:.2}] heading {:.1} deg",
                    anchor.pos[0], anchor.pos[1], anchor.pos[2], anchor.heading_deg
                ),
            },
            Err(reason) => StudioIpcResponse::BenchStageStatus {
                ok: false,
                anchor_pos: None,
                anchor_heading_deg: None,
                message: reason.into(),
            },
        }
    }

    fn resolve_ipc_scene_id(&mut self, scene_id: Option<u64>) -> Result<SceneInstanceId, String> {
        if let Some(sid) = scene_id {
            if self.runner.scene_phase(sid).is_some() {
                return Ok(sid);
            }
            return Err(format!("scene instance {sid} is not active"));
        }
        self.runner.active_scene_ids(&mut self.active_scene_ids_scratch);
        self.active_scene_ids_scratch
            .first()
            .copied()
            .ok_or_else(|| "no active scene running".to_string())
    }

    fn resolve_ipc_actor_for_touch(&self, actor_handle: u32) -> Result<EntityHandle, String> {
        let req = match actor_handle {
            0 => 0u64,
            1 => 1u64,
            other => u64::from(other),
        };
        self.resolve_custom_body_actor(req)
            .ok_or_else(|| format!("actor handle {actor_handle} could not be resolved"))
    }

    /// Apply or clear a controlled Stage-1 pre-expression (`crFrame`) test pose for Spike 0.2
    /// `.yed` helper-bone transfer function measurements (zero Stage-2 IK).
    pub fn apply_pre_expr_test_pose_ipc(
        &mut self,
        actor_raw: u32,
        bones: &[backlot_bridge::PreExprTestBone],
        additive: bool,
        clear: bool,
    ) -> StudioIpcResponse {
        let actor = if actor_raw == 0 {
            if self.main_snapshot.player_handle.is_valid() {
                Ok(self.main_snapshot.player_handle)
            } else {
                self.resolve_ipc_actor_for_touch(1)
            }
        } else {
            self.resolve_ipc_actor_for_touch(actor_raw)
        };
        let actor = match actor {
            Ok(a) => a,
            Err(message) => return StudioIpcResponse::ActionAck { ok: false, message },
        };
        let clip_hash = backlot_bridge::hash_canonical_str("__backlot_spike02_pre_expr:clip");
        let bone_mask = backlot_bridge::hash_canonical_str("__backlot_spike02_pre_expr");
        let (weight, overrides) = if clear || bones.is_empty() {
            (0.0f32, Vec::new())
        } else {
            let mut ovs = Vec::with_capacity(bones.len());
            for b in bones {
                let id = resolve_bone_id(&b.bone_name);
                // Intrinsic/extrinsic XYZ Euler -> unit quaternion `[x, y, z, w]`.
                let (sx, cx) = (0.5 * b.euler_xyz_deg[0].to_radians()).sin_cos();
                let (sy, cy) = (0.5 * b.euler_xyz_deg[1].to_radians()).sin_cos();
                let (sz, cz) = (0.5 * b.euler_xyz_deg[2].to_radians()).sin_cos();
                let qx = sx * cy * cz + cx * sy * sz;
                let qy = cx * sy * cz - sx * cy * sz;
                let qz = cx * cy * sz + sx * sy * cz;
                let qw = cx * cy * cz - sx * sy * sz;
                let norm = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt().max(1e-8);
                ovs.push(BonePoseOverride::new(
                    id,
                    None,
                    Some([qx / norm, qy / norm, qz / norm, qw / norm]),
                    1.0,
                ));
            }
            (1.0f32, ovs)
        };
        let n = overrides.len();
        let cmd = StampedCommand {
            issued_tick: self.last_tick.saturating_add(1),
            command: SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight,
                overrides,
            },
        };
        let failed = self
            .bridge
            .execute_commands(self.last_tick.saturating_add(1), &[cmd]);
        StudioIpcResponse::ActionAck {
            ok: failed == 0,
            message: if clear || n == 0 {
                format!("cleared pre-expression test pose on actor {}", actor.raw)
            } else {
                format!(
                    "applied {n} pre-expression test bone override(s) on actor {} (additive={additive})",
                    actor.raw
                )
            },
        }
    }

    /// Apply a Direct Touch grab/update/release request received over IPC.
    pub fn apply_direct_touch_grab_ipc(
        &mut self,
        scene_id: Option<u64>,
        actor_handle: u32,
        bone_name: &str,
        target_world: [f32; 3],
        stiffness_scale: Option<f32>,
        release: bool,
    ) -> StudioIpcResponse {
        let sid = match self.resolve_ipc_scene_id(scene_id) {
            Ok(s) => s,
            Err(message) => return StudioIpcResponse::ActionAck { ok: false, message },
        };
        let actor = match self.resolve_ipc_actor_for_touch(actor_handle) {
            Ok(a) => a,
            Err(message) => return StudioIpcResponse::ActionAck { ok: false, message },
        };
        if bone_name.trim().is_empty() {
            return StudioIpcResponse::ActionAck {
                ok: false,
                message: "direct-touch requires non-empty bone_name".into(),
            };
        }
        let bone_id = resolve_bone_id(bone_name);
        if release {
            let ok = self.runner.release_direct_touch_grab(sid, actor, bone_id);
            return StudioIpcResponse::ActionAck {
                ok,
                message: if ok {
                    format!("released direct-touch grab on {actor:?} bone `{bone_name}`")
                } else {
                    format!("no active grab on {actor:?} bone `{bone_name}`")
                },
            };
        }
        let ok = self.runner.set_direct_touch_grab(
            sid,
            actor,
            bone_id,
            target_world,
            stiffness_scale.unwrap_or(1.0),
        );
        StudioIpcResponse::ActionAck {
            ok,
            message: format!("direct-touch grab active on {actor:?} bone `{bone_name}` -> {target_world:?}"),
        }
    }

    /// Apply a Direct Touch impulse injection request received over IPC.
    pub fn apply_direct_touch_impulse_ipc(
        &mut self,
        scene_id: Option<u64>,
        actor_handle: u32,
        bone_name: &str,
        impulse_ns: [f32; 3],
    ) -> StudioIpcResponse {
        let sid = match self.resolve_ipc_scene_id(scene_id) {
            Ok(s) => s,
            Err(message) => return StudioIpcResponse::ActionAck { ok: false, message },
        };
        let actor = match self.resolve_ipc_actor_for_touch(actor_handle) {
            Ok(a) => a,
            Err(message) => return StudioIpcResponse::ActionAck { ok: false, message },
        };
        if bone_name.trim().is_empty() {
            return StudioIpcResponse::ActionAck {
                ok: false,
                message: "direct-touch impulse requires non-empty bone_name".into(),
            };
        }
        let ok = self.runner.inject_direct_touch_impulse(
            sid,
            actor,
            resolve_bone_id(bone_name),
            impulse_ns,
        );
        StudioIpcResponse::ActionAck {
            ok,
            message: if ok {
                format!("injected impulse {impulse_ns:?} N*s on {actor:?} `{bone_name}`")
            } else {
                "ignored zero/invalid impulse".into()
            },
        }
    }

    /// Apply an XPBD tether upsert/remove request received over IPC.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_xpbd_tether_ipc(
        &mut self,
        scene_id: Option<u64>,
        tether_id: u64,
        actor_handle: u32,
        bone_name: &str,
        anchor_world: [f32; 3],
        max_length_m: f32,
        compliance: f32,
        remove: bool,
    ) -> StudioIpcResponse {
        let sid = match self.resolve_ipc_scene_id(scene_id) {
            Ok(s) => s,
            Err(message) => return StudioIpcResponse::ActionAck { ok: false, message },
        };
        if remove {
            let ok = self.runner.remove_xpbd_tether(sid, tether_id);
            return StudioIpcResponse::ActionAck {
                ok,
                message: if ok {
                    format!("removed XPBD tether {tether_id} from scene {sid}")
                } else {
                    format!("XPBD tether {tether_id} not found in scene {sid}")
                },
            };
        }
        let actor = match self.resolve_ipc_actor_for_touch(actor_handle) {
            Ok(a) => a,
            Err(message) => return StudioIpcResponse::ActionAck { ok: false, message },
        };
        if bone_name.trim().is_empty() {
            return StudioIpcResponse::ActionAck {
                ok: false,
                message: "XPBD tether requires non-empty bone_name".into(),
            };
        }
        let ok = self.runner.upsert_xpbd_tether(
            sid,
            XpbdTetherConstraint {
                id: tether_id,
                endpoint_a: TetherEndpoint::world_point(anchor_world),
                endpoint_b: TetherEndpoint::ActorBone {
                    actor,
                    bone_id: resolve_bone_id(bone_name),
                    inv_mass: 1.0,
                },
                max_length_m: max_length_m.max(0.0),
                compliance: compliance.max(0.0),
                unilateral_slack: true,
                visual_rope_slot: None,
            },
        );
        StudioIpcResponse::ActionAck {
            ok,
            message: format!("upserted XPBD tether {tether_id} on {actor:?} `{bone_name}` (L={max_length_m:.2}m)"),
        }
    }

    fn resolve_composer_roles(&self, filter: &[String]) -> BTreeMap<String, EntityHandle> {
        let mut active_ids = Vec::new();
        self.runner.active_scene_ids(&mut active_ids);
        let mut out = BTreeMap::new();
        if let Some(&sid) = active_ids.first() {
            if let Some(info) = self.runner.active_scene_info(sid) {
                for (role, handle) in info.role_bindings {
                    if filter.is_empty() || filter.iter().any(|r| r == &role) {
                        out.insert(role, handle);
                    }
                }
                return out;
            }
        }
        if !filter.is_empty() {
            for (idx, role) in filter.iter().take(4).enumerate() {
                if let Some(a) = self.main_snapshot.actors.get(idx) {
                    out.insert(role.clone(), a.handle);
                }
            }
        } else {
            for (idx, a) in self.main_snapshot.actors.iter().take(4).enumerate() {
                out.insert(format!("actor_{idx}"), a.handle);
            }
        }
        out
    }

    /// Execute an in-engine Live Pose & Spline Composer command (`start|keyframe|delete_keyframe|scrub|export|stop`).
    pub fn apply_pose_composer_ipc(
        &mut self,
        req: &ipc_server::PendingPoseComposer,
    ) -> StudioIpcResponse {
        match req.action.as_str() {
            "start" => {
                let clip_id = req
                    .clip_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("composed_clip");
                let pack_id = req
                    .pack_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("backlot.composed");
                let fps = req.fps.unwrap_or(30).clamp(1, 240);
                let looping = req.looping.unwrap_or(true);
                self.pose_composer = Some(backlot_stage::PoseComposerSession::new(
                    clip_id, pack_id, fps, looping,
                ));
                StudioIpcResponse::ActionAck {
                    ok: true,
                    message: format!(
                        "started PoseComposer session `{clip_id}` (pack `{pack_id}`, {fps} fps, looping={looping})"
                    ),
                }
            }
            "stop" => {
                let had = self.pose_composer.take().is_some();
                StudioIpcResponse::ActionAck {
                    ok: true,
                    message: if had {
                        "stopped active PoseComposer session".into()
                    } else {
                        "no active PoseComposer session".into()
                    },
                }
            }
            "keyframe" => {
                let roles_map = self.resolve_composer_roles(&req.roles);
                if roles_map.is_empty() {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: "PoseComposer keyframe found no actors in active scene or WorldSnapshot".into(),
                    };
                }
                let Some(session) = self.pose_composer.as_mut() else {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: "no active PoseComposer session; run `compose start` first".into(),
                    };
                };
                let time_sec = req.time_sec.unwrap_or(session.scrub_time_sec);
                let mut roles = BTreeMap::new();
                for (role, handle) in &roles_map {
                    if let Some(a) = self.main_snapshot.actors.iter().find(|a| a.handle == *handle) {
                        roles.insert(
                            role.clone(),
                            backlot_stage::capture_actor_local_poses(a, &self.main_snapshot),
                        );
                    }
                }
                if roles.is_empty() {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: "resolved composer actors missing from current WorldSnapshot".into(),
                    };
                }
                let captured_roles = roles.len();
                let kf = backlot_stage::PoseComposerKeyframe {
                    time_sec,
                    roles,
                    props: Vec::new(),
                };
                match session.set_keyframe(kf) {
                    Ok(()) => StudioIpcResponse::ActionAck {
                        ok: true,
                        message: format!(
                            "captured PoseComposer keyframe at t={time_sec:.3}s ({captured_roles} role(s), total={})",
                            session.keyframes.len()
                        ),
                    },
                    Err(e) => StudioIpcResponse::ActionAck { ok: false, message: e },
                }
            }
            "delete_keyframe" => {
                let Some(session) = self.pose_composer.as_mut() else {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: "no active PoseComposer session".into(),
                    };
                };
                let t = req.time_sec.unwrap_or(session.scrub_time_sec);
                let ok = session.delete_keyframe(t);
                StudioIpcResponse::ActionAck {
                    ok,
                    message: if ok {
                        format!("deleted keyframe near t={t:.3}s")
                    } else {
                        format!("no keyframe near t={t:.3}s")
                    },
                }
            }
            "scrub" => {
                let roles_map = self.resolve_composer_roles(&req.roles);
                let Some(session) = self.pose_composer.as_mut() else {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: "no active PoseComposer session".into(),
                    };
                };
                let t = req.time_sec.unwrap_or(session.scrub_time_sec);
                if !t.is_finite() || t < 0.0 {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: format!("invalid scrub time_sec {t}"),
                    };
                }
                session.scrub_time_sec = t;
                let mut applied_roles = 0usize;
                for role in session.role_names() {
                    let Some(&actor) = roles_map.get(&role) else {
                        continue;
                    };
                    let pose = session.sample_role_pose(&role, t);
                    if pose.is_empty() {
                        continue;
                    }
                    let overrides: Vec<BonePoseOverride> = pose
                        .into_iter()
                        .map(|(bone_id, bp)| BonePoseOverride {
                            bone_id,
                            local_translation: (bone_id == SKEL_PELVIS).then_some(bp.local_pos),
                            local_rotation: Some(bp.local_rot),
                            local_scale: None,
                            weight: 1.0,
                        })
                        .collect();
                    self.pending_init_cmds
                        .push(SceneCommand::ApplyBonePoseOverrides {
                            actor,
                            clip_hash: hash_canonical_str(&format!(
                                "composer:{}:{role}",
                                session.clip_id
                            )),
                            bone_mask: hash_canonical_str("composer_full"),
                            additive: false,
                            weight: 1.0,
                            overrides,
                        });
                    applied_roles += 1;
                }
                StudioIpcResponse::ActionAck {
                    ok: true,
                    message: format!(
                        "scrubbed PoseComposer to t={t:.3}s across {applied_roles} role(s)"
                    ),
                }
            }
            "export" => {
                let roles_map = self.resolve_composer_roles(&req.roles);
                let Some(session) = self.pose_composer.as_ref() else {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: "no active PoseComposer session".into(),
                    };
                };
                let role_names = session.role_names();
                if role_names.is_empty() {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: "PoseComposer has no recorded keyframes to export".into(),
                    };
                }
                let out_dir = std::path::PathBuf::from(
                    req.out_dir
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("exports/composer"),
                );
                let clips_dir = out_dir.join("clips");
                if let Err(e) = std::fs::create_dir_all(&clips_dir) {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: format!("failed creating `{}`: {e}", clips_dir.display()),
                    };
                }
                let mut manifest_roles = Vec::with_capacity(role_names.len());
                for role in &role_names {
                    let pelvis_mm = roles_map
                        .get(role)
                        .and_then(|&h| self.main_snapshot.actors.iter().find(|a| a.handle == h))
                        .and_then(|a| {
                            self.main_snapshot
                                .bones_for(a)
                                .iter()
                                .find(|(bid, _)| *bid == SKEL_PELVIS)
                                .map(|(_, tf)| {
                                    ((tf.position[2] - a.root.position[2]) * 1000.0)
                                        .round()
                                        .clamp(300.0, 2000.0) as u16
                                })
                        })
                        .unwrap_or(950);
                    let bclip = match session.export_role_bclip(role, pelvis_mm) {
                        Ok(c) => c,
                        Err(e) => {
                            return StudioIpcResponse::ActionAck {
                                ok: false,
                                message: format!("failed exporting role `{role}`: {e}"),
                            };
                        }
                    };
                    let bytes = match bclip.try_to_bytes() {
                        Ok(b) => b,
                        Err(e) => {
                            return StudioIpcResponse::ActionAck {
                                ok: false,
                                message: format!("failed encoding `.bclip` for `{role}`: {e}"),
                            };
                        }
                    };
                    let rel = format!("clips/{}_{role}.bclip", session.clip_id);
                    if let Err(e) = write_file_atomic_with_backup(&out_dir.join(&rel), &bytes) {
                        return StudioIpcResponse::ActionAck {
                            ok: false,
                            message: format!("failed writing `{rel}`: {e}"),
                        };
                    }
                    manifest_roles.push((role.clone(), rel));
                }

                let manifest_toml = session.export_manifest_toml(&manifest_roles);
                if let Err(e) =
                    write_file_atomic_with_backup(&out_dir.join("manifest.toml"), manifest_toml.as_bytes())
                {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: format!("failed writing manifest.toml: {e}"),
                    };
                }

                let composer_json = match session.export_blender_roundtrip_json() {
                    Ok(j) => j,
                    Err(e) => {
                        return StudioIpcResponse::ActionAck {
                            ok: false,
                            message: format!("failed serializing `.composer.json`: {e}"),
                        };
                    }
                };
                if let Err(e) = write_file_atomic_with_backup(
                    &out_dir.join(format!("{}.composer.json", session.clip_id)),
                    composer_json.as_bytes(),
                ) {
                    return StudioIpcResponse::ActionAck {
                        ok: false,
                        message: format!("failed writing `.composer.json`: {e}"),
                    };
                }

                StudioIpcResponse::ActionAck {
                    ok: true,
                    message: format!(
                        "exported {} role `.bclip`(s) + `manifest.toml` + `{}.composer.json` to `{}`",
                        manifest_roles.len(),
                        session.clip_id,
                        out_dir.display()
                    ),
                }
            }
            other => StudioIpcResponse::ActionAck {
                ok: false,
                message: format!("unsupported PoseComposer action `{other}`"),
            },
        }
    }

    pub fn start_scene(
        &mut self,
        scene_hash: InternedId,
        role_bindings: BTreeMap<String, EntityHandle>,
        anchor_id: Option<u64>,
    ) -> Option<SceneInstanceId> {
        #[cfg(feature = "menu")]
        self.dress_before_scene().ok()?;
        let sid = self.runner.start_scene(
            &mut self.manifests,
            scene_hash,
            role_bindings,
            anchor_id,
            &mut self.pending_init_cmds,
        )?;
        self.dispatch_scene_start(sid, scene_hash)
    }

    fn dispatch_scene_start(
        &mut self,
        sid: SceneInstanceId,
        scene_hash: InternedId,
    ) -> Option<SceneInstanceId> {
        let ev = HookEvent::new(HookKind::OnSceneStart, self.last_tick, sid, 0, scene_hash);
        let _ = self.dispatch_hook_into(&ev, false);
        if self.runner.scene_phase(sid).is_some() {
            Some(sid)
        } else {
            None
        }
    }

    pub fn abort_scene(&mut self, instance_id: SceneInstanceId) -> bool {
        #[cfg(feature = "menu")]
        let verified = self.preview_cast_verified(instance_id);
        #[cfg(not(feature = "menu"))]
        let verified = true;
        let removed = self.runner.abort_scene_with_world(
            &mut self.manifests,
            instance_id,
            verified.then_some(&self.main_snapshot),
            &mut self.pending_init_cmds,
        );
        if removed {
            self.dispatch_scene_end_into(instance_id, self.last_tick, false);
        }
        removed
    }

    pub fn dispatch_hook(&mut self, event: &HookEvent) -> Result<HookResult, SdkStatus> {
        self.dispatch_hook_into(event, false)
    }

    fn refresh_corridor_telemetry(
        runner: &SceneRunner,
        scene_ids: &mut Vec<SceneInstanceId>,
        out: &mut BTreeMap<(SceneInstanceId, String), CorridorTelemetrySnapshot>,
    ) {
        out.clear();
        runner.active_scene_ids(scene_ids);
        for &sid in scene_ids.iter() {
            for (socket_id, tel) in runner.all_corridor_telemetry(sid) {
                out.insert(
                    (sid, socket_id),
                    CorridorTelemetrySnapshot {
                        depth_m: tel.depth_m,
                        normalized_depth: tel.normalized_depth,
                        radial_offset_m: tel.radial_offset_m,
                        radial_strain: tel.radial_strain,
                        axial_velocity_mps: tel.axial_velocity_mps,
                        entry_contact: tel.entry_contact,
                    },
                );
            }
        }
    }

    fn write_common_query_fields(
        snap: &WorldSnapshot,
        active_direct: Vec<(EntityHandle, String)>,
        active_payload: u64,
        tick: TickId,
        delta_sec: f32,
        live_capabilities: CapabilitySet,
        qs: &mut HookQueryState,
    ) {
        qs.live_capabilities = Some(live_capabilities);
        qs.world_tick = tick;
        qs.game_clock_sec = snap.game_clock_sec;
        qs.delta_sec = delta_sec;
        qs.player_handle = if snap.player_handle.is_valid() {
            pack_opaque_handle(snap.player_handle.raw, snap.player_handle.gen)
        } else {
            0
        };
        qs.lock_on_target = snap
            .lock_on_target
            .map_or(0, |h| pack_opaque_handle(h.raw, h.gen));
        qs.wanted_level = snap.wanted_level;
        qs.world_reputation = snap.world_reputation;
        let env = snap.environment;
        qs.environment = backlot_sdk::EnvironmentQuerySnapshot {
            weather_hash: if env.weather_hash != 0 {
                env.weather_hash
            } else {
                snap.weather_hash
            },
            precipitation_norm: env.precipitation_norm,
            wetness_norm: env.wetness_norm,
            time_of_day_sec: if env.time_of_day_sec != 0 {
                env.time_of_day_sec
            } else {
                snap.time_of_day_sec
            },
            ambient_light_norm: env.ambient_light_norm,
            interior_id: if env.interior_id != 0 {
                env.interior_id
            } else {
                snap.interior_id
            },
            ground_material_hash: env.ground_material_hash,
        };
        qs.police_bolo = PoliceBoloQuery {
            active: snap.police_bolo.active,
            described_wearables: snap.police_bolo.described_wearables.bits(),
            recognition_confidence: snap.police_bolo.recognition_confidence,
        };
        qs.active_direct_clips.clear();
        for (actor, clip_ref) in active_direct {
            qs.active_direct_clips
                .insert(pack_opaque_handle(actor.raw, actor.gen), clip_ref);
        }
        qs.event_payload_hash = active_payload;
    }

    fn refresh_full_hook_query_state(&mut self, tick: TickId, delta_sec: f32) {
        self.hook_query_full_rebuilds = self.hook_query_full_rebuilds.saturating_add(1);
        let snap = self.manifests.current();
        let active_direct = self.direct_clips.active_clip_refs();
        let live_capabilities = self.bridge.capabilities().live;
        let qs = Arc::make_mut(&mut self.cached_hook_query_state);

        Self::write_common_query_fields(
            &self.main_snapshot,
            active_direct,
            self.active_custom_event_payload_hash,
            tick,
            delta_sec,
            live_capabilities,
            qs,
        );

        qs.scenes.clear();
        qs.scenes.extend(
            snap.query_scenes(&backlot_stage::SceneCatalogQuery::default())
                .into_iter()
                .map(|e| SceneCatalogItem {
                    full_id: e.full_id,
                    scene_hash: e.scene_hash,
                    pack_id: e.pack_id,
                    display_name: e.display_name,
                    tags: e.tags,
                    role_count: e.role_count,
                    allowed_anchors: e.allowed_anchors,
                }),
        );

        qs.vehicles.clear();
        qs.vehicles
            .extend(self.main_snapshot.vehicles.iter().map(|v| VehicleQuerySnapshot {
                handle: pack_opaque_handle(v.handle.raw, v.handle.gen),
                model_hash: v.model_hash,
                class_hash: v.class_hash,
                seat_count: v.seat_count,
                occupant_count: v.occupants.len(),
                pos_xyz: v.root.position,
                engine_running: v.engine_running,
                locked: v.locked,
            }));

        qs.plugin_data.clone_from(self.cached_cast_view.plugin_data());
        qs.actors.clear();
        qs.actor_wearables.clear();
        qs.entity_tags.clear();
        qs.layer_traces.clear();
        qs.core_meters.clear();
        qs.custom_meters.clear();
        Self::refresh_corridor_telemetry(
            &self.runner,
            &mut self.active_scene_ids_scratch,
            &mut qs.corridor_telemetry,
        );
        qs.garment_states.clone_from(&self.garment_states);
        qs.text_prompt_results.clone_from(&self.text_prompt_results);
        #[cfg(feature = "menu")]
        {
            qs.menu_values = self.menu_host.export_item_values();
        }

        for actor in &self.main_snapshot.actors {
            let opaque = pack_opaque_handle(actor.handle.raw, actor.handle.gen);
            qs.actors.insert(
                opaque,
                ActorQuerySnapshot {
                    actor_handle: opaque,
                    health_norm: actor.health_norm,
                    stamina_norm: actor.stamina_norm,
                    in_scene: u32::from(self.runner.is_actor_in_scene(actor.handle)),
                    flags: actor.flags.bits(),
                    region_hash: self.main_snapshot.venue_tag,
                    pos_xyz: actor.root.position,
                    _pad: 0,
                },
            );
            let bolo_match = self
                .main_snapshot
                .police_bolo
                .compute_recognition_match(actor.wearables, actor.outfit_hash);
            qs.actor_wearables.insert(
                opaque,
                ActorWearableSnapshot {
                    wearables_bits: actor.wearables.bits(),
                    outfit_hash: actor.outfit_hash,
                    bolo_match,
                },
            );
            let tags_src = self
                .layer_runner
                .tags_for_actor(actor.handle)
                .cloned()
                .unwrap_or_else(|| evaluate_actor_distributions(&snap, &self.main_snapshot, actor));
            qs.entity_tags.insert(
                opaque,
                tags_src
                    .tags
                    .into_iter()
                    .map(|t| EntityTagEntry {
                        tag: t.tag,
                        pack_id: t.pack_id,
                        rule_id: t.rule_id,
                    })
                    .collect(),
            );
            if let Some(tr) = self.layer_runner.trace_for_actor(actor.handle) {
                qs.layer_traces.insert(
                    opaque,
                    tr.candidates
                        .iter()
                        .map(|c| LayerTraceSummary {
                            pack_id: c.pack_id.clone(),
                            layer_id: c.layer_id.clone(),
                            slot: format!("{:?}", c.slot),
                            priority: c.priority,
                            matched: c.matched,
                            selected: c.selected,
                            reason: c.condition_trace.detail.clone(),
                        })
                        .collect(),
                );
            }
            if let Some(core) = self.cached_cast_view.core_meters_for_handle(actor.handle) {
                qs.core_meters.insert(opaque, core);
            }
            for (k_hash, val) in self.cached_cast_view.custom_meters_for_handle(actor.handle) {
                qs.custom_meters.insert((opaque, k_hash), val);
            }
        }
        self.hook_query_initialized = true;
        self.hook_query_cold_dirty = false;
    }

    /// Lightweight hot-path refresh for high-frequency hooks (`OnTickSim`, `OnFrame`):
    /// updates only per-frame fields and live actor snapshots in place without cloning
    /// cold scene catalogs, entity tags, layer traces, or plugin save data.
    fn refresh_hot_hook_query_state(&mut self, tick: TickId, delta_sec: f32) {
        if !self.hook_query_initialized || self.hook_query_cold_dirty {
            self.refresh_full_hook_query_state(tick, delta_sec);
            return;
        }
        self.hook_query_hot_refreshes = self.hook_query_hot_refreshes.saturating_add(1);
        let active_direct = self.direct_clips.active_clip_refs();
        let active_payload = self.active_custom_event_payload_hash;
        let live_capabilities = self.bridge.capabilities().live;
        let qs = Arc::make_mut(&mut self.cached_hook_query_state);
        Self::write_common_query_fields(
            &self.main_snapshot,
            active_direct,
            active_payload,
            tick,
            delta_sec,
            live_capabilities,
            qs,
        );

        self.hot_actor_handles_scratch.clear();
        for actor in &self.main_snapshot.actors {
            let opaque = pack_opaque_handle(actor.handle.raw, actor.handle.gen);
            self.hot_actor_handles_scratch.push(opaque);
            let snap = ActorQuerySnapshot {
                actor_handle: opaque,
                health_norm: actor.health_norm,
                stamina_norm: actor.stamina_norm,
                in_scene: u32::from(self.runner.is_actor_in_scene(actor.handle)),
                flags: actor.flags.bits(),
                region_hash: self.main_snapshot.venue_tag,
                pos_xyz: actor.root.position,
                _pad: 0,
            };
            if let Some(existing) = qs.actors.get_mut(&opaque) {
                *existing = snap;
            } else {
                qs.actors.insert(opaque, snap);
            }
        }
        if qs.actors.len() != self.hot_actor_handles_scratch.len() {
            let live = &self.hot_actor_handles_scratch;
            qs.actors.retain(|handle, _| live.contains(handle));
        }
        Self::refresh_corridor_telemetry(
            &self.runner,
            &mut self.active_scene_ids_scratch,
            &mut qs.corridor_telemetry,
        );
        qs.garment_states.clone_from(&self.garment_states);
    }

    fn current_player_opaque(&self) -> u64 {
        if self.main_snapshot.player_handle.is_valid() {
            pack_opaque_handle(
                self.main_snapshot.player_handle.raw,
                self.main_snapshot.player_handle.gen,
            )
        } else {
            0
        }
    }

    fn actor_opaque_by_seed(&self, actor_seed: u64) -> u64 {
        self.main_snapshot
            .actors
            .iter()
            .find(|a| a.actor_seed == actor_seed)
            .map_or(actor_seed, |a| pack_opaque_handle(a.handle.raw, a.handle.gen))
    }

    fn emit_system_custom_event(
        &mut self,
        tick: TickId,
        sender: &str,
        topic: &str,
        actor_opaque: u64,
        payload_hash: u64,
    ) {
        if !self.hooks.has_active_listeners(HookKind::OnCustomEvent) {
            return;
        }
        let prev_payload = self.active_custom_event_payload_hash;
        self.active_custom_event_payload_hash = payload_hash;
        let ev = HookEvent::new(
            HookKind::OnCustomEvent,
            tick,
            hash_canonical_str(sender),
            actor_opaque,
            hash_canonical_str(topic),
        );
        let _ = self.dispatch_hook_into(&ev, true);
        self.active_custom_event_payload_hash = prev_payload;
    }

    fn diff_player_and_zone_events(
        &mut self,
        tick: TickId,
        quest_events: &mut Vec<QuestEventInput>,
    ) {
        let player_handle = self.main_snapshot.player_handle;
        let Some((pos, is_dead, vehicle, weapon, interior)) = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == player_handle)
            .map(|a| {
                let interior = if a.interior_id != 0 {
                    a.interior_id
                } else {
                    self.main_snapshot.interior_id
                };
                (
                    a.root.position,
                    a.flags.contains(ActorStateFlags::DEAD),
                    a.vehicle_handle,
                    a.active_weapon_hash,
                    interior,
                )
            })
        else {
            return;
        };
        let player_opaque = pack_opaque_handle(player_handle.raw, player_handle.gen);

        if !self.player_diff_initialized {
            self.prev_player_dead = is_dead;
            self.prev_player_vehicle = vehicle;
            self.prev_player_weapon = weapon;
            self.prev_player_interior = interior;
            self.player_diff_initialized = true;
        } else {
            if is_dead && !self.prev_player_dead {
                self.emit_system_custom_event(
                    tick,
                    "backlot.player",
                    "backlot:player_died",
                    player_opaque,
                    0,
                );
            }
            if vehicle != self.prev_player_vehicle {
                if let Some(old_v) = self.prev_player_vehicle {
                    self.emit_system_custom_event(
                        tick,
                        "backlot.player",
                        "backlot:left_vehicle",
                        player_opaque,
                        pack_opaque_handle(old_v.raw, old_v.gen),
                    );
                }
                if let Some(new_v) = vehicle {
                    self.emit_system_custom_event(
                        tick,
                        "backlot.player",
                        "backlot:entered_vehicle",
                        player_opaque,
                        pack_opaque_handle(new_v.raw, new_v.gen),
                    );
                }
            }
            if weapon != self.prev_player_weapon {
                self.emit_system_custom_event(
                    tick,
                    "backlot.player",
                    "backlot:weapon_changed",
                    player_opaque,
                    u64::from(weapon),
                );
            }
            if interior != self.prev_player_interior {
                self.emit_system_custom_event(
                    tick,
                    "backlot.player",
                    "backlot:interior_changed",
                    player_opaque,
                    u64::from(interior),
                );
            }
            self.prev_player_dead = is_dead;
            self.prev_player_vehicle = vehicle;
            self.prev_player_weapon = weapon;
            self.prev_player_interior = interior;
        }

        if self.spatial_zones.is_empty() && self.zones_occupied.is_empty() {
            return;
        }
        let now_occupied: BTreeSet<String> = self
            .spatial_zones
            .iter()
            .filter(|(_, z)| z.shape.contains(pos))
            .map(|(id, _)| id.clone())
            .collect();
        let entered: Vec<String> = now_occupied
            .difference(&self.zones_occupied)
            .cloned()
            .collect();
        let exited: Vec<String> = self
            .zones_occupied
            .difference(&now_occupied)
            .cloned()
            .collect();
        self.zones_occupied = now_occupied;

        for zid in entered {
            let zid_hash = hash_canonical_str(&zid);
            quest_events.push(QuestEventInput::ZoneEntered(zid));
            self.emit_system_custom_event(
                tick,
                "backlot.spatial",
                "backlot:zone_enter",
                player_opaque,
                zid_hash,
            );
        }
        for zid in exited {
            let zid_hash = hash_canonical_str(&zid);
            quest_events.push(QuestEventInput::ZoneExited(zid));
            self.emit_system_custom_event(
                tick,
                "backlot.spatial",
                "backlot:zone_exit",
                player_opaque,
                zid_hash,
            );
        }
    }

    fn dispatch_hook_into(
        &mut self,
        event: &HookEvent,
        in_tick: bool,
    ) -> Result<HookResult, SdkStatus> {
        self.dispatch_hook_into_depth(event, in_tick, 0, false, 0.0)
    }

    fn dispatch_hook_into_hot(
        &mut self,
        event: &HookEvent,
        in_tick: bool,
        delta_sec: f32,
    ) -> Result<HookResult, SdkStatus> {
        self.dispatch_hook_into_depth(event, in_tick, 0, true, delta_sec)
    }

    fn dispatch_hook_into_depth(
        &mut self,
        event: &HookEvent,
        in_tick: bool,
        depth: u8,
        hot_only: bool,
        delta_sec: f32,
    ) -> Result<HookResult, SdkStatus> {
        let Some(kind) = event.hook_kind() else {
            return Err(SdkStatus::InvalidHandle);
        };
        if !self.hooks.has_active_listeners(kind) {
            return Ok(HookResult::PassThrough);
        }
        self.runner
            .active_scene_ids(&mut self.active_scene_ids_scratch);
        if hot_only {
            self.refresh_hot_hook_query_state(event.tick, delta_sec);
        } else {
            self.refresh_full_hook_query_state(event.tick, delta_sec);
        }
        let mut hctx = HookDispatchContext::with_shared_query_state(
            self.active_scene_ids_scratch.clone(),
            Arc::clone(&self.cached_hook_query_state),
        );
        record_veh_breadcrumb(event.tick, "hook_dispatch", "backlot-sdk");
        let preferred_owner = if kind == HookKind::OnPromptSelected {
            self.ui_registry.prompt_owner(event.param_hash)
        } else {
            None
        };
        let res = self
            .hooks
            .dispatch_preferred_owner(event, &mut hctx, preferred_owner);
        let actions = hctx.drain_actions();
        let refused = hctx.take_refused_ops();
        drop(hctx);
        self.note_op_report(refused);
        self.flush_plugin_diagnostics();
        self.drain_plugin_ui();
        self.apply_deferred_actions_into_depth(actions, event.tick, in_tick, depth);
        self.drain_plugin_ui();
        res
    }

    fn dispatch_mutable_hook_into(
        &mut self,
        event: &mut MutableHookEvent,
        in_tick: bool,
    ) -> Result<HookVerdict, SdkStatus> {
        let Some(kind) = event.hook_kind() else {
            return Err(SdkStatus::InvalidHandle);
        };
        if !self.hooks.has_active_mutable_listeners(kind) {
            return Ok(HookVerdict::Allow);
        }
        self.runner
            .active_scene_ids(&mut self.active_scene_ids_scratch);
        self.refresh_hot_hook_query_state(event.tick, 0.0);
        let mut hctx = HookDispatchContext::with_shared_query_state(
            self.active_scene_ids_scratch.clone(),
            Arc::clone(&self.cached_hook_query_state),
        );
        record_veh_breadcrumb(event.tick, "mutable_hook_dispatch", "backlot-sdk");
        let res = self.hooks.dispatch_mutable(event, &mut hctx);
        let actions = hctx.drain_actions();
        let refused = hctx.take_refused_ops();
        drop(hctx);
        self.note_op_report(refused);
        self.flush_plugin_diagnostics();
        self.drain_plugin_ui();
        self.apply_deferred_actions_into_depth(actions, event.tick, in_tick, 0);
        self.drain_plugin_ui();
        res
    }

    fn event_source_hook_kind(ev: &InterceptedGameEvent) -> HookKind {
        match ev.source {
            EventSource::DamagePipeline => HookKind::OnActorDamaged,
            EventSource::MeleeContact => HookKind::OnMeleeImpact,
            EventSource::WeaponFire => HookKind::OnWeaponFired,
            EventSource::EntityLifecycle => {
                if ev.event_type_hash == 0 {
                    HookKind::OnEntityRemoved
                } else {
                    HookKind::OnEntityCreated
                }
            }
            EventSource::ScriptAiQueue
            | EventSource::PedIntelligenceAddEvent
            | EventSource::ShockingEventsAddEvent
            | EventSource::UiEvents
            | EventSource::CustomInjected => HookKind::OnShockingEvent,
        }
    }

    fn unpack_optional_opaque_entity(opaque: u64) -> Option<EntityHandle> {
        if opaque == 0 {
            return None;
        }
        let (raw, gen) = unpack_opaque_handle(opaque);
        let h = EntityHandle::new(raw, gen);
        h.is_valid().then_some(h)
    }

    /// Evaluate an inbound RAGE game/damage/shocking event through declarative rules and
    /// plugin mutable/read-only hook chains (`Allow`, `Rewrite`, or `Drop`).
    pub fn evaluate_game_event(&mut self, ev: InterceptedGameEvent) -> EventInterceptionDecision {
        let rule_decision = self.event_pipeline.evaluate(&ev);
        let (mut current, rule_rewrote) = match rule_decision {
            EventInterceptionDecision::Drop => return EventInterceptionDecision::Drop,
            EventInterceptionDecision::Rewrite(rw) => (rw, true),
            EventInterceptionDecision::Allow => (ev, false),
        };

        let kind = Self::event_source_hook_kind(&current);
        let initial_src = current
            .source_actor
            .map_or(0, |h| pack_opaque_handle(h.raw, h.gen));
        let initial_tgt = current
            .target_actor
            .map_or(0, |h| pack_opaque_handle(h.raw, h.gen));
        let initial_type = current.event_type_hash;
        let initial_pos = current.world_pos;
        let initial_radius = current.radius_m;
        let initial_payload = current.payload_u64;
        let initial_amount = if (current.payload_u64 >> 32) == 0 {
            let candidate = f32::from_bits(current.payload_u64 as u32);
            if candidate.is_normal() {
                candidate
            } else {
                0.0
            }
        } else {
            0.0
        };

        let mut mev = MutableHookEvent::new(
            kind,
            current.tick,
            initial_type,
            0,
            initial_src,
            initial_tgt,
            initial_pos,
            initial_radius,
            initial_payload,
            initial_amount,
        );
        let mut plugin_modified = false;
        if let Ok(verdict) = self.dispatch_mutable_hook_into(&mut mev, true) {
            if verdict == HookVerdict::Cancel {
                if !rule_rewrote {
                    self.event_pipeline.record_plugin_verdict(true, false);
                }
                return EventInterceptionDecision::Drop;
            }
            let amount_changed = (mev.amount - initial_amount).abs() > f32::EPSILON;
            let payload_changed = mev.payload_u64 != initial_payload;
            if verdict == HookVerdict::Modify
                || mev.event_type_hash != initial_type
                || mev.source_actor != initial_src
                || mev.target_actor != initial_tgt
                || mev.world_pos != initial_pos
                || (mev.radius_m - initial_radius).abs() > f32::EPSILON
                || payload_changed
                || amount_changed
            {
                plugin_modified = true;
                current.event_type_hash = mev.event_type_hash;
                current.source_actor = Self::unpack_optional_opaque_entity(mev.source_actor);
                current.target_actor = Self::unpack_optional_opaque_entity(mev.target_actor);
                current.world_pos = mev.world_pos;
                current.radius_m = mev.radius_m;
                current.payload_u64 = if amount_changed && !payload_changed {
                    u64::from(mev.amount.to_bits())
                } else {
                    mev.payload_u64
                };
            }
        }

        if self.hooks.has_active_listeners(kind) {
            let actor = if mev.target_actor != 0 {
                mev.target_actor
            } else {
                mev.source_actor
            };
            let prev_payload = self.active_custom_event_payload_hash;
            self.active_custom_event_payload_hash = current.payload_u64;
            let ro_ev = HookEvent::new(kind, current.tick, 0, actor, u64::from(current.event_type_hash));
            let ro_res = self.dispatch_hook_into(&ro_ev, true);
            self.active_custom_event_payload_hash = prev_payload;
            if ro_res == Ok(HookResult::Handled) {
                if !rule_rewrote {
                    self.event_pipeline.record_plugin_verdict(true, false);
                }
                return EventInterceptionDecision::Drop;
            }
        }

        if plugin_modified {
            if !rule_rewrote {
                self.event_pipeline.record_plugin_verdict(false, true);
            }
            EventInterceptionDecision::Rewrite(current)
        } else if rule_rewrote {
            EventInterceptionDecision::Rewrite(current)
        } else {
            EventInterceptionDecision::Allow
        }
    }

    fn dispatch_scene_end_into(
        &mut self,
        scene_id: SceneInstanceId,
        tick: TickId,
        in_tick: bool,
    ) {
        #[cfg(feature = "menu")]
        self.reconcile_preview();
        if !self.hooks.has_active_listeners(HookKind::OnSceneEnd) {
            return;
        }
        self.runner
            .active_scene_ids(&mut self.active_scene_ids_scratch);
        self.refresh_full_hook_query_state(tick, 0.0);
        let mut hctx = HookDispatchContext::with_shared_query_state(
            self.active_scene_ids_scratch.clone(),
            Arc::clone(&self.cached_hook_query_state),
        );
        let ev = HookEvent::new(HookKind::OnSceneEnd, tick, scene_id, 0, 0);
        let _ = self.hooks.dispatch(&ev, &mut hctx);
        let actions = hctx.drain_actions();
        let refused = hctx.take_refused_ops();
        drop(hctx);
        self.note_op_report(refused);
        self.flush_plugin_diagnostics();
        self.apply_deferred_actions_into(actions, tick, in_tick);
        self.drain_plugin_ui();
    }

    fn resolve_actor_seed_from_opaque(&self, opaque: u64) -> Option<u64> {
        let (raw, gen) = unpack_opaque_handle(opaque);
        let handle = EntityHandle::new(raw, gen);
        self.main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == handle)
            .map(|a| a.actor_seed)
            .or_else(|| self.cached_cast_view.actor_seed_for_handle(handle))
    }

    fn resolve_actor_handle_seed_and_bind(&mut self, opaque: u64) -> Option<(EntityHandle, u64)> {
        let (raw, gen) = unpack_opaque_handle(opaque);
        let handle = EntityHandle::new(raw, gen);
        let seed = self.resolve_actor_seed_from_opaque(opaque)?;
        Arc::make_mut(&mut self.cached_cast_view).bind_handle_seed(handle, seed);
        Some((handle, seed))
    }

    /// Bridge well-known built-in showcase custom events (`sandbox:*`, `poc:freecam_state`)
    /// into live `SceneCommand`s so Phase 1 PoCs exercise real RAGE economy/weapon/vehicle/camera ops.
    fn bridge_builtin_custom_event(
        &mut self,
        topic_hash: u64,
        actor_handle: u64,
        payload_hash: u64,
        in_tick: bool,
    ) {
        let topic_money = hash_canonical_str("sandbox:money_delta");
        let topic_weapon = hash_canonical_str("sandbox:give_weapon");
        let topic_vehicle = hash_canonical_str("sandbox:spawn_vehicle");
        let topic_shocking = hash_canonical_str("sandbox:shocking_event");
        let topic_freecam = hash_canonical_str("poc:freecam_state");

        if topic_hash == topic_money {
            #[cfg(feature = "menu")]
            let dollars = self
                .menu_host
                .get_slider(hash_canonical_str("poc.sandbox.cash_dollars"))
                .unwrap_or(50.0);
            #[cfg(not(feature = "menu"))]
            let dollars = 50.0f32;
            let delta_cents = (dollars * 100.0).round() as i32;
            let out_cmds = if in_tick {
                &mut self.cmd_scratch
            } else {
                &mut self.pending_init_cmds
            };
            out_cmds.push(SceneCommand::Economy(EconomyCommand::AdjustCashCents {
                delta_cents,
            }));
            self.push_toast_success("Sandbox Cash", format!("+${dollars:.0} added to balance"));
        } else if topic_hash == topic_weapon {
            let (raw, gen) = unpack_opaque_handle(actor_handle);
            let ped = if raw != 0 {
                EntityHandle::new(raw, gen)
            } else {
                self.main_snapshot.player_handle
            };
            if ped.is_valid() {
                let out_cmds = if in_tick {
                    &mut self.cmd_scratch
                } else {
                    &mut self.pending_init_cmds
                };
                out_cmds.push(SceneCommand::Ped(PedCommand::GiveWeapon {
                    ped,
                    weapon_hash: joaat("WEAPON_REVOLVER_CATTLEMAN"),
                    ammo: 120,
                    equip_now: true,
                }));
                self.push_toast_success("Sandbox Weapon", "Equipped Cattleman Revolver");
            }
        } else if topic_hash == topic_vehicle {
            let player_actor = self
                .main_snapshot
                .actors
                .iter()
                .find(|a| a.handle == self.main_snapshot.player_handle)
                .or_else(|| self.main_snapshot.actors.first());
            if let Some(actor) = player_actor {
                let [qx, qy, qz, qw] = actor.root.rotation;
                let fwd_x = 2.0 * (qx * qy - qw * qz);
                let fwd_y = 1.0 - 2.0 * (qx * qx + qz * qz);
                let pos = [
                    actor.root.position[0] + fwd_x * 6.0,
                    actor.root.position[1] + fwd_y * 6.0,
                    actor.root.position[2] + 0.5,
                ];
                let heading_deg = (-fwd_x).atan2(fwd_y).to_degrees().rem_euclid(360.0);
                let out_cmds = if in_tick {
                    &mut self.cmd_scratch
                } else {
                    &mut self.pending_init_cmds
                };
                out_cmds.push(SceneCommand::Vehicle(VehicleCommand::SpawnVehicle {
                    model_hash: joaat("stagecoach01x"),
                    model_name: Some("stagecoach01x".to_string()),
                    position: pos,
                    heading_deg,
                }));
                self.push_toast_info("Sandbox Vehicle", "Spawning Stagecoach ahead...");
            }
        } else if topic_hash == topic_shocking {
            self.push_toast_info("Sandbox Event", "Injected gunshot shocking event");
        } else if topic_hash == topic_freecam {
            let turn_on = payload_hash == hash_canonical_str("on");
            if turn_on {
                #[cfg(feature = "menu")]
                let fov = self
                    .menu_host
                    .get_slider(hash_canonical_str("poc.freecam.fov"))
                    .unwrap_or(65.0);
                #[cfg(not(feature = "menu"))]
                let fov = 65.0f32;
                let (pos, rot_deg) = if let Some(listener) = self.main_snapshot.listener_transform {
                    let [qx, qy, qz, qw] = listener.rotation;
                    let fwd = [
                        2.0 * (qx * qy - qw * qz),
                        1.0 - 2.0 * (qx * qx + qz * qz),
                        2.0 * (qy * qz + qw * qx),
                    ];
                    let pitch_deg = fwd[2].clamp(-1.0, 1.0).asin().to_degrees();
                    let yaw_deg = (-fwd[0]).atan2(fwd[1]).to_degrees();
                    (listener.position, [pitch_deg, 0.0, yaw_deg])
                } else if let Some(player) = self
                    .main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == self.main_snapshot.player_handle)
                {
                    let p = player.root.position;
                    ([p[0], p[1] - 3.5, p[2] + 1.8], [-10.0, 0.0, 0.0])
                } else {
                    ([0.0, -3.5, 1.8], [0.0, 0.0, 0.0])
                };
                self.live_freecam_active = true;
                self.live_freecam_mode = LiveCameraMode::FreeFly;
                self.live_freecam_auto_owned = false;
                self.scene_camera_suppressed_for_scene = false;
                self.live_freecam_wheel_accum = 0;
                self.live_freecam_pos = pos;
                self.live_freecam_rot_deg = rot_deg;
                self.live_freecam_fov_deg = fov.clamp(25.0, 120.0);
                let out_cmds = if in_tick {
                    &mut self.cmd_scratch
                } else {
                    &mut self.pending_init_cmds
                };
                out_cmds.push(SceneCommand::CameraInput(CameraInputCommand::EnableFreeCam {
                    enabled: true,
                    position: self.live_freecam_pos,
                    rotation_deg: self.live_freecam_rot_deg,
                    fov_deg: self.live_freecam_fov_deg,
                }));
                self.push_toast_success(
                    "Freecam ON",
                    "WASD/QE move | Mouse/Arrows look | C Orbit | Shift fast | F2 exit",
                );
            } else {
                let had_active_scene = self.runner.active_count() > 0;
                self.live_freecam_active = false;
                self.live_freecam_auto_owned = false;
                self.live_freecam_orbit_target_seeded = false;
                self.live_freecam_wheel_accum = 0;
                self.live_freecam_held_keys.clear();
                if had_active_scene {
                    self.scene_camera_suppressed_for_scene = true;
                }
                let out_cmds = if in_tick {
                    &mut self.cmd_scratch
                } else {
                    &mut self.pending_init_cmds
                };
                out_cmds.push(SceneCommand::CameraInput(CameraInputCommand::EnableFreeCam {
                    enabled: false,
                    position: self.live_freecam_pos,
                    rotation_deg: self.live_freecam_rot_deg,
                    fov_deg: self.live_freecam_fov_deg,
                }));
                self.push_toast_info("Freecam OFF", "Restored gameplay camera");
            }
        }
    }

    /// Enable or disable automatic camera unlocking when a scene animation starts.
    pub fn set_scene_camera_auto_unlock(&mut self, enabled: bool) {
        self.scene_camera_auto_unlock = enabled;
        if !enabled && self.live_freecam_active && self.live_freecam_auto_owned {
            self.disable_unlocked_camera(false);
        }
    }

    /// Whether automatic camera unlocking during scenes is enabled.
    pub fn scene_camera_auto_unlock(&self) -> bool {
        self.scene_camera_auto_unlock
    }

    /// Whether the live unlocked camera (scene orbit or manual freecam) is currently active.
    pub fn is_live_camera_unlocked(&self) -> bool {
        self.live_freecam_active
    }

    /// Current control mode (`Orbit` vs `FreeFly`) of the live unlocked camera.
    pub fn live_camera_mode(&self) -> LiveCameraMode {
        self.live_freecam_mode
    }

    /// Current world-space position of the live unlocked camera.
    pub fn live_camera_pos(&self) -> [f32; 3] {
        self.live_freecam_pos
    }

    /// Current Euler rotation `[pitch, roll, yaw]` in degrees of the live unlocked camera.
    pub fn live_camera_rot_deg(&self) -> [f32; 3] {
        self.live_freecam_rot_deg
    }

    /// Current orbit radius (meters) when in [`LiveCameraMode::Orbit`].
    pub fn live_camera_orbit_radius(&self) -> f32 {
        self.live_freecam_orbit_radius
    }

    /// Accumulate a mouse-wheel delta (Windows `WHEEL_DELTA` units, 120 per detent) for camera zoom.
    pub fn push_live_camera_wheel_delta(&mut self, wheel_delta: i32) {
        if self.live_freecam_active {
            self.live_freecam_wheel_accum =
                self.live_freecam_wheel_accum.saturating_add(wheel_delta);
        }
    }

    /// Toggle between [`LiveCameraMode::Orbit`] and [`LiveCameraMode::FreeFly`] while unlocked.
    pub fn toggle_live_camera_mode(&mut self) {
        if !self.live_freecam_active {
            return;
        }
        match self.live_freecam_mode {
            LiveCameraMode::Orbit => {
                self.live_freecam_mode = LiveCameraMode::FreeFly;
                self.push_toast_info(
                    "Camera: Free-Fly",
                    "WASD/QE fly | Mouse/Arrows look | Scroll FOV | C Orbit",
                );
            }
            LiveCameraMode::FreeFly => {
                let focus = self.compute_scene_camera_focus();
                self.live_freecam_orbit_target = focus;
                self.live_freecam_orbit_target_seeded = true;
                self.live_freecam_orbit_pan = [0.0, 0.0, 0.0];
                self.seed_orbit_from_eye(self.live_freecam_pos, focus);
                self.live_freecam_mode = LiveCameraMode::Orbit;
                self.push_toast_info(
                    "Camera: Orbit",
                    "Mouse/Arrows orbit | Scroll zoom | WASD/QE pan | X reset | C Free-Fly",
                );
            }
        }
    }

    /// Reset orbit pan offset and radius back to the default framing around the actors.
    pub fn reset_live_camera_orbit(&mut self) {
        if !self.live_freecam_active || self.live_freecam_mode != LiveCameraMode::Orbit {
            return;
        }
        self.live_freecam_orbit_pan = [0.0, 0.0, 0.0];
        self.live_freecam_orbit_radius = 2.6;
        self.push_toast_info("Camera Reset", "Recentered orbit on scene actors");
    }

    /// Disable the live unlocked camera and restore RAGE's gameplay camera.
    fn disable_unlocked_camera(&mut self, suppress_current_scene: bool) {
        self.live_freecam_active = false;
        self.live_freecam_auto_owned = false;
        self.live_freecam_orbit_target_seeded = false;
        self.live_freecam_wheel_accum = 0;
        self.live_freecam_held_keys.clear();
        if suppress_current_scene {
            self.scene_camera_suppressed_for_scene = true;
        }
        // Strip any pre-tick UpdateFreeCamPose / SuppressGameControls queued before the scene
        // ended on this same tick so they can never resurrect the script camera or lock controls.
        self.pending_init_cmds.retain(|cmd| {
            !matches!(
                cmd,
                SceneCommand::CameraInput(CameraInputCommand::UpdateFreeCamPose { .. })
                    | SceneCommand::SuppressGameControls { all: true, .. }
            )
        });
        self.pending_init_cmds
            .push(SceneCommand::CameraInput(CameraInputCommand::EnableFreeCam {
                enabled: false,
                position: self.live_freecam_pos,
                rotation_deg: self.live_freecam_rot_deg,
                fov_deg: self.live_freecam_fov_deg,
            }));
    }

    /// Compute the world-space chest midpoint of all actors participating in active scenes,
    /// falling back to the player actor or origin. Zero heap allocations after warmup.
    fn compute_scene_camera_focus(&mut self) -> [f32; 3] {
        self.scene_cam_actor_scratch.clear();
        self.runner
            .active_scene_actors(&mut self.scene_cam_actor_scratch);
        let mut sum = [0.0f32; 3];
        let mut count = 0u32;
        for &handle in &self.scene_cam_actor_scratch {
            if let Some(actor) = self.main_snapshot.actors.iter().find(|a| a.handle == handle) {
                sum[0] += actor.root.position[0];
                sum[1] += actor.root.position[1];
                sum[2] += actor.root.position[2] + 0.95;
                count += 1;
            }
        }
        if count > 0 {
            let inv = 1.0 / (count as f32);
            return [sum[0] * inv, sum[1] * inv, sum[2] * inv];
        }
        if let Some(player) = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle)
            .or_else(|| self.main_snapshot.actors.first())
        {
            return [
                player.root.position[0],
                player.root.position[1],
                player.root.position[2] + 0.95,
            ];
        }
        [0.0, 0.0, 1.0]
    }

    /// Seed orbit yaw, pitch, and radius from an existing camera eye looking toward `focus`.
    fn seed_orbit_from_eye(&mut self, eye: [f32; 3], focus: [f32; 3]) {
        let dx = focus[0] - eye[0];
        let dy = focus[1] - eye[1];
        let dz = focus[2] - eye[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist.is_finite() && (0.6..=18.0).contains(&dist) {
            let inv = 1.0 / dist;
            let dir = [dx * inv, dy * inv, dz * inv];
            let pitch_deg = dir[2]
                .clamp(-0.98, 0.98)
                .asin()
                .to_degrees()
                .clamp(-75.0, 80.0);
            let yaw_deg = (-dir[0]).atan2(dir[1]).to_degrees().rem_euclid(360.0);
            self.live_freecam_rot_deg = [pitch_deg, 0.0, yaw_deg];
            self.live_freecam_orbit_radius = dist.clamp(0.6, 18.0);
        } else {
            self.live_freecam_rot_deg = [-10.0, 0.0, 0.0];
            self.live_freecam_orbit_radius = 2.6;
        }
    }

    /// Automatically engage an unlocked orbit camera when an animation scene starts, and
    /// cleanly restore the gameplay camera when all scenes finish.
    fn sync_scene_unlocked_camera(&mut self) {
        let active_scenes = self.runner.active_count();
        if active_scenes == 0 {
            self.scene_camera_suppressed_for_scene = false;
            if self.live_freecam_active && self.live_freecam_auto_owned {
                self.disable_unlocked_camera(false);
                self.push_toast_info("Scene Camera Locked", "Restored gameplay camera");
            }
            return;
        }

        if !self.scene_camera_auto_unlock
            || self.scene_camera_suppressed_for_scene
            || self.live_freecam_active
            || self.fp_stabilizer_enabled
        {
            return;
        }

        let focus = self.compute_scene_camera_focus();
        self.live_freecam_orbit_target = focus;
        self.live_freecam_orbit_target_seeded = true;
        self.live_freecam_orbit_pan = [0.0, 0.0, 0.0];
        self.live_freecam_wheel_accum = 0;

        if let Some(listener) = self.main_snapshot.listener_transform {
            self.seed_orbit_from_eye(listener.position, focus);
        } else {
            self.live_freecam_rot_deg = [-10.0, 0.0, 0.0];
            self.live_freecam_orbit_radius = 2.6;
        }

        let fov = if self.main_snapshot.camera_fov_deg >= 25.0
            && self.main_snapshot.camera_fov_deg <= 120.0
        {
            self.main_snapshot.camera_fov_deg
        } else {
            55.0
        };
        self.live_freecam_fov_deg = fov;

        let pitch = self.live_freecam_rot_deg[0].to_radians();
        let yaw = self.live_freecam_rot_deg[2].to_radians();
        let cp = pitch.cos();
        let fwd = [-yaw.sin() * cp, yaw.cos() * cp, pitch.sin()];
        self.live_freecam_pos = [
            focus[0] - fwd[0] * self.live_freecam_orbit_radius,
            focus[1] - fwd[1] * self.live_freecam_orbit_radius,
            focus[2] - fwd[2] * self.live_freecam_orbit_radius,
        ];

        self.live_freecam_active = true;
        self.live_freecam_mode = LiveCameraMode::Orbit;
        self.live_freecam_auto_owned = true;

        self.pending_init_cmds
            .push(SceneCommand::CameraInput(CameraInputCommand::EnableFreeCam {
                enabled: true,
                position: self.live_freecam_pos,
                rotation_deg: self.live_freecam_rot_deg,
                fov_deg: self.live_freecam_fov_deg,
            }));
        self.push_toast_success(
            "Scene Camera Unlocked",
            "Mouse/Arrows orbit | Scroll zoom | WASD/QE pan | C Free-Fly | X reset",
        );
    }

    /// Update live unlocked camera (Orbit or Free-Fly) from mouse/gamepad/keyboard/wheel
    /// inputs without pausing Story Mode.
    pub fn step_live_freecam(&mut self) {
        self.sync_scene_unlocked_camera();
        if !self.live_freecam_active {
            return;
        }
        let dt = self.main_snapshot.delta_sec.clamp(0.004, 0.1);
        #[cfg(feature = "menu")]
        let (speed_mps, menu_fov_override, ui_blocks_movement) = (
            self.menu_host
                .get_slider(hash_canonical_str("poc.freecam.speed"))
                .unwrap_or(6.0),
            if self.live_freecam_auto_owned {
                None
            } else {
                self.menu_host
                    .get_slider(hash_canonical_str("poc.freecam.fov"))
            },
            self.menu_host.is_open()
                || self.ui_ctrl.creator.visible
                || (self.ui_ctrl.director.visible && !self.ui_ctrl.director.rmb_camera_held),
        );
        #[cfg(not(feature = "menu"))]
        let (speed_mps, menu_fov_override, ui_blocks_movement) = (6.0f32, None::<f32>, false);

        if let Some(fov_deg) = menu_fov_override {
            self.live_freecam_fov_deg = fov_deg.clamp(25.0, 120.0);
        }

        let wheel_ticks = (self.live_freecam_wheel_accum as f32) / 120.0;
        self.live_freecam_wheel_accum = 0;

        if self.live_freecam_mode == LiveCameraMode::Orbit {
            let target = self.compute_scene_camera_focus();
            if !self.live_freecam_orbit_target_seeded {
                self.live_freecam_orbit_target = target;
                self.live_freecam_orbit_target_seeded = true;
            } else {
                let alpha = (dt * 12.0).clamp(0.05, 1.0);
                for i in 0..3 {
                    self.live_freecam_orbit_target[i] +=
                        (target[i] - self.live_freecam_orbit_target[i]) * alpha;
                }
            }
        }

        if !ui_blocks_movement {
            let held = |vk: u32| self.live_freecam_held_keys.contains(&vk);
            let look_yaw_deg_s = 90.0f32;
            let look_pitch_deg_s = 70.0f32;
            let pitch_min = if self.live_freecam_mode == LiveCameraMode::Orbit {
                -75.0
            } else {
                -85.0
            };
            let pitch_max = if self.live_freecam_mode == LiveCameraMode::Orbit {
                80.0
            } else {
                85.0
            };

            // Keyboard arrow look
            if held(0x25) {
                self.live_freecam_rot_deg[2] =
                    (self.live_freecam_rot_deg[2] + look_yaw_deg_s * dt).rem_euclid(360.0);
            }
            if held(0x27) {
                self.live_freecam_rot_deg[2] =
                    (self.live_freecam_rot_deg[2] - look_yaw_deg_s * dt).rem_euclid(360.0);
            }
            if held(0x26) {
                self.live_freecam_rot_deg[0] =
                    (self.live_freecam_rot_deg[0] + look_pitch_deg_s * dt)
                        .clamp(pitch_min, pitch_max);
            }
            if held(0x28) {
                self.live_freecam_rot_deg[0] =
                    (self.live_freecam_rot_deg[0] - look_pitch_deg_s * dt)
                        .clamp(pitch_min, pitch_max);
            }

            // Mouse / gamepad right-stick look
            let [look_lr, look_ud] = self.main_snapshot.camera_look_xy;
            let look_axis_deg_s = 180.0f32;
            if look_lr.abs() > 0.01 {
                self.live_freecam_rot_deg[2] =
                    (self.live_freecam_rot_deg[2] - look_lr * look_axis_deg_s * dt)
                        .rem_euclid(360.0);
            }
            if look_ud.abs() > 0.01 {
                self.live_freecam_rot_deg[0] =
                    (self.live_freecam_rot_deg[0] - look_ud * look_axis_deg_s * dt)
                        .clamp(pitch_min, pitch_max);
            }

            // Keyboard WASD/QE + analog gamepad left-stick (when WASD not held)
            let any_wasd = held(0x57) || held(0x53) || held(0x41) || held(0x44);
            let mut fwd_axis = 0.0f32;
            let mut right_axis = 0.0f32;
            let mut up_axis = 0.0f32;
            if any_wasd {
                if held(0x57) {
                    fwd_axis += 1.0;
                }
                if held(0x53) {
                    fwd_axis -= 1.0;
                }
                if held(0x44) {
                    right_axis += 1.0;
                }
                if held(0x41) {
                    right_axis -= 1.0;
                }
            } else {
                let [move_lr, move_ud] = self.main_snapshot.camera_move_xy;
                if move_lr.abs() > 0.05 {
                    right_axis = move_lr.clamp(-1.0, 1.0);
                }
                if move_ud.abs() > 0.05 {
                    // RAGE INPUT_MOVE_UD is -1 forward, +1 backward.
                    fwd_axis = (-move_ud).clamp(-1.0, 1.0);
                }
            }
            if held(0x45) || held(0x20) {
                up_axis += 1.0;
            }
            if held(0x51) || held(0x11) || held(0xA2) {
                up_axis -= 1.0;
            }

            let mult = if held(0x10) || held(0xA0) || held(0xA1) {
                3.0
            } else if held(0x12) || held(0xA4) || held(0xA5) {
                0.3
            } else {
                1.0
            };

            let pitch = self.live_freecam_rot_deg[0].to_radians();
            let yaw = self.live_freecam_rot_deg[2].to_radians();
            let cp = pitch.cos();
            let fwd = [-yaw.sin() * cp, yaw.cos() * cp, pitch.sin()];
            let horiz_fwd = [-yaw.sin(), yaw.cos(), 0.0];
            let right = [yaw.cos(), yaw.sin(), 0.0];

            match self.live_freecam_mode {
                LiveCameraMode::Orbit => {
                    let zoom_key = if held(0x21) {
                        1.0f32
                    } else if held(0x22) {
                        -1.0f32
                    } else {
                        0.0f32
                    };
                    self.live_freecam_orbit_radius = (self.live_freecam_orbit_radius
                        - wheel_ticks * 0.35
                        - zoom_key * 2.5 * dt)
                        .clamp(0.6, 18.0);

                    let pan_step = (speed_mps.max(0.5) * 0.45) * mult * dt;
                    for i in 0..3 {
                        self.live_freecam_orbit_pan[i] +=
                            (horiz_fwd[i] * fwd_axis + right[i] * right_axis) * pan_step;
                    }
                    self.live_freecam_orbit_pan[2] += up_axis * pan_step;
                    for p in &mut self.live_freecam_orbit_pan {
                        *p = p.clamp(-6.0, 6.0);
                    }
                }
                LiveCameraMode::FreeFly => {
                    if wheel_ticks.abs() > 1e-4 {
                        self.live_freecam_fov_deg =
                            (self.live_freecam_fov_deg - wheel_ticks * 2.5).clamp(25.0, 120.0);
                    }
                    let step = speed_mps.max(0.5) * mult * dt;
                    for i in 0..3 {
                        self.live_freecam_pos[i] +=
                            (fwd[i] * fwd_axis + right[i] * right_axis) * step;
                    }
                    self.live_freecam_pos[2] += up_axis * step;
                }
            }
        }

        if self.live_freecam_mode == LiveCameraMode::Orbit {
            let pitch = self.live_freecam_rot_deg[0].to_radians();
            let yaw = self.live_freecam_rot_deg[2].to_radians();
            let cp = pitch.cos();
            let fwd = [-yaw.sin() * cp, yaw.cos() * cp, pitch.sin()];
            let focus = [
                self.live_freecam_orbit_target[0] + self.live_freecam_orbit_pan[0],
                self.live_freecam_orbit_target[1] + self.live_freecam_orbit_pan[1],
                self.live_freecam_orbit_target[2] + self.live_freecam_orbit_pan[2],
            ];
            self.live_freecam_pos = [
                focus[0] - fwd[0] * self.live_freecam_orbit_radius,
                focus[1] - fwd[1] * self.live_freecam_orbit_radius,
                focus[2] - fwd[2] * self.live_freecam_orbit_radius,
            ];
        }

        self.pending_init_cmds.push(SceneCommand::CameraInput(
            CameraInputCommand::UpdateFreeCamPose {
                position: self.live_freecam_pos,
                rotation_deg: self.live_freecam_rot_deg,
                fov_deg: self.live_freecam_fov_deg,
            },
        ));
        self.pending_init_cmds.push(SceneCommand::SuppressGameControls {
            all: true,
            action_hashes: Vec::new(),
        });
    }

    fn apply_deferred_actions_into(
        &mut self,
        actions: Vec<DeferredPluginAction>,
        tick: TickId,
        in_tick: bool,
    ) {
        self.apply_deferred_actions_into_depth(actions, tick, in_tick, 0);
    }

    fn apply_deferred_actions_into_depth(
        &mut self,
        actions: Vec<DeferredPluginAction>,
        tick: TickId,
        in_tick: bool,
        depth: u8,
    ) {
        let mut custom_events = Vec::new();
        for action in actions {
            #[cfg(feature = "menu")]
            if matches!(
                &action,
                DeferredPluginAction::TriggerScene { .. } | DeferredPluginAction::TriggerSceneMulti { .. }
            ) && self.dress_before_scene().is_err()
            {
                continue;
            }
            match action {
                DeferredPluginAction::AbortScene { scene_id } => {
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    if self.runner.stop_scene_graceful(
                        &mut self.manifests,
                        scene_id,
                        Some(&self.main_snapshot),
                        out_cmds,
                    ) {
                        self.crash_ring
                            .push(tick, "plugin_stop_scene_graceful", "backlot-sdk");
                        self.dispatch_scene_end_into(scene_id, tick, in_tick);
                    }
                }
                DeferredPluginAction::TriggerScene {
                    scene_hash,
                    actor_handle,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    let mut bindings = BTreeMap::new();
                    bindings.insert("initiator".to_string(), actor);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    if let Some(sid) = self.runner.start_scene(
                        &mut self.manifests,
                        scene_hash,
                        bindings,
                        None,
                        out_cmds,
                    ) {
                        if scene_hash == hash_canonical_str("floss_dance") {
                            self.push_toast_info("Floss Emote", "Playing dance emote (press F7 to stop)");
                        } else if scene_hash == hash_canonical_str("tonic_care_feed") {
                            self.push_toast_info(
                                "Frontier Tonic Care",
                                "2-actor kneeling + tonic bottle + facial soft tissue (press F11 to stop)",
                            );
                        }
                        let ev = HookEvent::new(HookKind::OnSceneStart, tick, sid, actor_handle, scene_hash);
                        let _ = self.dispatch_hook_into_depth(&ev, in_tick, depth + 1, false, 0.0);
                    }
                }
                DeferredPluginAction::TriggerSceneMulti {
                    scene_hash,
                    actor_handles,
                    anchor_hash,
                } => {
                    let mut bindings = BTreeMap::new();
                    let snap = self.manifests.current();
                    if let Some(scene) = snap.scenes.get(&scene_hash) {
                        for (idx, handle) in actor_handles.iter().enumerate() {
                            let (raw, gen) = unpack_opaque_handle(*handle);
                            let slot = scene
                                .roles
                                .get(idx)
                                .map(|r| r.slot.clone())
                                .unwrap_or_else(|| format!("actor_{idx}"));
                            bindings.insert(slot, EntityHandle::new(raw, gen));
                        }
                    } else {
                        for (idx, handle) in actor_handles.iter().enumerate() {
                            let (raw, gen) = unpack_opaque_handle(*handle);
                            let slot = if idx == 0 {
                                "initiator".to_string()
                            } else if idx == 1 {
                                "target".to_string()
                            } else {
                                format!("actor_{idx}")
                            };
                            bindings.insert(slot, EntityHandle::new(raw, gen));
                        }
                    }
                    let anchor_id = if anchor_hash == 0 {
                        None
                    } else {
                        Some(anchor_hash)
                    };
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    if let Some(sid) = self.runner.start_scene(
                        &mut self.manifests,
                        scene_hash,
                        bindings,
                        anchor_id,
                        out_cmds,
                    ) {
                        if scene_hash == hash_canonical_str("floss_dance") {
                            self.push_toast_info("Floss Emote", "Playing dance emote (press F7 to stop)");
                        } else if scene_hash == hash_canonical_str("tonic_care_feed") {
                            self.push_toast_info(
                                "Frontier Tonic Care",
                                "2-actor kneeling + tonic bottle + facial soft tissue (press F11 to stop)",
                            );
                        }
                        let primary_actor = actor_handles.first().copied().unwrap_or(0);
                        let ev = HookEvent::new(HookKind::OnSceneStart, tick, sid, primary_actor, scene_hash);
                        let _ = self.dispatch_hook_into_depth(&ev, in_tick, depth + 1, false, 0.0);
                    }
                }
                DeferredPluginAction::SetSceneIntensity {
                    scene_id,
                    intensity,
                } => {
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    let _ = self.runner.set_scene_intensity(scene_id, intensity, out_cmds);
                }
                DeferredPluginAction::SubmitSceneInput {
                    scene_id,
                    role,
                    action,
                } => {
                    let _ = self.runner.submit_input(scene_id, role, action);
                }
                DeferredPluginAction::JumpToSceneNode {
                    scene_id,
                    node_id,
                    match_mode,
                } => {
                    if match_mode != 0 {
                        let mode = EntryMatchMode::from_u8(match_mode).unwrap_or_default();
                        let _ = self.runner.jump_to_node_with_match(
                            scene_id,
                            &node_id,
                            mode,
                            Some(&self.bclip_library),
                            &self.main_snapshot,
                        );
                    } else {
                        let out_cmds = if in_tick {
                            &mut self.cmd_scratch
                        } else {
                            &mut self.pending_init_cmds
                        };
                        let _ = self.runner.jump_to_node(
                            scene_id,
                            &node_id,
                            &self.main_snapshot,
                            self.cached_cast_view.as_ref(),
                            Some(&self.nudges),
                            Some(&self.bclip_library),
                            out_cmds,
                        );
                    }
                }
                DeferredPluginAction::SetScenePhaseWarp { scene, profile } => {
                    let warp = PhaseWarpProfile::from_u8(profile).unwrap_or_default();
                    let _ = self.runner.set_scene_phase_warp(scene, warp);
                }
                DeferredPluginAction::SetSpringBoneScale { scene, scale } => {
                    let _ = self.runner.set_spring_bone_scale(scene, scale);
                }
                DeferredPluginAction::DirectTouchGrab {
                    scene_id,
                    actor,
                    bone_name,
                    target_world,
                    stiffness_scale,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor);
                    let actor_h = EntityHandle::new(raw, gen);
                    let _ = self.runner.set_direct_touch_grab(
                        scene_id,
                        actor_h,
                        resolve_bone_id(&bone_name),
                        target_world,
                        stiffness_scale,
                    );
                }
                DeferredPluginAction::DirectTouchRelease {
                    scene_id,
                    actor,
                    bone_name,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor);
                    let actor_h = EntityHandle::new(raw, gen);
                    let _ = self.runner.release_direct_touch_grab(
                        scene_id,
                        actor_h,
                        resolve_bone_id(&bone_name),
                    );
                }
                DeferredPluginAction::DirectTouchImpulse {
                    scene_id,
                    actor,
                    bone_name,
                    impulse_ns,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor);
                    let actor_h = EntityHandle::new(raw, gen);
                    let _ = self.runner.inject_direct_touch_impulse(
                        scene_id,
                        actor_h,
                        resolve_bone_id(&bone_name),
                        impulse_ns,
                    );
                }
                DeferredPluginAction::UpsertXpbdTether {
                    scene_id,
                    tether_id,
                    actor,
                    bone_name,
                    anchor_world,
                    max_length_m,
                    compliance,
                    unilateral_slack,
                    visual_rope_slot,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor);
                    let actor_h = EntityHandle::new(raw, gen);
                    let _ = self.runner.upsert_xpbd_tether(
                        scene_id,
                        XpbdTetherConstraint {
                            id: tether_id,
                            endpoint_a: TetherEndpoint::world_point(anchor_world),
                            endpoint_b: TetherEndpoint::ActorBone {
                                actor: actor_h,
                                bone_id: resolve_bone_id(&bone_name),
                                inv_mass: 1.0,
                            },
                            max_length_m,
                            compliance,
                            unilateral_slack,
                            visual_rope_slot,
                        },
                    );
                }
                DeferredPluginAction::RemoveXpbdTether {
                    scene_id,
                    tether_id,
                } => {
                    let _ = self.runner.remove_xpbd_tether(scene_id, tether_id);
                }
                DeferredPluginAction::UpsertAppearanceSurface { actor_handle, desc } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor_h = EntityHandle::new(raw, gen);
                    if actor_h.is_valid() {
                        let to_mm_u16 = |v: f32| -> u16 {
                            if v.is_finite() && v > 0.0 {
                                v.round().clamp(1.0, 2000.0) as u16
                            } else {
                                0
                            }
                        };
                        let sock_n = (desc.socket_count as usize).min(desc.sockets.len());
                        let mut sockets = Vec::with_capacity(sock_n);
                        for s in &desc.sockets[..sock_n] {
                            if s.socket_hash != 0
                                && s.offset_local_m.iter().all(|v| v.is_finite())
                                && s.normal_local.iter().all(|v| v.is_finite())
                            {
                                sockets.push(backlot_stage::RuntimeSocketOverride {
                                    socket_hash: s.socket_hash,
                                    parent_bone_id: s.parent_bone_id,
                                    offset_local_m: s.offset_local_m,
                                    normal_local: s.normal_local,
                                    opening_radius_m: if s.opening_radius_m.is_finite() {
                                        s.opening_radius_m.max(0.0)
                                    } else {
                                        0.0
                                    },
                                });
                            }
                        }
                        self.runner.body_profiles_mut().upsert_runtime_surface(
                            actor_h,
                            backlot_stage::RuntimeAppearanceSurface {
                                directional_mm: backlot_stage::DirectionalBodyMetricsMm {
                                    chest_anterior_mm: to_mm_u16(desc.chest_anterior_mm),
                                    chest_posterior_mm: to_mm_u16(desc.chest_posterior_mm),
                                    chest_width_mm: to_mm_u16(desc.chest_width_mm),
                                    belly_anterior_mm: to_mm_u16(desc.belly_anterior_mm),
                                    belly_posterior_mm: to_mm_u16(desc.belly_posterior_mm),
                                    waist_width_mm: to_mm_u16(desc.waist_width_mm),
                                    pelvis_anterior_mm: to_mm_u16(desc.pelvis_anterior_mm),
                                    pelvis_posterior_mm: to_mm_u16(desc.pelvis_posterior_mm),
                                    hip_width_mm: to_mm_u16(desc.hip_width_mm),
                                    shoulder_width_mm: 0,
                                    arm_radius_mm: 0,
                                    thigh_radius_mm: 0,
                                },
                                age_norm: if desc.age_norm.is_finite() {
                                    desc.age_norm.clamp(0.0, 1.0)
                                } else {
                                    0.0
                                },
                                muscle_mass: if desc.muscle_mass.is_finite() {
                                    desc.muscle_mass.clamp(0.0, 1.0)
                                } else {
                                    0.5
                                },
                                body_fat: if desc.body_fat.is_finite() {
                                    desc.body_fat.clamp(0.0, 1.0)
                                } else {
                                    0.3
                                },
                                breast_volume: if desc.breast_volume.is_finite() {
                                    desc.breast_volume.clamp(0.0, 2.0)
                                } else {
                                    0.0
                                },
                                garment_support: if desc.garment_support.is_finite() {
                                    desc.garment_support.clamp(0.0, 1.0)
                                } else {
                                    0.0
                                },
                                sockets,
                                revision: 0,
                            },
                        );
                    }
                }
                DeferredPluginAction::ClearAppearanceSurface { actor_handle } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor_h = EntityHandle::new(raw, gen);
                    if actor_h.is_valid() {
                        self.runner.body_profiles_mut().clear_runtime_surface(actor_h);
                    }
                }
                DeferredPluginAction::TriggerEuphoria {
                    actor,
                    stiffness,
                    ..
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                        actor: EntityHandle::new(raw, gen),
                        body_part_mask: 0xFFFF_FFFF,
                        stiffness: stiffness.clamp(0.0, 1.0),
                        damping: 0.85,
                    });
                }
                DeferredPluginAction::ApplyActorImpulse {
                    actor,
                    impulse_ns,
                    bone_name,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor);
                    let len = (impulse_ns[0] * impulse_ns[0]
                        + impulse_ns[1] * impulse_ns[1]
                        + impulse_ns[2] * impulse_ns[2])
                        .sqrt();
                    let scale = if len > backlot_stage::MAX_SAFE_IMPULSE_NS {
                        backlot_stage::MAX_SAFE_IMPULSE_NS / len
                    } else {
                        1.0
                    };
                    let clamped = [
                        impulse_ns[0] * scale,
                        impulse_ns[1] * scale,
                        impulse_ns[2] * scale,
                    ];
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::Ped(PedCommand::ApplyImpulse {
                        actor: EntityHandle::new(raw, gen),
                        impulse_ns: clamped,
                        bone_id: bone_name.as_deref().map(resolve_bone_id),
                    }));
                }
                DeferredPluginAction::SetWantedLevel { level } => {
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::Ped(PedCommand::SetWantedLevel {
                        level: level.min(6),
                    }));
                }
                DeferredPluginAction::EmitShockingEvent {
                    event_type_hash,
                    world_pos,
                    radius_m,
                    source_actor,
                } => {
                    let src = source_actor.map(|s| {
                        let (r, g) = unpack_opaque_handle(s);
                        EntityHandle::new(r, g)
                    });
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::Ped(PedCommand::EmitShockingEvent {
                        event_type_hash,
                        world_pos,
                        radius_m,
                        source_actor: src,
                    }));
                }
                DeferredPluginAction::InstructPedReaction {
                    actor,
                    reaction_hash,
                    target,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor);
                    let tgt = target.map(|t| {
                        let (r, g) = unpack_opaque_handle(t);
                        EntityHandle::new(r, g)
                    });
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::Ped(PedCommand::InstructReaction {
                        actor: EntityHandle::new(raw, gen),
                        reaction_hash,
                        target: tgt,
                    }));
                }
                DeferredPluginAction::AdjustWorldReputation { delta } => {
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::Economy(
                        EconomyCommand::AdjustWorldReputation { delta },
                    ));
                }
                DeferredPluginAction::SetGarmentState { actor, slot, state } => {
                    if depth >= 4 || !self.allow_garment_write(actor) {
                        continue;
                    }
                    let (drawable, texture, thickness_mm) =
                        self.resolve_garment_variant(actor, slot, state);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::SetGarmentState {
                        actor,
                        slot,
                        state,
                        drawable,
                        texture,
                        thickness_mm,
                    });
                }
                DeferredPluginAction::SetCustomMeter {
                    actor_handle,
                    key,
                    value,
                    decay_per_sec,
                    min,
                    max,
                } => {
                    if let Some((_h, seed)) = self.resolve_actor_handle_seed_and_bind(actor_handle)
                    {
                        let _ = self.set_cast_custom_meter(
                            seed,
                            key,
                            CustomMeterState {
                                value,
                                decay_per_sec,
                                min,
                                max,
                            },
                        );
                    }
                }
                DeferredPluginAction::AddStatusTag {
                    actor_handle,
                    tag,
                    duration_sec,
                } => {
                    if let Some((_h, seed)) = self.resolve_actor_handle_seed_and_bind(actor_handle)
                    {
                        let expires_at = duration_sec.map(|d| self.main_snapshot.sim_time_sec + d);
                        Arc::make_mut(&mut self.cached_cast_view).apply_add_status_tag(
                            seed,
                            &tag,
                            expires_at,
                        );
                        self.enqueue_cast_mutation(CastMutation::AddStatusTag {
                            actor_seed: seed,
                            tag,
                            expires_at_sim_sec: expires_at,
                        });
                    }
                }
                DeferredPluginAction::RemoveStatusTag { actor_handle, tag } => {
                    if let Some((_h, seed)) = self.resolve_actor_handle_seed_and_bind(actor_handle)
                    {
                        Arc::make_mut(&mut self.cached_cast_view)
                            .apply_remove_status_tag(seed, &tag);
                        self.enqueue_cast_mutation(CastMutation::RemoveStatusTag {
                            actor_seed: seed,
                            tag,
                        });
                    }
                }
                DeferredPluginAction::SetPluginData {
                    plugin_id,
                    key,
                    value,
                } => {
                    let ok = Arc::make_mut(&mut self.cached_cast_view).apply_set_plugin_data(
                        &plugin_id,
                        &key,
                        value.clone(),
                    );
                    if ok {
                        self.enqueue_cast_mutation(CastMutation::SetPluginData {
                            plugin_id,
                            key,
                            value,
                        });
                    }
                }
                DeferredPluginAction::EmitCustomEvent {
                    sender_hash,
                    topic_hash,
                    actor_handle,
                    payload_hash,
                } => {
                    self.bridge_builtin_custom_event(topic_hash, actor_handle, payload_hash, in_tick);
                    if depth < 4 {
                        custom_events.push((
                            HookEvent::new(
                                HookKind::OnCustomEvent,
                                tick,
                                sender_hash,
                                actor_handle,
                                topic_hash,
                            ),
                            payload_hash,
                        ));
                    }
                }
                DeferredPluginAction::SetWearableProp {
                    actor_handle,
                    wearable_bits,
                    equipped,
                    prop_hash,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    let wearable = WearableFlags::from_bits_truncate(wearable_bits);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::SetWearableProp {
                        actor,
                        wearable,
                        equipped,
                        prop_hash,
                    });
                }
                DeferredPluginAction::AcquireLease {
                    actor_handle,
                    owner_hash,
                    scope,
                    priority,
                    ttl_sec,
                    emergency_mask,
                } => {
                    if let Some(parsed_scope) = LeaseScope::from_u8(scope) {
                        let (raw, gen) = unpack_opaque_handle(actor_handle);
                        let entity = EntityHandle::new(raw, gen);
                        let out_cmds = if in_tick {
                            &mut self.cmd_scratch
                        } else {
                            &mut self.pending_init_cmds
                        };
                        let _ = self.leases.acquire(
                            entity,
                            owner_hash,
                            parsed_scope,
                            priority,
                            ttl_sec,
                            EmergencyReleaseMask::from_bits_truncate(emergency_mask),
                            out_cmds,
                        );
                    }
                }
                DeferredPluginAction::ReleaseOwnerLeases { owner_hash } => {
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    let _ = self.leases.release_owner(owner_hash, out_cmds);
                }
                DeferredPluginAction::ProposeConsequence {
                    plugin_id_hash,
                    target_actor,
                    category_hash,
                    consequence_hash,
                    priority,
                    weight,
                    handoff_scene_hash,
                } => {
                    let (raw, gen) = unpack_opaque_handle(target_actor);
                    let target = EntityHandle::new(raw, gen);
                    let _ = self.consequences.submit(ConsequenceProposal {
                        plugin_id_hash,
                        target_actor: target,
                        category_hash,
                        consequence_hash,
                        priority,
                        weight,
                        handoff_scene_hash,
                    });
                }
                DeferredPluginAction::SetLethalInterception {
                    actor_handle,
                    enabled,
                    floor_health_norm,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::SetLethalInterception {
                        actor,
                        enabled,
                        floor_health_norm,
                    });
                }
                DeferredPluginAction::SetBidirectionalPacify {
                    actor_a,
                    actor_b,
                    pacified,
                    clear_combat,
                } => {
                    let (ra, ga) = unpack_opaque_handle(actor_a);
                    let (rb, gb) = unpack_opaque_handle(actor_b);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::SetBidirectionalPacify {
                        a: EntityHandle::new(ra, ga),
                        b: EntityHandle::new(rb, gb),
                        pacified,
                        clear_combat,
                    });
                }
                DeferredPluginAction::PromoteActorVip {
                    actor_handle,
                    alias,
                } => {
                    if let Some((handle, seed)) =
                        self.resolve_actor_handle_seed_and_bind(actor_handle)
                    {
                        let sig = self
                            .main_snapshot
                            .actors
                            .iter()
                            .find(|a| a.handle == handle)
                            .map(|a| ActorSignature {
                                archetype_hash: a.archetype_hash,
                                skeleton_hash: 0,
                                outfit_hash: a.outfit_hash,
                                wearables_bits: a.wearables.bits(),
                                alias,
                            });
                        Arc::make_mut(&mut self.cached_cast_view).apply_promote_actor(
                            seed,
                            ActorTier::Vip,
                            sig.clone(),
                        );
                        self.enqueue_cast_mutation(CastMutation::PromoteActorVip {
                            actor_seed: seed,
                            tier: ActorTier::Vip,
                            signature: sig,
                        });
                    }
                }
                DeferredPluginAction::SetGameTimer {
                    actor_handle,
                    key,
                    delay_game_sec,
                    repeat_sec,
                } => {
                    if let Some((_h, seed)) = self.resolve_actor_handle_seed_and_bind(actor_handle)
                    {
                        self.enqueue_cast_mutation(CastMutation::SetGameTimer {
                            actor_seed: seed,
                            key,
                            delay_game_sec,
                            repeat_sec,
                        });
                    }
                }
                DeferredPluginAction::RegisterHotkey {
                    owner_id,
                    owner_name,
                    action_id_hash,
                    label,
                    vk_code,
                    modifiers,
                    allow_conflict,
                } => {
                    let chord =
                        KeyChord::new(vk_code, KeyModifiers::from_bits_truncate(modifiers).bits());
                    let _ = self.hotkeys.register(HotkeyRegistration {
                        action_id_hash,
                        owner_id,
                        owner_name,
                        label,
                        default_chord: chord,
                        active_chord: chord,
                        allow_conflict,
                    });
                }
                DeferredPluginAction::RemovePrompt { id_hash } => {
                    self.ui_registry.remove_prompt(id_hash);
                }
                DeferredPluginAction::SetPromptState {
                    id_hash,
                    visible,
                    enabled,
                } => {
                    self.ui_registry.set_prompt_state(id_hash, visible, enabled);
                }
                DeferredPluginAction::InjectGameEvent {
                    event_hash,
                    source_actor,
                    target_actor,
                    pos_xyz,
                    radius_m,
                } => {
                    let source_opt = (source_actor != 0).then(|| {
                        let (r, g) = unpack_opaque_handle(source_actor);
                        EntityHandle::new(r, g)
                    });
                    let target_opt = (target_actor != 0).then(|| {
                        let (r, g) = unpack_opaque_handle(target_actor);
                        EntityHandle::new(r, g)
                    });
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::InjectGameEvent {
                        event_hash,
                        source_actor: source_opt,
                        target_actor: target_opt,
                        world_pos: pos_xyz,
                        radius_m,
                    });
                    self.event_pipeline.record_injected();
                    self.sniffer_log.push_event(
                        InterceptedGameEvent {
                            tick,
                            source: EventSource::CustomInjected,
                            event_type_hash: event_hash,
                            source_actor: source_opt,
                            target_actor: target_opt,
                            world_pos: pos_xyz,
                            radius_m,
                            payload_u64: 0,
                        },
                        "injected",
                    );
                }
                DeferredPluginAction::PlayClip {
                    owner_id,
                    actor_handle,
                    clip_ref,
                    looping,
                    rate,
                    blend_in_sec,
                    blend_out_sec,
                    bone_mask,
                    additive,
                    duration_sec,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    let _ = self.play_clip_owned_into(
                        actor,
                        owner_id,
                        &clip_ref,
                        DirectClipOptions {
                            looping,
                            rate,
                            blend_in_sec,
                            blend_out_sec,
                            bone_mask,
                            additive,
                            duration_sec,
                        },
                        in_tick,
                    );
                }
                DeferredPluginAction::StopClip {
                    actor_handle,
                    blend_out_sec,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    let _ = self.stop_clip_into(actor, blend_out_sec, in_tick);
                }
                DeferredPluginAction::PlayAudio {
                    owner_id: _,
                    request_id,
                    path_or_id,
                    actor_handle,
                    bone_name,
                    pos_xyz,
                    volume,
                    pitch,
                    looping,
                    bus,
                    lipsync,
                } => match self.resolve_and_decode_audio(&path_or_id) {
                    Ok((clip, ovr)) => {
                        let resolved_bus = ovr
                            .as_ref()
                            .map_or_else(|| AudioBus::from_canonical_name(&bus), |o| o.bus);
                        let effective_vol =
                            volume * ovr.as_ref().map_or(1.0, |o| o.volume_scale);
                        let effective_pitch =
                            pitch * ovr.as_ref().map_or(1.0, |o| o.pitch_scale);
                        let effective_lipsync =
                            lipsync || ovr.as_ref().is_some_and(|o| o.enable_lipsync);
                        let attachment = if let Some(ah) = actor_handle {
                            let (raw, gen) = unpack_opaque_handle(ah);
                            AudioAttachment::Entity {
                                handle: EntityHandle::new(raw, gen),
                                bone_id: bone_name.as_deref().map(resolve_bone_id),
                                offset: pos_xyz.unwrap_or([0.0; 3]),
                            }
                        } else if let Some(pos) = pos_xyz {
                            AudioAttachment::WorldPosition(pos)
                        } else {
                            AudioAttachment::NonSpatial
                        };
                        let voice_id = self.audio.play(AudioPlayRequest {
                            clip,
                            bus: resolved_bus,
                            attachment,
                            volume: effective_vol,
                            pitch: effective_pitch,
                            looping,
                            enable_lipsync: effective_lipsync,
                            ..AudioPlayRequest::default()
                        });
                        if voice_id != 0 {
                            self.audio_handle_map.insert(request_id, voice_id);
                        }
                    }
                    Err(err) => {
                        self.log_msg(
                            "WARN",
                            "audio",
                            &format!("play_audio `{path_or_id}` failed: {err}"),
                        );
                    }
                },
                DeferredPluginAction::StopAudio { voice_id } => {
                    let engine_id = self.audio_handle_map.remove(&voice_id).unwrap_or(voice_id);
                    self.audio.stop(engine_id);
                }
                DeferredPluginAction::SetRadioStation { station_id } => {
                    let _ = self.radio.tune(station_id.as_deref());
                }
                DeferredPluginAction::AskText {
                    owner_id,
                    prompt_id,
                    title,
                    placeholder,
                    initial_value,
                    max_len,
                } => {
                    let _ = self.text_prompts.enqueue(TextPromptRequest {
                        prompt_id_hash: hash_canonical_str(&prompt_id),
                        prompt_id,
                        owner_id,
                        title,
                        placeholder,
                        initial_value,
                        max_len,
                    });
                }
            }
        }
        for (ev, payload_hash) in custom_events {
            let prev_payload = self.active_custom_event_payload_hash;
            self.active_custom_event_payload_hash = payload_hash;
            let _ = self.dispatch_hook_into_depth(&ev, in_tick, depth + 1, false, 0.0);
            self.active_custom_event_payload_hash = prev_payload;
        }
    }

    fn parse_control_action_hash(hint: &str) -> u32 {
        let trimmed = hint.trim();
        if trimmed.is_empty() {
            return 0;
        }
        if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
            if let Ok(val) = u32::from_str_radix(hex, 16) {
                return val;
            }
        }
        joaat(trimmed)
    }

    fn sync_ui_prompts_into(&mut self) {
        let (current_prompts, total_pages) = self.ui_registry.paginated_visible_prompts(
            self.prompt_page_index,
            backlot_sdk::MAX_VISIBLE_MOD_PROMPTS_PER_PAGE,
        );
        self.prompt_page_index %= total_pages.max(1);
        let mut live_ids = BTreeSet::new();
        for p in current_prompts {
            live_ids.insert(p.id_hash);
            if self.synced_prompts.get(&p.id_hash) != Some(&p) {
                let (mode, hold_ms) = p.mode.to_wire_code();
                let target_entity = p.target_entity.filter(|&h| h != 0).map(|h| {
                    let (raw, gen) = unpack_opaque_handle(h);
                    EntityHandle::new(raw, gen)
                });
                self.cmd_scratch.push(SceneCommand::SyncNativePrompt {
                    prompt_id: p.id_hash,
                    control_action_hash: Self::parse_control_action_hash(&p.input_hint),
                    label: p.label.clone(),
                    mode,
                    hold_ms,
                    target_entity,
                    group_id: p.group_id,
                    tab_index: p.tab_index,
                    visible: p.visible,
                    enabled: p.enabled,
                });
                self.synced_prompts.insert(p.id_hash, p);
            }
        }
        let removed: Vec<u64> = self
            .synced_prompts
            .keys()
            .copied()
            .filter(|id| !live_ids.contains(id))
            .collect();
        for prompt_id in removed {
            self.synced_prompts.remove(&prompt_id);
            self.cmd_scratch
                .push(SceneCommand::RemoveNativePrompt { prompt_id });
        }
    }

    /// Execute one host simulation tick wrapped in `catch_unwind` so a panic inside any
    /// subsystem or plugin never aborts the host game process.
    pub fn guarded_tick(&mut self, tick: TickId) -> bool {
        let tick_start = std::time::Instant::now();
        let mut timing = TickTimingBreakdown::default();

        let res = catch_unwind(AssertUnwindSafe(|| {
            let pre_tick_pending_len = self.pending_init_cmds.len();
            self.last_tick = tick;
            self.cmd_scratch.clear();
            self.stamped_scratch.clear();
            if !self.bridge_anim_names_synced {
                self.register_pack_anim_names();
                self.bridge_anim_names_synced = true;
            }

            let t_brg = std::time::Instant::now();
            self.bridge.capture_snapshot(tick, &mut self.main_snapshot);
            #[cfg(feature = "menu")]
            {
                self.reconcile_bodies();
                self.probe_next_startup_body(backlot_native::safety_gate::global_safety_gate());
                self.poll_test_actor();
                self.sync_stage_director(tick, self.main_snapshot.delta_sec);
            }
            timing.bridge_us = timing
                .bridge_us
                .saturating_add(t_brg.elapsed().as_micros() as u64);
            self.crash_ring.push(tick, "tick_start", "backlot-asi");
            record_veh_breadcrumb(tick, "tick_start", "backlot-asi");

            let t_hooks0 = std::time::Instant::now();
            // Emit entity lifecycle notifications for newly spawned / despawned actors.
            let mut current_handles = BTreeSet::new();
            let mut created_actors = Vec::new();
            for actor in &self.main_snapshot.actors {
                let opaque = pack_opaque_handle(actor.handle.raw, actor.handle.gen);
                current_handles.insert(opaque);
                if !self.known_actor_handles.contains(&opaque) {
                    created_actors.push((opaque, actor.archetype_hash));
                }
            }
            let removed_actors: Vec<u64> = self
                .known_actor_handles
                .difference(&current_handles)
                .copied()
                .collect();
            self.known_actor_handles = current_handles;
            if self.hooks.has_active_listeners(HookKind::OnEntityCreated) {
                for (opaque, archetype_hash) in created_actors {
                    let ev = HookEvent::new(HookKind::OnEntityCreated, tick, 0, opaque, archetype_hash);
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }
            if self.hooks.has_active_listeners(HookKind::OnEntityRemoved) {
                for opaque in removed_actors {
                    let ev = HookEvent::new(HookKind::OnEntityRemoved, tick, 0, opaque, 0);
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }

            // Evaluate inbound bridge events through EventInterceptionPipeline and plugin hooks.
            self.last_evaluated_events.clear();
            let inbound_events = self.bridge.drain_inbound_events();
            for inbound in inbound_events {
                match self.evaluate_game_event(inbound.clone()) {
                    EventInterceptionDecision::Allow => self.last_evaluated_events.push(inbound),
                    EventInterceptionDecision::Rewrite(rw) => self.last_evaluated_events.push(rw),
                    EventInterceptionDecision::Drop => {}
                }
            }

            // Intercept lethal damage for actors flagged LETHAL_PENDING and resolve defeat consequences.
            let lethal_actors: Vec<(EntityHandle, u64)> = self
                .main_snapshot
                .actors
                .iter()
                .filter(|a| a.flags.contains(ActorStateFlags::LETHAL_PENDING))
                .map(|a| (a.handle, a.actor_seed))
                .collect();
            for (handle, actor_seed) in lethal_actors {
                let opaque = pack_opaque_handle(handle.raw, handle.gen);
                let pre_ev = HookEvent::new(HookKind::OnPreDeath, tick, 0, opaque, 0);
                if self.dispatch_hook_into(&pre_ev, true) != Ok(HookResult::Handled) {
                    let defeat_cat = hash_canonical_str("defeat");
                    let resolve_ev = HookEvent::new(
                        HookKind::OnConsequenceResolve,
                        tick,
                        0,
                        opaque,
                        defeat_cat,
                    );
                    let _ = self.dispatch_hook_into(&resolve_ev, true);
                    if let Some(res) =
                        self.consequences
                            .resolve_for(handle, defeat_cat, tick ^ actor_seed)
                    {
                        let handoff_ev = HookEvent::new(
                            HookKind::OnHandoff,
                            tick,
                            res.winner.handoff_scene_hash,
                            opaque,
                            res.winner.consequence_hash,
                        );
                        let _ = self.dispatch_hook_into(&handoff_ev, true);
                    }
                }
            }

            // Drain any commands emitted asynchronously by the off-thread 1Hz cast worker.
            self.cast_cmd_consumer
                .drain_into(&mut self.stamped_scratch);

            // Non-blocking refresh of the latest CastReadView + SimProposals (never overwrite pending CoW).
            if let Ok(rv) = self.worker_shared.read_view.try_lock() {
                if rv.0 >= self.local_mutation_seq {
                    self.cached_cast_view = Arc::clone(&rv.1);
                }
            }
            self.proposals_scratch.clear();
            if let Ok(mut props) = self.worker_shared.proposals.try_lock() {
                self.proposals_scratch.extend(props.drain(..));
            }
            for idx in 0..self.proposals_scratch.len() {
                match self.proposals_scratch[idx].clone() {
                    SimProposal::EmergencyAbortActor { actor, .. } => {
                        let is_dead = self
                            .main_snapshot
                            .actors
                            .iter()
                            .find(|a| a.handle == actor)
                            .is_some_and(|a| a.flags.contains(ActorStateFlags::DEAD));
                        self.runner
                            .scene_ids_for_actor(actor, &mut self.abort_scenes_scratch);
                        for i in 0..self.abort_scenes_scratch.len() {
                            let sid = self.abort_scenes_scratch[i];
                            if !is_dead && self.runner.scene_allows_combat_or_downed(sid) {
                                continue;
                            }
                            if self.runner.abort_scene(
                                &mut self.manifests,
                                sid,
                                &mut self.cmd_scratch,
                            ) {
                                self.crash_ring
                                    .push(tick, "cast_emergency_abort", "backlot-cast");
                                self.dispatch_scene_end_into(sid, tick, true);
                            }
                        }
                    }
                    SimProposal::WitnessReported {
                        witness,
                        subject,
                        tag,
                    } => {
                        let ev = HookEvent::new(
                            HookKind::OnWitnessAlert,
                            tick,
                            pack_opaque_handle(witness.raw, witness.gen),
                            pack_opaque_handle(subject.raw, subject.gen),
                            tag,
                        );
                        let _ = self.dispatch_hook_into(&ev, true);
                    }
                    SimProposal::GameTimerFired {
                        actor_seed,
                        timer_key,
                    } => {
                        let actor_opaque = self.actor_opaque_by_seed(actor_seed);
                        let ev = HookEvent::new(
                            HookKind::OnGameTimer,
                            tick,
                            0,
                            actor_opaque,
                            hash_canonical_str(&timer_key),
                        );
                        let _ = self.dispatch_hook_into(&ev, true);
                    }
                    SimProposal::QuestStageChanged {
                        quest_id,
                        from_stage: _,
                        to_stage,
                    } => {
                        let player_opaque = self.current_player_opaque();
                        self.emit_system_custom_event(
                            tick,
                            &quest_id,
                            "backlot:quest_stage_changed",
                            player_opaque,
                            hash_canonical_str(&to_stage),
                        );
                    }
                    SimProposal::QuestAliasRebound {
                        quest_id,
                        alias_id,
                        actor_seed,
                    } => {
                        let actor_opaque = self.actor_opaque_by_seed(actor_seed);
                        self.emit_system_custom_event(
                            tick,
                            &quest_id,
                            "backlot:quest_alias_rebound",
                            actor_opaque,
                            hash_canonical_str(&alias_id),
                        );
                    }
                }
            }

            #[cfg(feature = "menu")]
            {
                let system_owner = hash_canonical_str("backlot.system");
                let menu_actions = self.menu_host.drain_actions();
                if !menu_actions.is_empty() {
                    self.hook_query_cold_dirty = true;
                    let has_plugin_action = menu_actions.iter().any(|a| a.owner_id != system_owner);
                    if has_plugin_action {
                        if let Some(path) = self.menu_settings_path.clone() {
                            let _ = self.save_menu_settings(&path);
                        }
                    }
                    for act in menu_actions {
                        if act.owner_id == system_owner {
                            self.handle_builtin_system_action(act.item_id_hash);
                        } else {
                            let ev = HookEvent::new(HookKind::OnMenuAction, tick, 0, 0, act.item_id_hash);
                            let _ = self.dispatch_hook_into(&ev, true);
                        }
                    }
                }
            }

            // Compute frame delta for Tier 2 (OnTickSim) & Tier 3 (OnFrame) periodic hooks.
            let frame_dt_sec = match self.last_frame_sim_time_sec {
                None => 1.0 / 60.0,
                Some(prev) => {
                    let diff = self.main_snapshot.sim_time_sec - prev;
                    if diff > 1e-9 {
                        diff
                    } else if diff.abs() <= 1e-9 {
                        1.0 / 60.0
                    } else {
                        self.sim_tick_accum_sec = 0.0;
                        1.0 / 60.0
                    }
                }
            };
            self.last_frame_sim_time_sec = Some(self.main_snapshot.sim_time_sec);

            // Trigger off-thread 1Hz sweep via triple-buffered snapshot using sim_time_sec.
            let prev_1hz = self.last_1hz_sim_time_sec;
            let due_1hz = match prev_1hz {
                None => true,
                Some(prev) => {
                    self.main_snapshot.sim_time_sec + 1e-6 < prev
                        || (self.main_snapshot.sim_time_sec - prev) >= 1.0 - 1e-6
                        || (self.main_snapshot.sim_time_sec == prev && tick.is_multiple_of(60))
                }
            };
            if due_1hz {
                let dt_1hz_sec = match prev_1hz {
                    Some(prev) if self.main_snapshot.sim_time_sec > prev => {
                        (self.main_snapshot.sim_time_sec - prev) as f32
                    }
                    _ => 1.0,
                };
                self.last_1hz_sim_time_sec = Some(self.main_snapshot.sim_time_sec);
                self.hook_query_cold_dirty = true;
                let src = &self.main_snapshot;
                self.snapshot_writer.write_and_publish(|dst| {
                    dst.clone_from(src);
                });

                {
                    let mut ctrl = match self.worker_shared.control.lock() {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                    self.runner
                        .active_scene_actor_tags(&mut ctrl.active_actor_tags);
                    ctrl.requested_epoch += 1;
                    self.worker_shared.wake.notify_all();
                }

                if self.hooks.has_active_listeners(HookKind::OnTick1Hz) {
                    let ev = HookEvent::new(
                        HookKind::OnTick1Hz,
                        tick,
                        0,
                        0,
                        pack_delta_us(dt_1hz_sec),
                    );
                    let _ = self.dispatch_hook_into_depth(&ev, true, 0, false, dt_1hz_sec);
                }
            }

            // Tier 2 (OnTickSim): fixed-timestep accumulator (default 20 Hz), capped to at most 1 fire/frame,
            // zero-cost skipped when no active listeners are registered.
            if self.hooks.has_active_listeners(HookKind::OnTickSim) {
                let step_sec = 1.0 / (self.sim_tick_hz.clamp(MIN_SIM_TICK_HZ, MAX_SIM_TICK_HZ) as f64);
                let clamped_dt = frame_dt_sec.min(MAX_SIM_TICK_ACCUM_DELTA_SEC);
                self.sim_tick_accum_sec = (self.sim_tick_accum_sec + clamped_dt).min(step_sec * 2.0);
                if self.sim_tick_accum_sec + 1e-6 >= step_sec {
                    self.sim_tick_accum_sec = (self.sim_tick_accum_sec - step_sec).clamp(0.0, step_sec);
                    let step_f32 = step_sec as f32;
                    let ev = HookEvent::new(
                        HookKind::OnTickSim,
                        tick,
                        0,
                        0,
                        pack_delta_us(step_f32),
                    );
                    let _ = self.dispatch_hook_into_hot(&ev, true, step_f32);
                }
            } else {
                self.sim_tick_accum_sec = 0.0;
            }

            // Tier 3 (OnFrame): per-frame opt-in hook, zero-cost skipped when no active listeners are registered.
            if self.hooks.has_active_listeners(HookKind::OnFrame) {
                let clamped_frame_dt = frame_dt_sec.min(MAX_SIM_TICK_ACCUM_DELTA_SEC) as f32;
                let ev = HookEvent::new(
                    HookKind::OnFrame,
                    tick,
                    0,
                    0,
                    pack_delta_us(clamped_frame_dt),
                );
                let _ = self.dispatch_hook_into_hot(&ev, true, clamped_frame_dt);
            }
            timing.hooks_us = timing
                .hooks_us
                .saturating_add(t_hooks0.elapsed().as_micros() as u64);

            #[cfg(feature = "menu")]
            {
                let disabled_alerts: Vec<(u64, String)> = self
                    .hooks
                    .profiler_snapshot()
                    .into_iter()
                    .filter(|p| p.disabled_hooks > 0)
                    .map(|p| (p.plugin_id_hash, p.plugin_id))
                    .collect();
                for (pid_hash, pid) in disabled_alerts {
                    if self.known_disabled_hooks.insert((pid_hash, pid.clone())) {
                        self.push_toast_error(
                            "Circuit Breaker Tripped",
                            format!("Disabled crashing hook in `{pid}`."),
                        );
                    }
                }
                self.toasts.tick(frame_dt_sec as f32);
            }

            let t_stage0 = std::time::Instant::now();
            let tick_dt = if frame_dt_sec.is_finite() && frame_dt_sec > 0.0 {
                frame_dt_sec as f32
            } else {
                0.016
            };
            // Advance synchronous Stage 2 scenes and emit OnSceneEnd for any completed/aborted scenes.
            self.runner
                .active_scene_ids(&mut self.active_scene_ids_scratch);
            self.ground_probe_actors_scratch.clear();
            self.runner
                .active_scene_actors(&mut self.ground_probe_actors_scratch);
            self.ground_probes_map.clear();
            if !self.ground_probe_actors_scratch.is_empty() {
                self.ground_probe_reqs_scratch.clear();
                let mut probed_handles: Vec<EntityHandle> =
                    Vec::with_capacity(self.ground_probe_actors_scratch.len());
                for &ah in &self.ground_probe_actors_scratch {
                    if let Some(actor) = self.main_snapshot.actors.iter().find(|a| a.handle == ah) {
                        let bones = self.main_snapshot.bones_for(actor);
                        let rays = build_foot_ground_probes(actor, bones, &[ah]);
                        self.ground_probe_reqs_scratch.extend_from_slice(&rays);
                        probed_handles.push(ah);
                    }
                }
                if !self.ground_probe_reqs_scratch.is_empty() {
                    let hits = self
                        .bridge
                        .probe_world_batch(&self.ground_probe_reqs_scratch);
                    for (idx, ah) in probed_handles.into_iter().enumerate() {
                        let base = idx * 4;
                        let arr = [
                            hits.get(base).copied().flatten(),
                            hits.get(base + 1).copied().flatten(),
                            hits.get(base + 2).copied().flatten(),
                            hits.get(base + 3).copied().flatten(),
                        ];
                        if arr.iter().any(Option::is_some) {
                            self.ground_probes_map.insert(ah, arr);
                        }
                    }
                }
            }
            struct RuntimeMicroHooksAdapter<'a>(&'a HookDispatcher);
            impl backlot_stage::MicroSolveHooks for RuntimeMicroHooksAdapter<'_> {
                fn on_scene_intent(&self, intent: &backlot_stage::MicroSolveIntent) {
                    let abi_ctx = backlot_sdk::MicroSolveContext {
                        struct_size: std::mem::size_of::<backlot_sdk::MicroSolveContext>() as u32,
                        interaction_flags: intent.interaction_flags,
                        scene_handle: intent.scene_id,
                        node_hash: intent.node_hash,
                        actor_a_handle: if intent.actor_a.is_valid() {
                            pack_opaque_handle(intent.actor_a.raw, intent.actor_a.gen)
                        } else {
                            0
                        },
                        actor_b_handle: if intent.actor_b.is_valid() {
                            pack_opaque_handle(intent.actor_b.raw, intent.actor_b.gen)
                        } else {
                            0
                        },
                        socket_hash: intent.socket_hash,
                        dt_sec: intent.dt_sec,
                        intensity: intent.intensity,
                        lod_tier: intent.lod_tier,
                        posture_in: intent.posture_in,
                        posture_out: intent.posture_out,
                        phase_event: intent.phase_event,
                        _pad0: 0,
                    };
                    self.0.dispatch_micro_scene_intent(&abi_ctx);
                }

                fn on_pre_ik(
                    &self,
                    intent: &backlot_stage::MicroSolveIntent,
                ) -> backlot_stage::MicroSolvePreIkHint {
                    let abi_ctx = backlot_sdk::MicroSolveContext {
                        struct_size: std::mem::size_of::<backlot_sdk::MicroSolveContext>() as u32,
                        interaction_flags: intent.interaction_flags,
                        scene_handle: intent.scene_id,
                        node_hash: intent.node_hash,
                        actor_a_handle: if intent.actor_a.is_valid() {
                            pack_opaque_handle(intent.actor_a.raw, intent.actor_a.gen)
                        } else {
                            0
                        },
                        actor_b_handle: if intent.actor_b.is_valid() {
                            pack_opaque_handle(intent.actor_b.raw, intent.actor_b.gen)
                        } else {
                            0
                        },
                        socket_hash: intent.socket_hash,
                        dt_sec: intent.dt_sec,
                        intensity: intent.intensity,
                        lod_tier: intent.lod_tier,
                        posture_in: intent.posture_in,
                        posture_out: intent.posture_out,
                        phase_event: intent.phase_event,
                        _pad0: 0,
                    };
                    let raw = self.0.dispatch_micro_pre_ik(&abi_ctx);
                    let mut overrides = [backlot_stage::MicroSolveSocketPose::default(); 4];
                    let cnt = (raw.contact_override_count as usize).min(4);
                    for (dst, src) in overrides.iter_mut().zip(raw.contact_overrides.iter()).take(cnt)
                    {
                        *dst = backlot_stage::MicroSolveSocketPose {
                            socket_hash: src.socket_hash,
                            parent_bone_id: src.parent_bone_id,
                            offset_local_m: src.offset_local_m,
                            normal_local: src.normal_local,
                            opening_radius_m: src.opening_radius_m,
                        };
                    }
                    backlot_stage::MicroSolvePreIkHint {
                        has_pelvis_delta: raw.has_pelvis_delta != 0,
                        pelvis_delta_mm: raw.pelvis_delta_mm,
                        pelvis_pitch_delta_rad: raw.pelvis_pitch_delta_rad,
                        contact_override_count: cnt as u8,
                        contact_overrides: overrides,
                    }
                }

                fn on_post_ik(&self, intent: &backlot_stage::MicroSolveIntent) {
                    let abi_ctx = backlot_sdk::MicroSolveContext {
                        struct_size: std::mem::size_of::<backlot_sdk::MicroSolveContext>() as u32,
                        interaction_flags: intent.interaction_flags,
                        scene_handle: intent.scene_id,
                        node_hash: intent.node_hash,
                        actor_a_handle: if intent.actor_a.is_valid() {
                            pack_opaque_handle(intent.actor_a.raw, intent.actor_a.gen)
                        } else {
                            0
                        },
                        actor_b_handle: if intent.actor_b.is_valid() {
                            pack_opaque_handle(intent.actor_b.raw, intent.actor_b.gen)
                        } else {
                            0
                        },
                        socket_hash: intent.socket_hash,
                        dt_sec: intent.dt_sec,
                        intensity: intent.intensity,
                        lod_tier: intent.lod_tier,
                        posture_in: intent.posture_in,
                        posture_out: intent.posture_out,
                        phase_event: intent.phase_event,
                        _pad0: 0,
                    };
                    self.0.dispatch_micro_post_ik(&abi_ctx);
                }
            }
            // A plugin can start another scene after F9 input, before this very tick.
            #[cfg(feature = "menu")]
            self.reconcile_preview();
            let micro_adapter = self
                .hooks
                .has_micro_solve_hooks()
                .then_some(RuntimeMicroHooksAdapter(&self.hooks));
            self.runner.tick_with_ground_probes_and_micro_hooks(
                &self.main_snapshot,
                &mut self.manifests,
                self.cached_cast_view.as_ref(),
                Some(&self.nudges),
                Some(&self.bclip_library),
                (!self.ground_probes_map.is_empty()).then_some(&self.ground_probes_map),
                micro_adapter
                    .as_ref()
                    .map(|a| a as &dyn backlot_stage::MicroSolveHooks),
                &mut self.cmd_scratch,
            );
            #[cfg(feature = "menu")]
            self.record_preview_contacts(tick);
            {
                let deform_buf = self.runner.active_deform_buffer();
                let active_backend = match backlot_native::active_render_backend() {
                    backlot_native::ActiveRenderBackend::Dx12 => {
                        backlot_native::Tier2GraphicsBackend::DirectX12
                    }
                    backlot_native::ActiveRenderBackend::Vulkan => {
                        backlot_native::Tier2GraphicsBackend::Vulkan
                    }
                    backlot_native::ActiveRenderBackend::None => {
                        backlot_native::Tier2GraphicsBackend::CpuReference
                    }
                };
                let deform_queue = backlot_native::global_deform_queue();
                deform_queue.set_active_backend(active_backend);
                if !deform_buf.actors.is_empty()
                    || deform_queue.has_published()
                    || !self.prev_tier2_snapshot.actors.is_empty()
                {
                    self.curr_tier2_snapshot
                        .clear_for_tick(deform_buf.tick, active_backend);
                    self.curr_tier2_snapshot.set_previous_frame(
                        self.prev_tier2_snapshot.tick,
                        &self.prev_tier2_snapshot.actors,
                        &self.prev_tier2_snapshot.primitives,
                    );
                    let mut actor_prims = [backlot_native::NativeDeformFieldPod::default();
                        backlot_native::MAX_TIER2_PRIMITIVES_PER_ACTOR];
                    for entry in &deform_buf.actors {
                        let mut count = 0usize;
                        for pod in deform_buf.iter_primitives_for_slot(entry.actor_slot) {
                            if count >= backlot_native::MAX_TIER2_PRIMITIVES_PER_ACTOR {
                                break;
                            }
                            actor_prims[count] =
                                backlot_native::NativeDeformFieldPod::from_bytes(&pod.to_bytes());
                            count += 1;
                        }
                        let (actor_entity_ptr, _skeleton_signature) = self
                            .bridge
                            .resolve_actor_native_binding(entry.actor_id)
                            .unwrap_or((0, 0));
                        let _ = self.curr_tier2_snapshot.push_actor_primitives(
                            backlot_native::Tier2ActorBinding {
                                actor: entry.actor_id,
                                actor_slot: entry.actor_slot,
                                actor_entity_ptr,
                                vertex_buffer_hash: 0,
                                primitive_offset: 0,
                                primitive_count: 0,
                                tier1_region_mask: entry.tier1_coverage.tier1_region_mask,
                            },
                            &actor_prims[..count],
                        );
                    }
                    let _ = deform_queue.publish_snapshot(&self.curr_tier2_snapshot);
                    self.prev_tier2_snapshot
                        .copy_from_reusing_capacity(&self.curr_tier2_snapshot);
                }
            }
            #[cfg(feature = "menu")]
            self.reconcile_preview();
            self.publish_custom_meshes(tick);
            for marker in self.runner.drain_bclip_markers() {
                if marker.kind == BclipMarkerKind::AudioCue && !marker.name.is_empty() {
                    self.audio_cue_names
                        .insert(hash_canonical_str(&marker.name), marker.name);
                }
            }
            let approach_failures = self.runner.drain_approach_failures();
            if !approach_failures.is_empty() {
                for (sid, actor, reason_hash) in approach_failures {
                    self.log_msg(
                        "WARN",
                        "scene_runner",
                        &format!(
                            "approach timed out (scene_instance={sid}, mover={}:{}, scene_hash=0x{reason_hash:016X})",
                            actor.raw, actor.gen
                        ),
                    );
                    self.push_toast_info(
                        "Scene Approach Timed Out",
                        "Could not reach target — move closer on clear ground and try again",
                    );
                    if self.hooks.has_active_listeners(HookKind::OnApproachFailed) {
                        let ev = HookEvent::new(
                            HookKind::OnApproachFailed,
                            tick,
                            sid,
                            pack_opaque_handle(actor.raw, actor.gen),
                            reason_hash,
                        );
                        let _ = self.dispatch_hook_into_hot(&ev, true, 0.0);
                    }
                }
            }
            {
                let cur_snap = self.manifests.current();
                self.direct_clips.tick(
                    &self.main_snapshot,
                    &self.runner,
                    Some(&self.bclip_library),
                    Some(&mut self.manifests.ledger),
                    &mut self.cmd_scratch,
                );
                let excluded = self.direct_clips.active_actors();
                self.layer_runner.tick_with_exclusions(
                    &self.main_snapshot,
                    &cur_snap,
                    self.cached_cast_view.as_ref(),
                    &self.runner,
                    &excluded,
                    Some(&self.bclip_library),
                    &mut self.cmd_scratch,
                );
            }
            let active_scene_actors: Vec<EntityHandle> = self
                .main_snapshot
                .actors
                .iter()
                .filter(|a| self.runner.is_actor_in_scene(a.handle))
                .map(|a| a.handle)
                .collect();
            let _ = self.leases.tick(
                &self.main_snapshot,
                &active_scene_actors,
                &mut self.cmd_scratch,
            );
            self.step_first_person_stabilizer_tick(tick_dt);
            timing.stage_us = timing
                .stage_us
                .saturating_add(t_stage0.elapsed().as_micros() as u64);

            let t_cast0 = std::time::Instant::now();
            let mut quest_events = Vec::new();
            self.diff_player_and_zone_events(tick, &mut quest_events);
            let quest_out = self.quests.tick(
                &self.main_snapshot,
                self.cached_cast_view.registry(),
                self.cached_cast_view.as_ref(),
                &quest_events,
            );
            if !quest_out.commands.is_empty() {
                self.cmd_scratch.extend(quest_out.commands);
            }
            for (quest_id, _from_stage, to_stage) in quest_out.stage_changes {
                let player_opaque = self.current_player_opaque();
                self.emit_system_custom_event(
                    tick,
                    &quest_id,
                    "backlot:quest_stage_changed",
                    player_opaque,
                    hash_canonical_str(&to_stage),
                );
            }
            for (topic, payload) in quest_out.custom_events {
                let player_opaque = self.current_player_opaque();
                let payload_hash = payload.as_deref().map_or(0, hash_canonical_str);
                self.emit_system_custom_event(
                    tick,
                    "backlot.quest",
                    &topic,
                    player_opaque,
                    payload_hash,
                );
            }
            for prop in quest_out.proposals {
                if let SimProposal::QuestAliasRebound {
                    quest_id,
                    alias_id,
                    actor_seed,
                } = prop
                {
                    let actor_opaque = self.actor_opaque_by_seed(actor_seed);
                    self.emit_system_custom_event(
                        tick,
                        &quest_id,
                        "backlot:quest_alias_rebound",
                        actor_opaque,
                        hash_canonical_str(&alias_id),
                    );
                }
            }
            self.schedules.tick_with_scene_actors(
                &self.main_snapshot,
                &mut self.leases,
                &active_scene_actors,
                &mut self.cmd_scratch,
            );
            timing.cast_us = timing
                .cast_us
                .saturating_add(t_cast0.elapsed().as_micros() as u64);

            let t_audio0 = std::time::Instant::now();
            self.runner
                .active_scene_ids(&mut self.post_tick_scene_ids_scratch);
            let mut audio_cues: Vec<(EntityHandle, InternedId, f32)> = Vec::new();
            for cmd in &self.cmd_scratch {
                if let SceneCommand::TriggerAudioCue { actor, cue, volume } = *cmd {
                    audio_cues.push((actor, cue, volume));
                }
            }
            for (actor, cue, volume) in audio_cues {
                self.dispatch_audio_cue_command(actor, cue, volume);
            }
            self.step_continuous_foley_audio(tick_dt);
            self.audio.sync_world(&self.main_snapshot);
            if self.audio.has_active_voices() || self.lipsync.active_entity_count() > 0 {
                let layer_id = hash_canonical_str("backlot.audio.lipsync");
                if self.audio.output_backend() == OutputBackendKind::Offline {
                    let frames = ((tick_dt * DEFAULT_OUTPUT_SAMPLE_RATE as f32).round() as usize)
                        .clamp(64, 4096);
                    let (_pcm, mix_stats) = self.audio.render_offline_frames(frames);
                    let mut speaking = BTreeSet::new();
                    for (ent, win, sr) in mix_stats.lipsync_windows {
                        speaking.insert(ent);
                        let frame = self.lipsync.analyze_pcm_window(ent, &win, sr);
                        let overrides = LipsyncAnalyzer::to_bone_pose_overrides(&frame);
                        self.cmd_scratch.push(SceneCommand::ApplyBonePoseOverrides {
                            actor: ent,
                            clip_hash: layer_id,
                            bone_mask: layer_id,
                            additive: true,
                            weight: 1.0,
                            overrides,
                        });
                    }
                    for (ent, clear_overrides) in
                        self.lipsync.decay_silent_entities(&speaking, tick_dt)
                    {
                        let weight = if clear_overrides.iter().all(|o| o.weight <= 0.001) {
                            0.0
                        } else {
                            1.0
                        };
                        self.cmd_scratch.push(SceneCommand::ApplyBonePoseOverrides {
                            actor: ent,
                            clip_hash: layer_id,
                            bone_mask: layer_id,
                            additive: true,
                            weight,
                            overrides: clear_overrides,
                        });
                    }
                } else {
                    // Live WASAPI / non-blocking audio backend: poll latest completed PCM
                    // windows lock-free without ever invoking offline rendering on the script fiber.
                    let fresh = self
                        .audio
                        .poll_latest_lipsync_windows(&mut self.lipsync_window_scratch);
                    if fresh
                        || (!self.audio.has_active_voices()
                            && self.lipsync.active_entity_count() > 0)
                    {
                        let mut speaking = BTreeSet::new();
                        if fresh {
                            for win in &self.lipsync_window_scratch {
                                speaking.insert(win.entity);
                                let frame = self.lipsync.analyze_pcm_window(
                                    win.entity,
                                    &win.samples_mono,
                                    win.sample_rate,
                                );
                                let overrides = LipsyncAnalyzer::to_bone_pose_overrides(&frame);
                                self.cmd_scratch.push(SceneCommand::ApplyBonePoseOverrides {
                                    actor: win.entity,
                                    clip_hash: layer_id,
                                    bone_mask: layer_id,
                                    additive: true,
                                    weight: 1.0,
                                    overrides,
                                });
                            }
                        }
                        for (ent, clear_overrides) in
                            self.lipsync.decay_silent_entities(&speaking, tick_dt)
                        {
                            let weight = if clear_overrides.iter().all(|o| o.weight <= 0.001) {
                                0.0
                            } else {
                                1.0
                            };
                            self.cmd_scratch.push(SceneCommand::ApplyBonePoseOverrides {
                                actor: ent,
                                clip_hash: layer_id,
                                bone_mask: layer_id,
                                additive: true,
                                weight,
                                overrides: clear_overrides,
                            });
                        }
                    }
                }
            }
            for i in 0..self.active_scene_ids_scratch.len() {
                let sid = self.active_scene_ids_scratch[i];
                if !self.post_tick_scene_ids_scratch.contains(&sid) {
                    self.dispatch_scene_end_into(sid, tick, true);
                }
            }
            timing.audio_us = timing
                .audio_us
                .saturating_add(t_audio0.elapsed().as_micros() as u64);

            let t_overlay0 = std::time::Instant::now();
            self.drain_plugin_ui();
            let cur_focus = self.main_snapshot.lock_on_target.filter(|h| h.is_valid());
            if cur_focus != self.last_focus_target {
                self.last_focus_target = cur_focus;
                self.prompt_page_index = 0;
                if self.hooks.has_active_listeners(HookKind::OnL2Prompt) {
                    let focus_opaque =
                        cur_focus.map_or(0, |h| pack_opaque_handle(h.raw, h.gen));
                    let ev = HookEvent::new(HookKind::OnL2Prompt, tick, 0, focus_opaque, 0);
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }
            self.drain_plugin_ui();
            self.sync_ui_prompts_into();

            #[cfg(feature = "menu")]
            {
                if self.menu_host.is_open() && tick.is_multiple_of(15) {
                    self.sync_builtin_system_tabs();
                }
                let menu_snap = self.menu_host.snapshot();
                if self.native_mcm.render(&menu_snap).is_ok() {
                    for db_op in self.native_mcm.drain_ops() {
                        self.push_databinding_op_command(db_op);
                    }
                }
            }

            let _now_ms = (self.main_snapshot.sim_time_sec.max(0.0) * 1000.0) as u64;
            let console_or_modal = self.dev_console.is_open() || self.text_prompts.is_open();
            let ui_suppress = {
                #[cfg(feature = "menu")]
                {
                    self.ui_ctrl.sync_focus(
                        self.menu_host.is_open() || console_or_modal,
                        self.native_pause_open,
                        _now_ms,
                    );
                    let swallow = self.ui_ctrl.arbiter.should_swallow_game_key(_now_ms);
                    backlot_native::global_overlay_queue().set_modal_input_swallow(swallow);
                    self.ui_ctrl.should_suppress_controls(false, _now_ms)
                }
                #[cfg(not(feature = "menu"))]
                {
                    console_or_modal
                }
            };
            if ui_suppress {
                self.cmd_scratch.push(SceneCommand::SuppressGameControls {
                    all: true,
                    action_hashes: Vec::new(),
                });
                self.was_suppressing_controls = true;
            } else if self.was_suppressing_controls {
                self.cmd_scratch.push(SceneCommand::SuppressGameControls {
                    all: false,
                    action_hashes: Vec::new(),
                });
                self.was_suppressing_controls = false;
            }

            self.last_completed_prompts = self.bridge.drain_completed_prompts();
            if !self.last_completed_prompts.is_empty() {
                let mut paginated_changed = false;
                let player_opaque = if self.main_snapshot.player_handle.is_valid() {
                    pack_opaque_handle(
                        self.main_snapshot.player_handle.raw,
                        self.main_snapshot.player_handle.gen,
                    )
                } else {
                    0
                };
                let has_prompt_listeners =
                    self.hooks.has_active_listeners(HookKind::OnPromptSelected);
                for idx in 0..self.last_completed_prompts.len() {
                    let prompt_id = self.last_completed_prompts[idx];
                    if prompt_id == backlot_sdk::PROMPT_MORE_PAGE_ID_HASH {
                        self.prompt_page_index = self.prompt_page_index.wrapping_add(1);
                        paginated_changed = true;
                        continue;
                    }
                    if has_prompt_listeners {
                        let ev = HookEvent::new(
                            HookKind::OnPromptSelected,
                            tick,
                            0,
                            player_opaque,
                            prompt_id,
                        );
                        let _ = self.dispatch_hook_into(&ev, true);
                    }
                }
                if paginated_changed {
                    self.sync_ui_prompts_into();
                }
            }

            timing.overlay_us = timing
                .overlay_us
                .saturating_add(t_overlay0.elapsed().as_micros() as u64);

            // Re-sync auto-unlocked scene camera after all scene starts/aborts/completions on
            // this tick so teardown happens on the exact same tick with zero stale freecam pose
            // or control-suppression commands leaking to the bridge.
            self.sync_scene_unlocked_camera();

            let t_brg_exec = std::time::Instant::now();
            let pre_len = pre_tick_pending_len.min(self.pending_init_cmds.len());
            for command in self.pending_init_cmds.drain(..pre_len) {
                self.stamped_scratch.push(StampedCommand {
                    issued_tick: tick,
                    command,
                });
            }
            for command in self.cmd_scratch.drain(..) {
                self.stamped_scratch.push(StampedCommand {
                    issued_tick: tick,
                    command,
                });
            }
            // Flush any late commands queued into `pending_init_cmds` during the tick (such as
            // teardown `stop_clip` commands emitted by `OnSceneEnd` hooks) AFTER `cmd_scratch`
            // so earlier commands from the same tick can never overwrite them.
            for command in self.pending_init_cmds.drain(..) {
                self.stamped_scratch.push(StampedCommand {
                    issued_tick: tick,
                    command,
                });
            }
            self.execute_stamped_commands(tick, true);
            timing.bridge_us = timing
                .bridge_us
                .saturating_add(t_brg_exec.elapsed().as_micros() as u64);
        }));

        if res.is_err() {
            self.cmd_scratch.clear();
            self.stamped_scratch.clear();
            record_veh_breadcrumb(tick, "panic_caught", "backlot-runtime");
            warn!(tick, "trapped panic at backlot-asi FFI boundary");
            self.log_msg(
                "ERROR",
                "runtime",
                &format!("trapped panic at FFI boundary (tick={tick})"),
            );
            self.crash_ring.push(tick, "panic_caught", "backlot-asi");
            if let Some(path) = self.crash_log_path.clone() {
                let _ = self.flush_crash_ring_to_file(&path);
                if let Some(logs_dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    let active_plugin = backlot_bridge::resolve_veh_plugin_name(
                        backlot_bridge::active_veh_plugin_hash(),
                    );
                    let crumbs = snapshot_veh_breadcrumbs_detailed();
                    let crash_report = build_crash_report_detailed(
                        now_unix_ms(),
                        0,
                        0,
                        format!("trapped panic at FFI boundary (tick={tick})"),
                        &crumbs,
                        None,
                        Vec::new(),
                        active_plugin,
                    );
                    let _ = write_crash_report_atomic(logs_dir, &crash_report);
                    let _ = write_crash_summary_atomic(
                        logs_dir,
                        &crash_report,
                        self.safe_mode_active,
                    );
                }
            }
            return false;
        }
        timing.total_us = tick_start.elapsed().as_micros() as u64;
        self.perf_tracker.record_tick(tick, timing);
        true
    }

    pub fn loaded_pack_count(&self) -> usize {
        self.manifests
            .current()
            .scene_packs
            .values()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }

    pub fn loaded_plugin_count(&self) -> usize {
        self.loaded_plugins.iter().map(|s| s.loaded.len()).sum()
    }

    /// Build a tear-free 2D/3D DX12 [`backlot_native::OverlayDrawList`] from current snapshot,
    /// active scenes, and menu host state without mutating simulation state.
    pub fn build_overlay_draw_list(
        &self,
        tick: u64,
        camera: Option<&backlot_native::CameraProjection>,
        viewport_w: u32,
        viewport_h: u32,
    ) -> backlot_native::OverlayDrawList {
        use backlot_native::{push_world_axes_3d, push_world_box_3d, OverlayColor, OverlayDrawList};

        let mut dl = OverlayDrawList::default();
        dl.clear_for_tick(tick, viewport_w.max(1), viewport_h.max(1));

        if let Some(proj) = camera {
            #[cfg(feature = "menu")]
            let wire_scale = (viewport_h.max(360) as f32 / 1080.0).clamp(1.0, 2.0);
            #[cfg(feature = "menu")]
            let wf = self.ui_ctrl.creator.wireframes;

            // Collect focused actors: player first + active scene actors sorted nearest-first (max 4).
            #[cfg(feature = "menu")]
            let focused_actors: Vec<&ActorSnapshot> = {
                let mut active_sids = Vec::new();
                self.runner.active_scene_ids(&mut active_sids);
                let mut active_handles: BTreeSet<EntityHandle> = BTreeSet::new();
                for &sid in &active_sids {
                    if let Some(info) = self.runner.active_scene_info(sid) {
                        for &h in info.role_bindings.values() {
                            active_handles.insert(h);
                        }
                    }
                }
                let player_pos = self
                    .main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == self.main_snapshot.player_handle)
                    .map_or([0.0; 3], |a| a.root.position);
                let dist_sq_to_player = |a: &ActorSnapshot| -> f32 {
                    let dx = a.root.position[0] - player_pos[0];
                    let dy = a.root.position[1] - player_pos[1];
                    let dz = a.root.position[2] - player_pos[2];
                    dx * dx + dy * dy + dz * dz
                };
                let mut list: Vec<&ActorSnapshot> = self
                    .main_snapshot
                    .actors
                    .iter()
                    .filter(|a| {
                        a.handle == self.main_snapshot.player_handle
                            || active_handles.contains(&a.handle)
                    })
                    .collect();
                if list.is_empty() {
                    list.extend(self.main_snapshot.actors.iter());
                }
                list.sort_by(|a, b| {
                    let a_is_player = a.handle == self.main_snapshot.player_handle;
                    let b_is_player = b.handle == self.main_snapshot.player_handle;
                    b_is_player
                        .cmp(&a_is_player)
                        .then_with(|| dist_sq_to_player(a).total_cmp(&dist_sq_to_player(b)))
                        .then_with(|| a.handle.raw.cmp(&b.handle.raw))
                });
                list.truncate(4);
                list
            };

            #[cfg(not(feature = "menu"))]
            for actor in self.main_snapshot.actors.iter().take(16) {
                let is_player = actor.handle == self.main_snapshot.player_handle;
                let color = if is_player {
                    OverlayColor::CYAN
                } else {
                    OverlayColor::AMBER
                };
                let center = [
                    actor.root.position[0],
                    actor.root.position[1],
                    actor.root.position[2] + 0.9,
                ];
                let _ = push_world_box_3d(&mut dl, proj, center, [0.35, 0.35, 0.9], 1.5, color);
                if is_player {
                    let _ = push_world_axes_3d(&mut dl, proj, actor.root.position, 0.75, 2.0);
                }
            }

            #[cfg(feature = "menu")]
            {
                // Draw crisp local origin axes on player only; NEVER spam 16 random background NPC
                // bounding boxes when [F9] is open unless `wireframes.show_ik_pins` is explicitly ON!
                if wf.show_ik_pins {
                    for actor in self.main_snapshot.actors.iter().take(16) {
                        let is_player = actor.handle == self.main_snapshot.player_handle;
                        let color = if is_player {
                            OverlayColor::CYAN
                        } else {
                            OverlayColor::AMBER
                        };
                        let center = [
                            actor.root.position[0],
                            actor.root.position[1],
                            actor.root.position[2] + 0.9,
                        ];
                        let _ = push_world_box_3d(
                            &mut dl,
                            proj,
                            center,
                            [0.35, 0.35, 0.9],
                            1.5 * wire_scale,
                            color,
                        );
                        let _ = push_world_axes_3d(
                            &mut dl,
                            proj,
                            actor.root.position,
                            if is_player { 0.75 } else { 0.45 },
                            1.6 * wire_scale,
                        );
                    }
                } else if let Some(player) = self
                    .main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == self.main_snapshot.player_handle)
                    .or_else(|| self.main_snapshot.actors.first())
                {
                    let _ = push_world_axes_3d(
                        &mut dl,
                        proj,
                        player.root.position,
                        0.55,
                        1.8 * wire_scale,
                    );
                }

                if wf.show_corridors || wf.show_sockets {
                    for &actor in &focused_actors {
                        let pelvis = [
                            actor.root.position[0],
                            actor.root.position[1],
                            actor.root.position[2] + 0.95,
                        ];
                        let _ = push_world_box_3d(
                            &mut dl,
                            proj,
                            pelvis,
                            [0.18, 0.18, 0.18],
                            1.35 * wire_scale,
                            OverlayColor::GREEN,
                        );
                    }
                }

                if self.ui_ctrl.creator.show_body_proxy {
                    let manifest_snap = self.manifests.current();
                    let sel_sock = self.ui_ctrl.creator.selected_socket_name.trim();
                    for &actor in &focused_actors {
                        let prof = self.runner.body_profiles().resolve_readonly(
                            actor_anatomy_key(actor),
                            actor.skeleton,
                            &[],
                        );
                        let live_bones = self.main_snapshot.bones_for(actor);
                        let fallback_bones;
                        let bones: &[(u16, TransformPod)] = if live_bones.is_empty() {
                            fallback_bones =
                                default_biped_bones(actor.root, prof.effective_metrics);
                            &fallback_bones
                        } else {
                            live_bones
                        };
                        let torso = build_actor_torso_ellipsoids_with_directional(
                            actor.root,
                            prof.effective_metrics,
                            bones,
                            prof.directional_mm,
                            GarmentRefitParams::default(),
                            0.0,
                            0.0,
                        );
                        let torso_colors =
                            [OverlayColor::GREEN, OverlayColor::AMBER, OverlayColor::CYAN];
                        for (ellipsoid, col) in torso.iter().zip(torso_colors.iter().copied()) {
                            let _ = push_world_ellipsoid_wireframe(
                                &mut dl,
                                proj,
                                ellipsoid,
                                12,
                                1.6 * wire_scale,
                                col,
                            );
                        }
                        let bone_pos = |bid: u16| -> Option<[f32; 3]> {
                            bones
                                .iter()
                                .find_map(|&(id, tf)| (id == bid).then_some(tf.position))
                        };
                        let arm_r =
                            (prof.directional_mm.arm_radius_mm as f32 / 1000.0).clamp(0.025, 0.16);
                        let thigh_r = (prof.directional_mm.thigh_radius_mm as f32 / 1000.0)
                            .clamp(0.04, 0.22);
                        let calf_r = (thigh_r * 0.72).clamp(0.03, 0.16);
                        let limb_pairs: [(u16, u16, f32, OverlayColor); 9] = [
                            (SKEL_L_UPPER_ARM, SKEL_L_FOREARM, arm_r, OverlayColor::ACCENT),
                            (SKEL_L_FOREARM, SKEL_L_HAND, arm_r * 0.85, OverlayColor::ACCENT),
                            (SKEL_R_UPPER_ARM, SKEL_R_FOREARM, arm_r, OverlayColor::ACCENT),
                            (SKEL_R_FOREARM, SKEL_R_HAND, arm_r * 0.85, OverlayColor::ACCENT),
                            (SKEL_L_THIGH, SKEL_L_CALF, thigh_r, OverlayColor::AMBER),
                            (SKEL_L_CALF, SKEL_L_FOOT, calf_r, OverlayColor::AMBER),
                            (SKEL_R_THIGH, SKEL_R_CALF, thigh_r, OverlayColor::AMBER),
                            (SKEL_R_CALF, SKEL_R_FOOT, calf_r, OverlayColor::AMBER),
                            (SKEL_NECK_1, SKEL_HEAD, 0.065, OverlayColor::CYAN),
                        ];
                        for (b0, b1, radius, col) in limb_pairs {
                            if let (Some(start), Some(end)) = (bone_pos(b0), bone_pos(b1)) {
                                let cap = OrientedCapsule { start, end, radius };
                                let _ = push_world_capsule_wireframe(
                                    &mut dl,
                                    proj,
                                    &cap,
                                    8,
                                    1.35 * wire_scale,
                                    col,
                                );
                            }
                        }
                        if !sel_sock.is_empty() {
                            let sock_opt = prof
                                .resolve_socket(sel_sock)
                                .or_else(|| manifest_snap.sockets.get(sel_sock));
                            if let Some(sock) = sock_opt {
                                let parent_bid = resolve_bone_id(&sock.parent_bone);
                                let parent_tf = bones
                                    .iter()
                                    .find_map(|&(id, tf)| (id == parent_bid).then_some(tf))
                                    .unwrap_or(actor.root);
                                let sock_world = vec3_add(
                                    parent_tf.position,
                                    quat_rotate_vec3(parent_tf.rotation, sock.offset_local),
                                );
                                let _ = push_world_axes_3d(
                                    &mut dl,
                                    proj,
                                    sock_world,
                                    0.14,
                                    2.0 * wire_scale,
                                );
                            }
                        }
                    }
                }

                if self.ui_ctrl.creator.show_corridor_debug || wf.show_corridors {
                    let manifest_snap = self.manifests.current();
                    let mut active_sids = Vec::new();
                    self.runner.active_scene_ids(&mut active_sids);
                    for sid in active_sids {
                        let Some(info) = self.runner.active_scene_info(sid) else {
                            continue;
                        };
                        let Some(spec) = manifest_snap.scenes.get(&info.scene_hash) else {
                            continue;
                        };
                        let Some(node) =
                            spec.nodes.iter().find(|n| n.id == info.current_node_id)
                        else {
                            continue;
                        };
                        let pack_id = manifest_snap
                            .scene_packs
                            .get(&info.scene_hash)
                            .map(String::as_str);
                        let telemetry = self.runner.all_corridor_telemetry(sid);

                        for anchor in node.all_contact_anchors() {
                            if anchor.kind != ContactAnchorKind::CorridorAlign {
                                continue;
                            }
                            let Some(&dst_h) = info.role_bindings.get(&anchor.target_role) else {
                                continue;
                            };
                            let Some(dst_actor) =
                                self.main_snapshot.actors.iter().find(|a| a.handle == dst_h)
                            else {
                                continue;
                            };
                            let candidates = anchor.resolved_target_candidates();
                            let dst_name = candidates
                                .iter()
                                .copied()
                                .find(|c| {
                                    telemetry.iter().any(|(tid, _)| {
                                        tid == c
                                            || tid
                                                .rsplit_once(':')
                                                .is_some_and(|(_, bare)| bare == *c)
                                    })
                                })
                                .or_else(|| candidates.first().copied())
                                .unwrap_or("SKEL_Pelvis");
                            let dst_prof = self.runner.body_profiles().resolve_readonly(
                                actor_anatomy_key(dst_actor),
                                dst_actor.skeleton,
                                &[],
                            );
                            let live_bones = self.main_snapshot.bones_for(dst_actor);
                            let fallback_bones;
                            let bones: &[(u16, TransformPod)] = if live_bones.is_empty() {
                                fallback_bones =
                                    default_biped_bones(dst_actor.root, dst_prof.effective_metrics);
                                &fallback_bones
                            } else {
                                live_bones
                            };
                            let bone_tf = |name: &str| -> TransformPod {
                                let bid = resolve_bone_id(name);
                                bones
                                    .iter()
                                    .find_map(|&(id, tf)| (id == bid).then_some(tf))
                                    .unwrap_or(dst_actor.root)
                            };
                            let corridor_socket = manifest_snap.resolve_socket_for_actor(
                                pack_id.unwrap_or(""),
                                dst_name,
                                Some(dst_prof.as_ref()),
                            );
                            let (base_tf, socket_local_off) = match corridor_socket {
                                Some(s) => (bone_tf(&s.parent_bone), s.offset_local),
                                None => (bone_tf(dst_name), [0.0; 3]),
                            };
                            let base_pos = vec3_add(
                                base_tf.position,
                                quat_rotate_vec3(base_tf.rotation, socket_local_off),
                            );
                            let corridor_pos = vec3_add(
                                base_pos,
                                quat_rotate_vec3(dst_actor.root.rotation, anchor.offset_local),
                            );
                            let corridor_rot = corridor_socket.map_or(base_tf.rotation, |s| {
                                quat_mul(base_tf.rotation, euler_deg_to_quat_arr(s.rotation_deg))
                            });
                            let inv_corridor_rot = [
                                -corridor_rot[0],
                                -corridor_rot[1],
                                -corridor_rot[2],
                                corridor_rot[3],
                            ];
                            let entry_radius = corridor_socket
                                .and_then(|s| s.entry_radius_m)
                                .unwrap_or(0.03);
                            let max_depth = anchor
                                .max_depth_m
                                .or_else(|| corridor_socket.and_then(|s| s.max_depth_m))
                                .unwrap_or(0.15)
                                .max(0.05);
                            let curve_bend = corridor_socket
                                .and_then(|s| s.curve_bend_deg)
                                .unwrap_or([0.0, 0.0]);
                            let raw_waypoints = corridor_socket
                                .map_or(&[][..], |s| s.depth_waypoints.as_slice());
                            let resolved_waypoints: Vec<DepthWaypoint> = raw_waypoints
                                .iter()
                                .map(|wp| {
                                    let mut rwp = wp.clone();
                                    if let Some(bn) =
                                        wp.bone.as_deref().filter(|b| !b.trim().is_empty())
                                    {
                                        let btf = bone_tf(bn);
                                        let wp_w = vec3_add(
                                            btf.position,
                                            quat_rotate_vec3(btf.rotation, wp.offset_local),
                                        );
                                        let rel = vec3_sub(wp_w, corridor_pos);
                                        let local = quat_rotate_vec3(inv_corridor_rot, rel);
                                        rwp.offset_local = local;
                                        rwp.depth_m = local[1].max(0.0);
                                        rwp.pre_resolved_corridor_local = true;
                                        if let Some(t_arr) = wp.tangent_local {
                                            let tw = quat_rotate_vec3(btf.rotation, t_arr);
                                            rwp.tangent_local = Some(vec3_normalize_or(
                                                quat_rotate_vec3(inv_corridor_rot, tw),
                                                [0.0, 1.0, 0.0],
                                            ));
                                        }
                                    }
                                    rwp
                                })
                                .collect();

                            // Entry portal ring + cubic Hermite corridor spline + contact normals.
                            let _ = push_world_ring_xy(
                                &mut dl,
                                proj,
                                corridor_pos,
                                entry_radius,
                                10,
                                1.5,
                                OverlayColor::GREEN,
                            );
                            const SPLINE_STEPS: usize = 12;
                            let mut prev_world: Option<[f32; 3]> = None;
                            for step in 0..=SPLINE_STEPS {
                                let u = step as f32 / SPLINE_STEPS as f32;
                                let (p_loc, t_loc) = sample_corridor_hermite_spline(
                                    &resolved_waypoints,
                                    curve_bend,
                                    max_depth,
                                    u,
                                );
                                let p_world = vec3_add(
                                    corridor_pos,
                                    quat_rotate_vec3(corridor_rot, [p_loc.x, p_loc.y, p_loc.z]),
                                );
                                if let Some(p0) = prev_world {
                                    let _ = backlot_native::push_world_line_3d(
                                        &mut dl,
                                        proj,
                                        p0,
                                        p_world,
                                        2.0,
                                        OverlayColor::CYAN,
                                    );
                                }
                                if step % 4 == 0 {
                                    let tang_w = vec3_normalize_or(
                                        quat_rotate_vec3(corridor_rot, [t_loc.x, t_loc.y, t_loc.z]),
                                        [0.0, 1.0, 0.0],
                                    );
                                    let norm_w = vec3_normalize_or(
                                        vec3_cross(tang_w, [1.0, 0.0, 0.0]),
                                        [0.0, 0.0, 1.0],
                                    );
                                    let n_end = vec3_add(p_world, vec3_scale(norm_w, 0.06));
                                    let _ = backlot_native::push_world_line_3d(
                                        &mut dl,
                                        proj,
                                        p_world,
                                        n_end,
                                        1.4,
                                        OverlayColor::AMBER,
                                    );
                                }
                                prev_world = Some(p_world);
                            }

                            // Waypoint rings along the resolved corridor.
                            for wp in &resolved_waypoints {
                                let wp_world = vec3_add(
                                    corridor_pos,
                                    quat_rotate_vec3(corridor_rot, wp.offset_local),
                                );
                                let wp_r = wp.radius_m.unwrap_or(entry_radius).max(0.015);
                                let _ = push_world_ring_xy(
                                    &mut dl,
                                    proj,
                                    wp_world,
                                    wp_r,
                                    8,
                                    1.25,
                                    OverlayColor::AMBER,
                                );
                            }

                            // Live corridor contact depth marker + surface normal tick.
                            let bare_name = dst_name.rsplit_once(':').map_or(dst_name, |(_, b)| b);
                            let tel_opt = telemetry
                                .iter()
                                .find(|(cid, _)| cid == dst_name || cid == bare_name)
                                .map(|(_, t)| t.clone());
                            if let Some(tel) = tel_opt {
                                let (p_loc, t_loc) = sample_corridor_hermite_spline(
                                    &resolved_waypoints,
                                    curve_bend,
                                    max_depth,
                                    tel.normalized_depth.clamp(0.0, 1.0),
                                );
                                let contact_w = vec3_add(
                                    corridor_pos,
                                    quat_rotate_vec3(corridor_rot, [p_loc.x, p_loc.y, p_loc.z]),
                                );
                                let _ = push_world_ring_xy(
                                    &mut dl,
                                    proj,
                                    contact_w,
                                    (entry_radius * 0.85).max(0.02),
                                    8,
                                    2.0,
                                    if tel.entry_contact {
                                        OverlayColor::RED
                                    } else {
                                        OverlayColor::AMBER
                                    },
                                );
                                let tang_w = vec3_normalize_or(
                                    quat_rotate_vec3(corridor_rot, [t_loc.x, t_loc.y, t_loc.z]),
                                    [0.0, 1.0, 0.0],
                                );
                                let _ = backlot_native::push_world_line_3d(
                                    &mut dl,
                                    proj,
                                    contact_w,
                                    vec3_add(contact_w, vec3_scale(tang_w, 0.08)),
                                    2.0,
                                    OverlayColor::RED,
                                );
                            }
                        }
                    }

                    // Grounding & foot-lock debug indicators + world probe contact normals.
                    if self.ui_ctrl.creator.show_corridor_debug {
                        for &actor in &focused_actors {
                            let gn = vec3_normalize_or(actor.ground_normal, [0.0, 0.0, 1.0]);
                            let g_base = actor.root.position;
                            let _ = backlot_native::push_world_line_3d(
                                &mut dl,
                                proj,
                                g_base,
                                vec3_add(g_base, vec3_scale(gn, 0.28)),
                                1.6,
                                OverlayColor::GREEN,
                            );

                            let live_bones = self.main_snapshot.bones_for(actor);
                            let fallback_bones;
                            let bones: &[(u16, TransformPod)] = if live_bones.is_empty() {
                                fallback_bones = default_biped_bones(actor.root, actor.skeleton);
                                &fallback_bones
                            } else {
                                live_bones
                            };
                            for (foot_idx, foot_bid) in [SKEL_L_FOOT, SKEL_R_FOOT].into_iter().enumerate() {
                                let foot_ground_z = self
                                    .ground_probes_map
                                    .get(&actor.handle)
                                    .and_then(|hits| {
                                        hits[foot_idx * 2..foot_idx * 2 + 2]
                                            .iter()
                                            .flatten()
                                            .map(|h| h.position[2])
                                            .reduce(f32::max)
                                    })
                                    .unwrap_or(actor.root.position[2]);
                                if let Some(ftf) = bones
                                    .iter()
                                    .find_map(|&(id, tf)| (id == foot_bid).then_some(tf))
                                {
                                    let locked_like =
                                        (ftf.position[2] - foot_ground_z).abs() <= 0.16;
                                    let ring_col = if locked_like {
                                        OverlayColor::GREEN
                                    } else {
                                        OverlayColor::AMBER
                                    };
                                    let _ = push_world_ring_xy(
                                        &mut dl,
                                        proj,
                                        ftf.position,
                                        0.08,
                                        8,
                                        1.5,
                                        ring_col,
                                    );
                                }
                                if let Some(hits) = self.ground_probes_map.get(&actor.handle) {
                                    for hit in hits[foot_idx * 2..foot_idx * 2 + 2]
                                        .iter()
                                        .flatten()
                                    {
                                        let hn = vec3_normalize_or(hit.normal, [0.0, 0.0, 1.0]);
                                        let _ = push_world_ring_xy(
                                            &mut dl,
                                            proj,
                                            hit.position,
                                            0.045,
                                            6,
                                            1.4,
                                            OverlayColor::CYAN,
                                        );
                                        let _ = backlot_native::push_world_line_3d(
                                            &mut dl,
                                            proj,
                                            hit.position,
                                            vec3_add(hit.position, vec3_scale(hn, 0.22)),
                                            1.6,
                                            OverlayColor::CYAN,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Render visible HUD meters in the top-right corner cleanly.
        let mut meter_y = if self.perf_hud_visible { 250.0f32 } else { 24.0f32 };
        let meter_x = (viewport_w.max(320) as f32) - 220.0;
        for meter in self
            .ui_registry
            .hud_meters()
            .into_iter()
            .filter(|m| m.visible)
            .take(6)
        {
            dl.push_filled_rect(meter_x, meter_y, 196.0, 20.0, OverlayColor::PANEL_BG);
            dl.push_filled_rect(
                meter_x + 2.0,
                meter_y + 13.0,
                192.0 * meter.value_norm.clamp(0.0, 1.0),
                5.0,
                OverlayColor::ACCENT,
            );
            dl.push_text(
                meter_x + 4.0,
                meter_y + 2.0,
                0.9,
                OverlayColor::WHITE,
                format!("{} {:.0}%", meter.label, meter.value_norm * 100.0),
            );
            meter_y += 24.0;
        }

        #[allow(unused_mut)]
        let mut drawer_open = false;

        #[cfg(feature = "menu")]
        {
            if self.ui_ctrl.creator.visible {
                let lay = CreatorOverlayLayout::compute(viewport_w, viewport_h, self.perf_hud_visible);
                let pad_x = (10.0 * lay.ui_scale).round();
                dl.push_filled_rect(lay.x, lay.y, lay.width, lay.height, OverlayColor::PANEL_BG);
                dl.push_filled_rect(
                    lay.x,
                    lay.y,
                    lay.width,
                    lay.header_h,
                    OverlayColor::HEADER_BG,
                );
                dl.push_rect_outline(
                    lay.x,
                    lay.y,
                    lay.width,
                    lay.height,
                    (1.75 * lay.ui_scale).max(1.5),
                    OverlayColor::CYAN,
                );
                let header_text_y =
                    lay.y + ((lay.header_h - 8.0 * lay.header_text_scale) * 0.5).max(2.0);
                dl.push_text(
                    lay.x + pad_x,
                    header_text_y,
                    lay.header_text_scale,
                    OverlayColor::WHITE,
                    "CREATOR OVERLAY [F9 | Collision Proxy Volumes]",
                );

                // Bright 1-line live telemetry bar immediately beneath the header.
                let c = &self.ui_ctrl.creator;
                let skel_stats = backlot_native::cr_skeleton_hook::cr_skeleton_hook_stats();
                let cr_state = if skel_stats.pre_expr_installed && skel_stats.write_enabled {
                    "ARMED"
                } else if skel_stats.installed && skel_stats.write_enabled {
                    "SKEL"
                } else if skel_stats.installed || skel_stats.pre_expr_installed {
                    "SAFE"
                } else {
                    "IDLE"
                };
                let telemetry_line = format!(
                    "crFrame: {cr_state} (pre={}) | BodyProxy: {} | GroundDebug: {} | ActiveScenes: {}",
                    skel_stats.pre_expr_calls,
                    if c.show_body_proxy { "ON" } else { "OFF" },
                    if c.show_corridor_debug { "ON" } else { "OFF" },
                    self.runner.active_count(),
                );
                dl.push_filled_rect(
                    lay.x + 2.0,
                    lay.telemetry_y,
                    lay.width - 4.0,
                    lay.telemetry_h,
                    OverlayColor::rgba(14, 34, 46, 235),
                );
                let inner_w = (lay.width - 2.0 * pad_x).max(120.0);
                let est_chars = telemetry_line.len().max(1) as f32;
                let telemetry_scale = (inner_w / (est_chars * 6.8))
                    .min(0.95 * lay.ui_scale)
                    .clamp(0.75, 1.8);
                let telemetry_text_y =
                    lay.telemetry_y + ((lay.telemetry_h - 8.0 * telemetry_scale) * 0.5).max(1.0);
                let telemetry_color = if skel_stats.pre_expr_installed && skel_stats.write_enabled {
                    OverlayColor::GREEN
                } else if c.show_body_proxy || c.show_corridor_debug {
                    OverlayColor::CYAN
                } else {
                    OverlayColor::AMBER
                };
                dl.push_text(
                    lay.x + pad_x,
                    telemetry_text_y,
                    telemetry_scale,
                    telemetry_color,
                    telemetry_line,
                );

                let rows = c.row_labels();
                let sel = c.selected_row.min(CREATOR_OVERLAY_ROW_COUNT - 1);
                let row_text_offset = ((lay.row_h - 8.0 * lay.text_scale) * 0.5).max(1.0);
                let mut ry = lay.row_y0;
                for (r_idx, row_label) in rows.iter().enumerate() {
                    let is_sel = r_idx == sel;
                    if is_sel {
                        dl.push_filled_rect(
                            lay.x + 6.0 * lay.ui_scale,
                            ry + 0.5,
                            lay.width - 12.0 * lay.ui_scale,
                            (lay.row_h - 1.0).max(10.0),
                            OverlayColor::HEADER_BG,
                        );
                    }
                    let row_color = if is_sel {
                        OverlayColor::CYAN
                    } else if row_label.ends_with(": ON") {
                        OverlayColor::GREEN
                    } else {
                        OverlayColor::WHITE
                    };
                    dl.push_text(
                        lay.x + pad_x,
                        ry + row_text_offset,
                        lay.text_scale,
                        row_color,
                        format!("{}{}", if is_sel { "> " } else { "  " }, row_label),
                    );
                    ry += lay.row_h;
                }

                // Compact live world & log console strip directly beneath F9 Creator Overlay.
                let (player_line, focus_line, anim_line, _, recent_logs, _) =
                    self.live_inspector_telemetry(3);
                let insp_y = lay.y + lay.height + (6.0 * lay.ui_scale).round();
                let line_step = (13.0 * lay.ui_scale).round().max(11.0);
                let insp_h = (22.0 * lay.ui_scale).round() + line_step * 5.0;
                if insp_y + insp_h <= (viewport_h as f32) + 8.0 {
                    dl.push_filled_rect(
                        lay.x,
                        insp_y,
                        lay.width,
                        insp_h,
                        OverlayColor::PANEL_BG,
                    );
                    dl.push_rect_outline(
                        lay.x,
                        insp_y,
                        lay.width,
                        insp_h,
                        1.0,
                        OverlayColor::ACCENT,
                    );
                    let mut iy = insp_y + (5.0 * lay.ui_scale).round();
                    let iscale = (0.85 * lay.ui_scale).clamp(0.75, 1.5);
                    if let Some(lines) = self.inspector.lines() {
                        for (idx, line) in lines.into_iter().enumerate() {
                            let color = if idx == 0 { OverlayColor::CYAN } else { OverlayColor::WHITE };
                            dl.push_text(lay.x + pad_x, iy, iscale, color, line);
                            iy += line_step;
                        }
                    } else {
                        dl.push_text(
                            lay.x + pad_x,
                            iy,
                            iscale,
                            OverlayColor::CYAN,
                            "LIVE INSPECTOR & LOGS",
                        );
                        iy += line_step;
                        dl.push_text(
                            lay.x + pad_x,
                            iy,
                            iscale,
                            OverlayColor::WHITE,
                            format!("P: {player_line}"),
                        );
                        iy += line_step;
                        dl.push_text(
                            lay.x + pad_x,
                            iy,
                            iscale,
                            OverlayColor::WHITE,
                            format!("F: {focus_line} | {anim_line}"),
                        );
                        iy += line_step;
                        for (_, line) in recent_logs.iter().take(2) {
                            let col = if line.contains("[ERROR]") {
                                OverlayColor::RED
                            } else if line.contains("[WARN]") {
                                OverlayColor::AMBER
                            } else {
                                OverlayColor::WHITE
                            };
                            dl.push_text(lay.x + pad_x, iy, iscale, col, line);
                            iy += line_step;
                        }
                    }
                }
            }

            if self.ui_ctrl.radial.open {
                let entries = self.ui_registry.radial_entries();
                let rx = 490.0f32;
                let ry = 80.0f32;
                dl.push_filled_rect(rx, ry, 240.0, 190.0, OverlayColor::PANEL_BG);
                dl.push_rect_outline(rx, ry, 240.0, 190.0, 1.5, OverlayColor::AMBER);
                dl.push_text(rx + 8.0, ry + 6.0, 1.0, OverlayColor::AMBER, "RADIAL WHEEL");
                for (idx, entry) in entries.iter().take(7).enumerate() {
                    let y = ry + 30.0 + (idx as f32) * 20.0;
                    let selected = idx == self.ui_ctrl.radial.selected_idx;
                    let prefix = if selected { "> " } else { "  " };
                    dl.push_text(
                        rx + 10.0,
                        y,
                        0.95,
                        if selected { OverlayColor::CYAN } else { OverlayColor::WHITE },
                        format!("{prefix}{}", entry.label),
                    );
                }
            }

            if self.ui_ctrl.director.visible {
                self.draw_stage_director(&mut dl, camera, viewport_w, viewport_h);
            }

            if self.menu_host.is_open() {
                drawer_open = true;
                dl.push_filled_rect(24.0, 24.0, 440.0, 344.0, OverlayColor::PANEL_BG);
                dl.push_filled_rect(24.0, 24.0, 440.0, 28.0, OverlayColor::HEADER_BG);
                dl.push_rect_outline(24.0, 24.0, 440.0, 344.0, 1.5, OverlayColor::ACCENT);
                dl.push_text(
                    34.0,
                    31.0,
                    1.0,
                    OverlayColor::WHITE,
                    "BACKLOT F4   Tab/Shift+Tab or [ ]   / Search   Enter",
                );
                dl.push_text(
                    34.0,
                    56.0,
                    0.95,
                    OverlayColor::CYAN,
                    format!(
                        "tick={} actors={} scenes={} packs={} plugins={}",
                        tick,
                        self.main_snapshot.actors.len(),
                        self.runner.active_count(),
                        self.loaded_pack_count(),
                        self.loaded_plugin_count(),
                    ),
                );
                let tabs = self.menu_host.tabs();
                let active_tab_idx = if tabs.is_empty() {
                    0
                } else {
                    self.ui_ctrl.drawer.selected_tab.min(tabs.len() - 1)
                };
                for (idx, x, _, title) in self.ui_ctrl.drawer.tab_strip(&self.menu_host) {
                    dl.push_text(
                        24.0 + x,
                        80.0,
                        0.95,
                        if idx == active_tab_idx { OverlayColor::CYAN } else { OverlayColor::AMBER },
                        format!("[{title}]"),
                    );
                }

                if let Some(active_tab) = tabs.get(active_tab_idx) {
                    if active_tab.id_hash == hash_canonical_str("backlot.sys.bodies") {
                        self.draw_inspection(&mut dl, viewport_w, viewport_h);
                    }
                    let items = self.ui_ctrl.drawer.filtered_items(&self.menu_host, active_tab.id_hash);
                    let total_items = items.len();
                    let vis_rows = self.ui_ctrl.drawer.visible_rows.max(1);
                    let start = self.ui_ctrl.drawer.scroll_offset.min(total_items);
                    let end = (start + vis_rows).min(total_items);
                    let active_item_idx = if total_items == 0 {
                        0
                    } else {
                        self.ui_ctrl.drawer.selected_item.min(total_items - 1)
                    };
                    let mut row_y = 104.0f32;
                    for (rel_idx, item) in items[start..end].iter().enumerate() {
                        let abs_idx = start + rel_idx;
                        let is_selected = abs_idx == active_item_idx;
                        let is_hovered = self.ui_ctrl.drawer.hovered_item == Some(abs_idx);
                        if is_selected {
                            dl.push_filled_rect(32.0, row_y - 2.0, 424.0, 18.0, OverlayColor::HEADER_BG);
                        } else if is_hovered {
                            dl.push_filled_rect(
                                32.0,
                                row_y - 2.0,
                                424.0,
                                18.0,
                                OverlayColor::rgba(36, 48, 72, 200),
                            );
                        }
                        let val_str = match &item.value {
                            backlot_menu::MenuValue::Toggle(v) => {
                                if *v { "[ON]".to_string() } else { "[OFF]".to_string() }
                            }
                            backlot_menu::MenuValue::Slider { value, .. } => {
                                format!("{value:.2}")
                            }
                            backlot_menu::MenuValue::Choice { selected, options } => options
                                .get(*selected)
                                .cloned()
                                .unwrap_or_else(|| format!("#{selected}")),
                            backlot_menu::MenuValue::Action => {
                                if let Some(lbl) = self.menu_host.item_value_label(item.id_hash) {
                                    format!("[RUN | {lbl}]")
                                } else {
                                    "[RUN]".to_string()
                                }
                            }
                            backlot_menu::MenuValue::ReadOnly(s) => s.clone(),
                        };
                        let item_color = if is_selected {
                            OverlayColor::CYAN
                        } else if val_str.contains("[CONFLICT]")
                            || val_str.contains("[ERROR]")
                            || val_str.contains("[QUARANTINED]")
                        {
                            OverlayColor::RED
                        } else if val_str.contains("[WARN]") || val_str.contains("[UNBOUND]") {
                            OverlayColor::AMBER
                        } else {
                            OverlayColor::WHITE
                        };
                        dl.push_text(
                            38.0,
                            row_y,
                            1.0,
                            item_color,
                            format!(
                                "{}{}: {}",
                                if is_selected { "> " } else { "  " },
                                item.label,
                                val_str
                            ),
                        );
                        row_y += 20.0;
                    }
                    if total_items > vis_rows {
                        let track_h = (vis_rows as f32 * 20.0).min(204.0);
                        let thumb_h = ((vis_rows as f32 / total_items as f32) * track_h)
                            .clamp(16.0, track_h);
                        let max_start = total_items.saturating_sub(vis_rows).max(1) as f32;
                        let frac = (start as f32 / max_start).clamp(0.0, 1.0);
                        let thumb_y = 104.0 + frac * (track_h - thumb_h);
                        dl.push_filled_rect(
                            458.0,
                            104.0,
                            4.0,
                            track_h,
                            OverlayColor::rgba(32, 42, 62, 180),
                        );
                        dl.push_filled_rect(458.0, thumb_y, 4.0, thumb_h, OverlayColor::CYAN);
                    }
                    if total_items == 0 {
                        dl.push_text(
                            38.0,
                            112.0,
                            1.0,
                            OverlayColor::AMBER,
                            "No items match filter.",
                        );
                    }
                    dl.push_filled_rect(32.0, 314.0, 424.0, 22.0, OverlayColor::HEADER_BG);
                    let search_label = if self.ui_ctrl.drawer.search_active {
                        format!("Search: {}_ [Enter done]", self.ui_ctrl.drawer.search_query)
                    } else if !self.ui_ctrl.drawer.search_query.is_empty() {
                        format!(
                            "Filter: {} [Esc clear]",
                            self.ui_ctrl.drawer.search_query
                        )
                    } else if total_items > vis_rows {
                        format!(
                            "[/] Search | Showing {}-{} of {}",
                            start + 1,
                            end,
                            total_items
                        )
                    } else {
                        "[/] Search | Wheel/Arrows Scroll".to_string()
                    };
                    dl.push_text(38.0, 319.0, 0.95, OverlayColor::CYAN, search_label);
                }

                let guide = self.menu_host.welcome_guide();
                if !guide.dismissed {
                    dl.push_filled_rect(24.0, 374.0, 440.0, 76.0, OverlayColor::HEADER_BG);
                    dl.push_rect_outline(24.0, 374.0, 440.0, 76.0, 1.5, OverlayColor::CYAN);
                    dl.push_text(
                        34.0,
                        382.0,
                        1.0,
                        OverlayColor::CYAN,
                        format!(
                            "{} ({}/{})",
                            guide.title,
                            guide.current_page + 1,
                            guide.pages.len().max(1)
                        ),
                    );
                    let page_text = guide
                        .pages
                        .get(guide.current_page)
                        .map(String::as_str)
                        .unwrap_or("Press Enter to continue.");
                    dl.push_text(34.0, 402.0, 0.95, OverlayColor::WHITE, page_text);
                    dl.push_text(
                        34.0,
                        424.0,
                        0.9,
                        OverlayColor::AMBER,
                        "[Left/Right] Page  |  [Enter/Esc/A/B] Dismiss Guide",
                    );
                }
            }

            if !self.toasts.is_empty() {
                let tx = (viewport_w.max(480) as f32) - 404.0;
                let mut bottom_y = (viewport_h.max(320) as f32) - 24.0;
                for toast in self.toasts.active().iter().rev().take(4) {
                    let th = 44.0f32;
                    let ty = bottom_y - th;
                    let border = match toast.severity {
                        ToastSeverity::Success => OverlayColor::GREEN,
                        ToastSeverity::Info => OverlayColor::CYAN,
                        ToastSeverity::Warning => OverlayColor::AMBER,
                        ToastSeverity::Error => OverlayColor::RED,
                    };
                    dl.push_filled_rect(tx, ty, 380.0, th, OverlayColor::PANEL_BG);
                    dl.push_rect_outline(tx, ty, 380.0, th, 1.5, border);
                    dl.push_text(tx + 10.0, ty + 6.0, 0.95, border, &toast.title);
                    dl.push_text(tx + 10.0, ty + 24.0, 0.9, OverlayColor::WHITE, &toast.body);
                    bottom_y = ty - 8.0;
                }
            }
        }

        if !drawer_open {
            dl.push_filled_rect(24.0, 24.0, 340.0, 26.0, OverlayColor::PANEL_BG);
            dl.push_rect_outline(24.0, 24.0, 340.0, 26.0, 1.0, OverlayColor::ACCENT);
            let badge = if self.safe_mode_active {
                format!(
                    "BACKLOT [F4/F9/F10] SAFE MODE | a={} s={}",
                    self.main_snapshot.actors.len(),
                    self.runner.active_count(),
                )
            } else {
                format!(
                    "BACKLOT [F4] | actors={} scenes={}",
                    self.main_snapshot.actors.len(),
                    self.runner.active_count(),
                )
            };
            dl.push_text(32.0, 30.0, 1.0, OverlayColor::WHITE, badge);
        }

        if self.perf_hud_visible {
            let summary = self.perf_summary();
            let plugins: Vec<LivePluginProfileEntry> = self
                .hooks
                .profiler_snapshot()
                .into_iter()
                .take(5)
                .map(|p| LivePluginProfileEntry {
                    avg_us: p.avg_us(),
                    ema_us: p.ema_us(),
                    max_us: p.max_us(),
                    plugin_id: p.plugin_id,
                    plugin_id_hash: p.plugin_id_hash,
                    call_count: p.call_count,
                    error_count: p.error_count,
                    disabled_hooks: p.disabled_hooks,
                    last_error: p.last_error,
                })
                .collect();
            self.perf_tracker
                .render_overlay(&mut dl, viewport_w, viewport_h, &summary, &plugins);
        }
        dl
    }
}

/// Detect the active `GameTargetProfile` from the host executable name.
/// Only the RDR2 testbed has an attachable host profile.
pub fn detect_target_profile(exe_name: &str) -> GameTargetProfile {
    if GameTargetProfile::supports_host(exe_name) {
        GameTargetProfile::rdr2_testbed()
    } else {
        GameTargetProfile::unsupported()
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn detect_live_module_base() -> u64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut core::ffi::c_void;
    }
    // SAFETY: Null pointer requests the base address (`HMODULE`) of the current process executable.
    unsafe { GetModuleHandleW(core::ptr::null()) as usize as u64 }
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn detect_live_module_base() -> u64 {
    0
}

fn write_json_dump(path: &Path, payload: &serde_json::Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(payload).map_err(std::io::Error::other)?;
    write_file_atomic(path, &bytes)
}

pub fn load_optional_address_lib(backlot_root: &Path) -> Option<AddressLib> {
    let blal = backlot_root.join("addresslib.blal");
    if blal.is_file() {
        if let Ok(bytes) = std::fs::read(&blal) {
            if let Ok(lib) = AddressLib::from_bytes(&bytes) {
                return Some(lib);
            }
        }
    }
    let json = backlot_root.join("addresslib.json");
    if json.is_file() {
        if let Ok(bytes) = std::fs::read(&json) {
            if let Ok(lib) = serde_json::from_slice::<AddressLib>(&bytes) {
                return Some(lib);
            }
        }
    }
    None
}

pub fn load_optional_crossmap(backlot_root: &Path, game_id: &str) -> Option<NativeCrossmap> {
    let blcm = backlot_root.join("crossmap.blcm");
    if blcm.is_file() {
        if let Ok(bytes) = std::fs::read(&blcm) {
            if let Ok(cm) = NativeCrossmap::from_bytes(&bytes) {
                return Some(cm);
            }
        }
    }
    let txt = backlot_root.join("crossmap.txt");
    if txt.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&txt) {
            if let Ok(cm) = NativeCrossmap::from_text(game_id, "auto", &raw) {
                return Some(cm);
            }
        }
    }
    None
}

/// Game-agnostic live runtime bootstrap session shared by Windows `DllMain` and headless
/// integration tests (detects target profile, resolves split paths, opens `Backlot.log`,
/// loads optional AddressLib/NativeCrossmap, loads packs/plugins, and serves Studio IPC).
#[derive(Debug)]
pub struct LiveBootstrapSession<B: GameBridge> {
    pub paths: BacklotPaths,
    pub profile: GameTargetProfile,
    pub logger: Option<Arc<StructuredFileLogger>>,
    pub ipc: Option<StudioIpcServer>,
    pub host: RuntimeHost<B>,
    capture_scratch: pose_capture::CaptureScratch,
    tick: TickId,
    applied_nudges_count: u64,
    processed_dump_count: u64,
    recent_dumps: Vec<(DumpKind, std::path::PathBuf)>,
    halted_by_safety_gate: bool,
    last_restore: Option<RestoreReport>,
    gate: SessionGate,
    safe_mode_path: std::path::PathBuf,
    safe_mode_state: SafeModeState,
    healthy_boot_marked: bool,
    pack_watcher: Option<PackDirWatcher>,
    plugin_watcher: Option<PluginDirWatcher>,
    #[cfg(feature = "menu")]
    last_creator_pointer_pos: Option<(i16, i16)>,
}

/// Where a session's safety gate lives.
#[derive(Debug)]
enum SessionGate {
    /// A private gate for headless and mock sessions. It confirms on the first clean probe,
    /// because a mock backend's answer is definitive.
    Owned(backlot_bridge::SafetyGate),
    /// The process-wide gate that hook entries and the live native backend also read.
    Process(&'static backlot_bridge::SafetyGate),
}

impl SessionGate {
    fn get(&self) -> &backlot_bridge::SafetyGate {
        match self {
            Self::Owned(gate) => gate,
            Self::Process(gate) => gate,
        }
    }
}

impl<B: GameBridge> LiveBootstrapSession<B> {
    pub fn start(
        bridge: B,
        game_root: impl Into<std::path::PathBuf>,
        exe_name: &str,
        ipc_port: u16,
        data_root_override: Option<std::path::PathBuf>,
    ) -> Self {
        let audio = if !GameTargetProfile::supports_host(exe_name)
            || std::any::type_name::<B>().ends_with("MockBridge")
        {
            // Keep headless/mock unit tests deterministic without opening host WASAPI devices.
            AudioEngine::new(DEFAULT_OUTPUT_SAMPLE_RATE)
        } else {
            AudioEngine::new_live(DEFAULT_OUTPUT_SAMPLE_RATE)
        };
        Self::start_with_audio(bridge, game_root, exe_name, ipc_port, data_root_override, audio)
    }

    pub fn start_with_audio(
        bridge: B,
        game_root: impl Into<std::path::PathBuf>,
        exe_name: &str,
        ipc_port: u16,
        data_root_override: Option<std::path::PathBuf>,
        audio: AudioEngine,
    ) -> Self {
        let profile = detect_target_profile(exe_name);
        let paths = BacklotPaths::resolve(game_root, data_root_override);
        if !GameTargetProfile::supports_host(exe_name) {
            // Direct Rust callers can bypass both Windows entry points. Keep
            // this session inert before filesystem, plugin or IPC bootstrap.
            let mut host = RuntimeHost::new_with_audio(bridge, &[], audio);
            host.target_profile = profile.clone();
            return Self {
                safe_mode_path: safe_mode_path(&paths.data_root),
                paths,
                profile,
                logger: None,
                ipc: None,
                host,
                capture_scratch: pose_capture::CaptureScratch::default(),
                tick: 0,
                applied_nudges_count: 0,
                processed_dump_count: 0,
                recent_dumps: Vec::new(),
                halted_by_safety_gate: true,
                last_restore: None,
                gate: SessionGate::Owned(backlot_bridge::SafetyGate::new(1)),
                safe_mode_state: SafeModeState::default(),
                healthy_boot_marked: false,
                pack_watcher: None,
                plugin_watcher: None,
                #[cfg(feature = "menu")]
                last_creator_pointer_pos: None,
            };
        }
        let _ = paths.ensure_dirs();

        let logger = StructuredFileLogger::new(&paths.logs_dir, DEFAULT_MAX_LOG_BYTES)
            .ok()
            .map(Arc::new);
        if let Some(log) = &logger {
            let _ = install_tracing_logger(Arc::clone(log));
            let _ = log.log(
                "INFO",
                "bootstrap",
                &format!(
                    "starting Backlot (target={}, engine={}, game_root={}, data_root={})",
                    profile.game_id,
                    profile.engine_gen,
                    paths.game_root.display(),
                    paths.data_root.display()
                ),
            );
        }

        let safe_mode_file = safe_mode_path(&paths.data_root);
        let mut safe_mode_state = load_safe_mode_state(&safe_mode_file);
        let boot_decision = safe_mode_state.begin_boot(now_unix_ms());
        let _ = save_safe_mode_state_atomic(&safe_mode_file, &safe_mode_state);

        let bridge_caps = bridge.capabilities();
        let bridge_has_basic_caps = bridge_caps.supports_additive_bone_masks
            || bridge_caps.supports_two_bone_ik
            || bridge_caps.supports_continuous_euphoria
            || bridge_caps.supports_scaleform_hud;

        let mut host = RuntimeHost::new_with_audio(bridge, &[], audio);
        host.target_profile = profile.clone();
        host.set_backlot_paths(paths.clone());
        host.set_crash_log_path(paths.logs_dir.join("BacklotCrash.json"));
        host.set_safe_mode(boot_decision.safe_mode_active, boot_decision.reason.clone());
        if let Some(log) = &logger {
            host.set_logger(Arc::clone(log));
            if boot_decision.safe_mode_active {
                let _ = log.log(
                    "WARN",
                    "safe_mode",
                    boot_decision
                        .reason
                        .as_deref()
                        .unwrap_or("Safe Mode active"),
                );
            }
        }

        let addr_lib = load_optional_address_lib(&paths.backlot_root);
        let expected_pe_ts = addr_lib.as_ref().map(|lib| lib.header.pe_timestamp);
        let crossmap = load_optional_crossmap(&paths.backlot_root, &profile.game_id);
        let live_image_base = detect_live_module_base();
        if addr_lib.is_some() || crossmap.is_some() {
            host.set_address_lib_and_crossmap(live_image_base, addr_lib.as_ref(), crossmap.as_ref());
            host.target_profile.address_lib = addr_lib;
            host.target_profile.crossmap = crossmap;
            if let Some(log) = &logger {
                let _ = log.log(
                    "INFO",
                    "bootstrap",
                    &format!(
                        "loaded lookup tables (addresslib={}, crossmap={})",
                        host.target_profile.address_lib.is_some(),
                        host.target_profile.crossmap.is_some()
                    ),
                );
            }
        }

        let (skip_ids, skip_all_third_party) = if boot_decision.safe_mode_active {
            if let Some(bisect) = &safe_mode_state.bisect {
                (bisect.disabled_subset().into_iter().collect(), false)
            } else {
                (BTreeSet::new(), true)
            }
        } else {
            (BTreeSet::new(), false)
        };

        match host.load_from_paths_with_options(&paths, 0, &skip_ids, skip_all_third_party) {
            Ok(()) => {
                if let Some(log) = &logger {
                    let _ = log.log(
                        "INFO",
                        "bootstrap",
                        &format!(
                            "loaded {} pack(s), {} plugin(s), {} quarantined (safe_mode={})",
                            host.loaded_pack_count(),
                            host.loaded_plugin_count(),
                            host.quarantined_packs.len(),
                            boot_decision.safe_mode_active
                        ),
                    );
                }
            }
            Err(err) => {
                if let Some(log) = &logger {
                    let _ = log.log("WARN", "bootstrap", &format!("load_from_paths error: {err}"));
                }
            }
        }

        let addresslib_path = [
            paths.backlot_root.join("addresslib.blal"),
            paths.backlot_root.join("addresslib.json"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        let boot_ctx = BootSelfTestContext {
            bridge_name: profile.module_name.clone(),
            bridge_tier: profile.engine_gen.clone(),
            bridge_has_basic_caps,
            addresslib_path,
            expected_pe_timestamp: expected_pe_ts,
            saves_dir: Some(paths.saves_dir.clone()),
            logs_dir: Some(paths.logs_dir.clone()),
        };
        let boot_report = run_boot_selftest_with_context(&boot_ctx);
        let boot_selftest_path = paths.logs_dir.join("boot_selftest.json");
        let _ = write_boot_selftest_atomic(&boot_selftest_path, &boot_report);
        host.record_boot_selftest_report(&boot_report);
        if boot_decision.safe_mode_active {
            host.push_toast_warning(
                "Safe Mode Active",
                "Crash recovery mode skipped 3rd-party mods.",
            );
        }
        #[cfg(feature = "menu")]
        host.sync_builtin_system_tabs();
        if let Some(log) = &logger {
            let level = if boot_report.passed { "INFO" } else { "WARN" };
            let _ = log.log(
                level,
                "selftest",
                &format!(
                    "boot selftest passed={} checks={} elapsed_us={}",
                    boot_report.passed,
                    boot_report.checks.len(),
                    boot_report.total_elapsed_us
                ),
            );
        }

        let mut pack_watcher = if paths.packs_dir.is_dir() {
            let mut w = PackDirWatcher::new(&paths.packs_dir);
            w.prime();
            Some(w)
        } else {
            None
        };
        let _ = &mut pack_watcher;

        let mut plugin_watcher = if paths.plugins_dir.is_dir() {
            let mut w = PluginDirWatcher::new(paths.plugins_dir.clone());
            w.prime();
            Some(w)
        } else {
            None
        };
        let _ = &mut plugin_watcher;

        let ipc = match StudioIpcServer::bind(ipc_port) {
            Ok(server) => {
                let summary = host.live_world_summary();
                let traces = host.bridge.recent_native_traces(128);
                let profiler = host.build_ipc_profiler_entries();
                let telemetry = host.build_ipc_telemetry_payload();
                let perf_summary = host.perf_summary();
                let recent_logs = host.build_ipc_recent_logs();
                let streaming_stats = host.streaming_snapshot();
                let live_capabilities = host.live_capabilities();
                if let Ok(mut guard) = server.state().lock() {
                    guard.status = backlot_bridge::LiveSessionStatus {
                        attached: true,
                        // Nothing is proved until the gate has seen clean session probes.
                        single_player_safe: false,
                        game_build: format!("{}:{}", profile.game_id, profile.engine_gen),
                        tick: 0,
                        active_scenes: host.runner.active_count(),
                        loaded_packs: host.loaded_pack_count(),
                        loaded_plugins: host.loaded_plugin_count(),
                        ..Default::default()
                    };
                    guard.boot_selftest = boot_report.to_ipc_summary();
                    guard.live_capabilities = Some(live_capabilities);
                    guard.snapshot = summary;
                    guard.native_traces = traces;
                    guard.profiler = profiler;
                    guard.telemetry = telemetry;
                    guard.perf_summary = perf_summary;
                    if let Some((mapped, latest)) = recent_logs {
                        guard.recent_logs = mapped;
                        guard.latest_log_seq = latest;
                    }
                    guard.streaming_stats = streaming_stats;
                }
                if let Some(log) = &logger {
                    let _ = log.log(
                        "INFO",
                        "ipc",
                        &format!("Studio IPC listening on 127.0.0.1:{}", server.port()),
                    );
                }
                Some(server)
            }
            Err(err) => {
                if let Some(log) = &logger {
                    let _ = log.log("WARN", "ipc", &format!("failed to bind Studio IPC: {err}"));
                }
                None
            }
        };

        Self {
            paths,
            profile,
            logger,
            ipc,
            host,
            capture_scratch: pose_capture::CaptureScratch::default(),
            tick: 0,
            applied_nudges_count: 0,
            processed_dump_count: 0,
            recent_dumps: Vec::new(),
            halted_by_safety_gate: false,
            last_restore: None,
            gate: SessionGate::Owned(backlot_bridge::SafetyGate::new(1)),
            safe_mode_path: safe_mode_file,
            safe_mode_state,
            healthy_boot_marked: false,
            pack_watcher,
            plugin_watcher,
            #[cfg(feature = "menu")]
            last_creator_pointer_pos: None,
        }
    }

    #[cfg(feature = "menu")]
    fn close_creator_overlay(&mut self) {
        if self.host.ui_ctrl.creator.pending_action_count() > 0 {
            let _ = self.host.process_creator_overlay_actions();
        }
        self.host.ui_ctrl.creator.visible = false;
        self.host.ui_ctrl.creator.show_body_proxy = false;
        self.host.body_proxy_wireframe_on = false;
        self.host.ui_ctrl.creator.show_corridor_debug = false;
        self.host.corridor_debug_wireframe_on = false;
        self.host.ui_ctrl.creator.wireframes = OverlayWireframeFlags::default();
        self.last_creator_pointer_pos = None;
        self.host
            .push_toast_info("Creator Overlay", "Creator Overlay OFF");
    }

    /// Returns `true` when the current session started in crash-loop or forced Safe Mode.
    pub fn is_safe_mode_active(&self) -> bool {
        self.host.is_safe_mode_active()
    }

    fn derive_camera_projection(
        &self,
        vw: u32,
        vh: u32,
    ) -> Option<backlot_native::CameraProjection> {
        let should_project = {
            #[cfg(feature = "menu")]
            {
                let wf = self.host.ui_ctrl.creator.wireframes;
                self.host.ui_ctrl.creator.visible
                    || self.host.ui_ctrl.director.visible
                    || self.host.ui_ctrl.creator.show_body_proxy
                    || self.host.ui_ctrl.creator.show_corridor_debug
                    || wf.show_corridors
                    || wf.show_sockets
                    || wf.show_ik_pins
            }
            #[cfg(not(feature = "menu"))]
            {
                false
            }
        };
        if !should_project {
            return None;
        }
        camera_projection_from_snapshot(&self.host.main_snapshot, vw, vh).map(|(p, _)| p)
    }
}

fn camera_projection_from_snapshot(
    snapshot: &WorldSnapshot,
    vw: u32,
    vh: u32,
) -> Option<(backlot_native::CameraProjection, [f32; 3])> {
    if let Some(listener) = snapshot.listener_transform {
        let [qx, qy, qz, qw] = listener.rotation;
        let fwd = [
            2.0 * (qx * qy - qw * qz),
            1.0 - 2.0 * (qx * qx + qz * qz),
            2.0 * (qy * qz + qw * qx),
        ];
        let up = [
            2.0 * (qx * qz + qw * qy),
            2.0 * (qy * qz - qw * qx),
            1.0 - 2.0 * (qx * qx + qy * qy),
        ];
        let fov = if snapshot.camera_fov_deg >= 10.0 {
            snapshot.camera_fov_deg
        } else {
            50.0
        };
        return Some((
            backlot_native::CameraProjection::from_pose(listener.position, fwd, up, fov, vw, vh),
            listener.position,
        ));
    }
    let player = snapshot
        .actors
        .iter()
        .find(|a| a.handle == snapshot.player_handle)
        .or_else(|| snapshot.actors.first())?;
    let pos = player.root.position;
    let eye = [pos[0], pos[1] - 3.5, pos[2] + 1.6];
    let target = [pos[0], pos[1], pos[2] + 1.0];
    let fwd = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
    Some((
        backlot_native::CameraProjection::from_pose(eye, fwd, [0.0, 0.0, 1.0], 60.0, vw, vh),
        eye,
    ))
}

impl<B: GameBridge> LiveBootstrapSession<B> {

    /// Returns `true` when the continuous anti-cheat or Online network session gate tripped.
    pub fn is_halted_by_safety_gate(&self) -> bool {
        self.halted_by_safety_gate
    }

    /// The safety gate this session drives.
    pub fn safety_gate(&self) -> &backlot_bridge::SafetyGate {
        self.gate.get()
    }

    /// Makes this session drive the process-wide gate instead of its private one.
    ///
    /// A session running inside the game must call this before its first `step_once`, so that
    /// hook entries and the native backend see the same state the session does. The process
    /// gate needs [`backlot_bridge::SafetyGate::LIVE_CONFIRM_PROBES`] clean probes to confirm.
    pub fn bind_process_safety_gate(&mut self, gate: &'static backlot_bridge::SafetyGate) {
        if self.halted_by_safety_gate {
            return;
        }
        self.gate = SessionGate::Process(gate);
        self.publish_safety_status();
    }

    /// Populate `BacklotCore.dll` generation and reload diagnostics in `LiveSessionStatus`.
    pub fn set_core_metadata(
        &mut self,
        generation: u32,
        dll_path: Option<String>,
        loaded_unix_ms: u64,
        last_reload_error: Option<String>,
    ) {
        if let Some(server) = &self.ipc {
            let mut guard = match server.state().lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.status.core_generation = generation;
            guard.status.core_dll_path = dll_path;
            guard.status.core_loaded_unix_ms = loaded_unix_ms;
            guard.status.last_core_reload_error = last_reload_error.clone();
        }
        if let Some(err) = last_reload_error {
            self.host.notify_core_reload(
                "Core Reload Failed — Rolled Back",
                &err,
                true,
            );
        } else if generation > 1 {
            self.host.notify_core_reload(
                &format!("Core Reloaded (Gen {generation})"),
                "BacklotCore.dll hot-reload active",
                false,
            );
        }
    }

    /// Register the IPC handler invoked for `StudioIpcRequest::ReloadCore`.
    pub fn set_core_reload_handler(&self, handler: CoreReloadHandler) {
        if let Some(server) = &self.ipc {
            server.set_core_reload_handler(handler);
        }
    }

    /// Restores the game state Backlot changed, ahead of an unload. Call it on the script
    /// fiber. It does nothing, and returns `false`, unless the gate is confirmed: a tripped or
    /// unproved session must not issue natives, not even to clean up. It also returns `false`
    /// (and leaves the restore pending) when the bridge rejected the restore for coming from
    /// off its script fiber or a scene, preview or fitting release is still pending.
    pub fn restore_game_state(&mut self) -> bool {
        let report = self.restore_on_fiber();
        self.last_restore = Some(report);
        self.gate.get().is_confirmed() && report.success()
    }

    /// Mirrors the gate into the Studio IPC status. Blocks briefly on the IPC lock, so it is
    /// only called on gate transitions, never per tick.
    fn publish_safety_status(&self) {
        let safe = self.gate.get().is_confirmed();
        if let Some(server) = &self.ipc {
            let mut guard = match server.state().lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if let SessionGate::Process(gate) = &self.gate {
                guard.process_gate = Some(gate);
            }
            guard.status.single_player_safe = safe;
            if safe {
                // A capture armed during confirmation starts at this tick.
                // Paused ticks while the gate was unknown precede that window.
                guard.status.tick = guard.status.tick.max(self.tick.saturating_sub(1));
            } else {
                guard.reconcile_capture();
                if let Some(window) = &mut guard.pose_capture {
                    window.stop(backlot_bridge::pose_capture::CaptureStop::Safety);
                }
            }
        }
    }

    fn halt_on_gate_trip(&mut self, reason: &str) {
        self.halted_by_safety_gate = true;
        #[cfg(feature = "menu")]
        {
            self.host.close_stage_director();
            self.host.ui_ctrl.director.queue_clear();
        }
        let torn_down = self.host.halt_without_native_output(self.tick);
        if let Some(log) = &self.logger {
            let _ = log.log(
                "ERROR",
                "gate",
                &format!(
                    "single-player / Online safety gate tripped ({reason}); halted runtime, discarded queued commands and issued no native calls (scenes dropped={torn_down})"
                ),
            );
        }
        let cleared = backlot_native::OverlayDrawList::default();
        let _ = backlot_native::global_overlay_queue().publish_draw_list(&cleared);
        self.publish_safety_status();
    }

    pub fn ipc_port(&self) -> Option<u16> {
        self.ipc.as_ref().map(StudioIpcServer::port)
    }

    /// Total number of Studio IPC `SetNudge` entries drained and applied into `host.nudges`.
    pub fn applied_nudges_count(&self) -> u64 {
        self.applied_nudges_count
    }

    /// Total number of Studio IPC `TriggerDump` requests executed and written to disk.
    pub fn processed_dump_count(&self) -> u64 {
        self.processed_dump_count
    }

    /// Bounded log (most recent 64 entries) of completed Studio diagnostic dumps.
    pub fn recent_dumps(&self) -> &[(DumpKind, std::path::PathBuf)] {
        &self.recent_dumps
    }

    pub fn step_once(&mut self) {
        if self.halted_by_safety_gate {
            return;
        }
        if self.gate.get().is_tripped() {
            // Latched outside this session, for example by a hook entry that caught a panic.
            self.halt_on_gate_trip("latched outside the session");
            return;
        }
        // A resumed session may acquire new scene ownership after a previous restore.
        self.last_restore = None;
        self.tick = self.tick.saturating_add(1);

        let probe = self.host.bridge.probe_session();
        let periodic_ac_blocked = if self.tick == 1 || self.tick.is_multiple_of(30) {
            is_online_or_anticheat_active()
        } else {
            false
        };
        let before = self.gate.get().state();
        let after = self.gate.get().observe(probe, periodic_ac_blocked);
        match after {
            backlot_bridge::GateState::Tripped => {
                let reason = if periodic_ac_blocked {
                    "anti-cheat module or Online launch flag present"
                } else {
                    "session natives report Online"
                };
                self.halt_on_gate_trip(reason);
                return;
            }
            backlot_bridge::GateState::Unknown => {
                // Single-player is not proved, so this tick does nothing: no plugins, no
                // commands, no natives beyond the probe itself.
                if before == backlot_bridge::GateState::Confirmed {
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "WARN",
                            "gate",
                            "single-player proof lost (session probe unanswered); runtime paused until it is re-established",
                        );
                    }
                    self.publish_safety_status();
                } else if self.tick == 600 {
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "WARN",
                            "gate",
                            "single-player still unproved after 600 ticks; Backlot stays inert",
                        );
                    }
                }
                return;
            }
            backlot_bridge::GateState::Confirmed => {
                if before != backlot_bridge::GateState::Confirmed {
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "INFO",
                            "gate",
                            &format!("single-player confirmed at tick {}; runtime active", self.tick),
                        );
                    }
                    self.publish_safety_status();
                }
            }
        }

        // Poll gamepad transitions + drain keyboard/pointer transitions captured by DX12 WndProc.
        backlot_native::poll_xinput_gamepad_to_queue();
        #[cfg(feature = "menu")]
        {
            let mut pointers = Vec::new();
            backlot_native::global_overlay_queue().drain_pointers(128, &mut pointers);
            let (vw, vh) = backlot_native::global_overlay_queue().viewport_size();
            let creator_lay = CreatorOverlayLayout::compute(vw, vh, self.host.perf_hud_visible);
            let director_cam = if self.host.ui_ctrl.director.visible {
                self.derive_camera_projection(vw, vh)
            } else {
                None
            };
            for ptr in pointers {
                let px = ptr.x as f32;
                let py = ptr.y as f32;
                let mut handled_by_creator = false;
                if self.host.ui_ctrl.creator.visible {
                    if let Some(row) = creator_lay.hit_test_row(px, py) {
                        handled_by_creator = true;
                        match ptr.kind {
                            backlot_native::OverlayPointerKind::Move => {
                                let moved_enough = match self.last_creator_pointer_pos {
                                    None => true,
                                    Some((prev_x, prev_y)) => {
                                        let dx = (i32::from(ptr.x) - i32::from(prev_x)).abs();
                                        let dy = (i32::from(ptr.y) - i32::from(prev_y)).abs();
                                        dx.max(dy) >= 2
                                    }
                                };
                                if moved_enough {
                                    self.host.ui_ctrl.creator.selected_row = row;
                                }
                            }
                            backlot_native::OverlayPointerKind::LeftDown => {
                                self.host.ui_ctrl.creator.selected_row = row;
                                if CreatorOverlayState::row_is_horizontal_slider(row) {
                                    let dir = if px < creator_lay.x + creator_lay.width * 0.5 {
                                        -1
                                    } else {
                                        1
                                    };
                                    self.host.ui_ctrl.creator.adjust_horizontal(dir);
                                } else {
                                    self.host.ui_ctrl.creator.activate_selected();
                                }
                            }
                            backlot_native::OverlayPointerKind::Wheel
                            | backlot_native::OverlayPointerKind::LeftUp
                            | backlot_native::OverlayPointerKind::RightDown
                            | backlot_native::OverlayPointerKind::RightUp => {}
                        }
                    }
                }
                if ptr.kind == backlot_native::OverlayPointerKind::Move {
                    self.last_creator_pointer_pos = Some((ptr.x, ptr.y));
                }
                if !handled_by_creator && self.host.ui_ctrl.director.visible {
                    let _ = self.host.handle_director_pointer(
                        ptr,
                        vw,
                        vh,
                        director_cam.as_ref(),
                        self.tick,
                    );
                } else if !handled_by_creator && self.host.menu_host.is_open() {
                    match ptr.kind {
                        backlot_native::OverlayPointerKind::Move => {
                            let _ = self.host.ui_ctrl.drawer.update_hover(
                                &self.host.menu_host,
                                24.0,
                                24.0,
                                px,
                                py,
                            );
                        }
                        backlot_native::OverlayPointerKind::LeftDown => {
                            let _ = self.host.ui_ctrl.drawer.hit_test_and_click(
                                &mut self.host.menu_host,
                                24.0,
                                24.0,
                                px,
                                py,
                            );
                        }
                        backlot_native::OverlayPointerKind::Wheel => {
                            let delta = if ptr.wheel_delta > 0 {
                                -1
                            } else if ptr.wheel_delta < 0 {
                                1
                            } else {
                                0
                            };
                            if delta != 0 {
                                self.host.ui_ctrl.drawer.scroll_by(&self.host.menu_host, delta);
                            }
                        }
                        backlot_native::OverlayPointerKind::LeftUp
                        | backlot_native::OverlayPointerKind::RightDown
                        | backlot_native::OverlayPointerKind::RightUp => {}
                    }
                } else if !handled_by_creator
                    && !self.host.menu_host.is_open()
                    && ptr.kind == backlot_native::OverlayPointerKind::Wheel
                {
                    self.host
                        .push_live_camera_wheel_delta(i32::from(ptr.wheel_delta));
                }
            }
        }
        let mut keys = Vec::new();
        backlot_native::global_overlay_queue().drain_keys(128, &mut keys);
        let (key_vw, key_vh) = backlot_native::global_overlay_queue().viewport_size();
        let _now_ms = (self.host.main_snapshot.sim_time_sec.max(0.0) * 1000.0) as u64;
        for ev in keys {
            if ev.focus_lost {
                self.host.live_freecam_held_keys.clear();
                self.host.live_freecam_wheel_accum = 0;
                #[cfg(feature = "menu")]
                {
                    self.host.ui_ctrl.arbiter.on_focus_lost();
                    self.host.ui_ctrl.director.rmb_camera_held = false;
                    self.host.ui_ctrl.director.preview_dragging = false;
                    self.host.ui_ctrl.director.pointer_pos = None;
                    self.last_creator_pointer_pos = None;
                }
                continue;
            }
            if ev.is_down {
                self.host.live_freecam_held_keys.insert(ev.vk);
            } else {
                self.host.live_freecam_held_keys.remove(&ev.vk);
            }
            #[cfg(feature = "menu")]
            {
                let _ = self
                    .host
                    .ui_ctrl
                    .arbiter
                    .on_key_event(ev.vk, ev.is_down, _now_ms);
                self.host
                    .ui_ctrl
                    .arbiter
                    .set_modifiers(u32::from(ev.modifiers));
            }
            let is_fresh_press = ev.is_down && !ev.was_down;
            #[cfg(feature = "menu")]
            let is_menu_dir_repeat = ev.is_down
                && ev.was_down
                && (self.host.ui_ctrl.creator.visible
                    || self.host.ui_ctrl.director.visible
                    || self.host.menu_host.is_open())
                && matches!(
                    ev.vk,
                    0x08 | 0x25
                        | 0x26
                        | 0x27
                        | 0x28
                        | backlot_native::VK_GAMEPAD_DPAD_UP
                        | backlot_native::VK_GAMEPAD_DPAD_DOWN
                        | backlot_native::VK_GAMEPAD_DPAD_LEFT
                        | backlot_native::VK_GAMEPAD_DPAD_RIGHT
                );
            #[cfg(not(feature = "menu"))]
            let is_menu_dir_repeat = false;

            if is_fresh_press || is_menu_dir_repeat {
                if is_fresh_press && ev.vk == 0x79 {
                    // VK_F10: toggle live resmon Perf HUD
                    self.host.toggle_perf_hud();
                    continue;
                }
                #[cfg(feature = "menu")]
                if is_fresh_press
                    && ev.vk == 0x58
                    && !self.host.ui_ctrl.director.visible
                    && !self.host.menu_host.is_open()
                    && !self.host.ui_ctrl.creator.visible
                    && self.host.has_active_director_scene()
                {
                    // 'X': stop active Stage Director scene even after the dock is closed.
                    self.host.ui_ctrl.director.queue_running = false;
                    self.host.director_stop_scene();
                    continue;
                }
                if is_fresh_press && self.host.is_live_camera_unlocked() {
                    #[cfg(feature = "menu")]
                    let cam_ui_open = self.host.menu_host.is_open()
                        || self.host.ui_ctrl.creator.visible
                        || (self.host.ui_ctrl.director.visible
                            && !self.host.ui_ctrl.director.rmb_camera_held);
                    #[cfg(not(feature = "menu"))]
                    let cam_ui_open = false;
                    if !cam_ui_open {
                        if ev.vk == 0x43 {
                            // 'C': toggle Orbit <-> Free-Fly while camera is unlocked
                            self.host.toggle_live_camera_mode();
                            continue;
                        }
                        if ev.vk == 0x58 && self.host.live_camera_mode() == LiveCameraMode::Orbit {
                            // 'X': reset orbit pan & radius back onto the scene actors
                            self.host.reset_live_camera_orbit();
                            continue;
                        }
                    }
                }
                #[cfg(feature = "menu")]
                {
                    if is_fresh_press && ev.vk == 0x73 {
                        // VK_F4: toggle interactive menu drawer
                        if self.host.ui_ctrl.director.visible {
                            self.host.close_stage_director();
                        }
                        let next_open = !self.host.menu_host.is_open();
                        self.host.menu_host.set_open(next_open);
                        self.host.ui_ctrl.drawer.clamp_to_host(&self.host.menu_host);
                        if let Some(ext) = self.host.external_menu_asi {
                            ext.set_open(next_open);
                        }
                        continue;
                    }
                    if is_fresh_press
                        && (ev.vk == backlot_menu::STAGE_DIRECTOR_ALT_TOGGLE_VK
                            || (ev.vk == self.host.stage_director_toggle_vk()
                                && (self.host.ui_ctrl.director.visible
                                    || self
                                        .host
                                        .hotkeys
                                        .dispatch_key_press(KeyChord::new(ev.vk, 0))
                                        .is_empty())))
                    {
                        // VK_F8 (or VK_F3 fallback): toggle Stage Director dock
                        let _ = self.host.toggle_stage_director();
                        continue;
                    }
                    if is_fresh_press && ev.vk == 0x78 {
                        // VK_F9: toggle creator overlay + auto-enable Body Proxy wireframe & Toast
                        if self.host.ui_ctrl.creator.visible {
                            self.close_creator_overlay();
                        } else {
                            self.host.ui_ctrl.creator.visible = true;
                            self.last_creator_pointer_pos = None;
                            let wf = self.host.ui_ctrl.creator.wireframes;
                            let any_wireframe = self.host.ui_ctrl.creator.show_body_proxy
                                || self.host.ui_ctrl.creator.show_corridor_debug
                                || wf.show_corridors
                                || wf.show_sockets
                                || wf.show_ik_pins
                                || wf.show_sdf_slice;
                            if !any_wireframe {
                                self.host.ui_ctrl.creator.show_body_proxy = true;
                                self.host.body_proxy_wireframe_on = true;
                            }
                            let body_state = if self.host.ui_ctrl.creator.show_body_proxy {
                                "ON"
                            } else {
                                "OFF"
                            };
                            self.host.push_toast_info(
                                "Creator Overlay",
                                format!(
                                    "Creator Overlay ON — Arrows/Enter | Body Proxy Wireframe {body_state}"
                                ),
                            );
                        }
                        continue;
                    }
                    let mapped_vk = match ev.vk {
                        backlot_native::VK_GAMEPAD_DPAD_UP => 0x26,
                        backlot_native::VK_GAMEPAD_DPAD_DOWN => 0x28,
                        backlot_native::VK_GAMEPAD_DPAD_LEFT => 0x25,
                        backlot_native::VK_GAMEPAD_DPAD_RIGHT => 0x27,
                        backlot_native::VK_GAMEPAD_A => 0x0D,
                        backlot_native::VK_GAMEPAD_B => 0x1B,
                        backlot_native::VK_GAMEPAD_LEFT_SHOULDER => 0xDB,
                        backlot_native::VK_GAMEPAD_RIGHT_SHOULDER => 0xDD,
                        other => other,
                    };
                    if self.host.ui_ctrl.creator.visible {
                        let consumed = match mapped_vk {
                            key if is_fresh_press && self.host.inspector.key(key) => true,
                            0x26 => {
                                self.host.ui_ctrl.creator.move_up();
                                true
                            }
                            0x28 => {
                                self.host.ui_ctrl.creator.move_down();
                                true
                            }
                            0x25 => {
                                if is_fresh_press
                                    || CreatorOverlayState::row_is_horizontal_slider(
                                        self.host.ui_ctrl.creator.selected_row,
                                    )
                                {
                                    self.host.ui_ctrl.creator.adjust_horizontal(-1);
                                }
                                true
                            }
                            0x27 => {
                                if is_fresh_press
                                    || CreatorOverlayState::row_is_horizontal_slider(
                                        self.host.ui_ctrl.creator.selected_row,
                                    )
                                {
                                    self.host.ui_ctrl.creator.adjust_horizontal(1);
                                }
                                true
                            }
                            0x0D | 0x20 if is_fresh_press => {
                                self.host.ui_ctrl.creator.activate_selected();
                                true
                            }
                            0x1B if is_fresh_press => {
                                self.close_creator_overlay();
                                true
                            }
                            _ => false,
                        };
                        if consumed {
                            continue;
                        }
                    }
                    if self.host.ui_ctrl.director.visible {
                        let director_key_cam = self.derive_camera_projection(key_vw, key_vh);
                        if self.host.handle_director_key(
                            mapped_vk,
                            is_fresh_press,
                            key_vw,
                            key_vh,
                            director_key_cam.as_ref(),
                        ) {
                            continue;
                        }
                    }
                    if self.host.menu_host.is_open() {
                        if !self.host.menu_host.welcome_guide().dismissed {
                            let guide_consumed = if is_fresh_press {
                                match mapped_vk {
                                    0x25 => {
                                        self.host.menu_host.welcome_guide_mut().prev_page();
                                        true
                                    }
                                    0x27 => {
                                        self.host.menu_host.welcome_guide_mut().next_page();
                                        true
                                    }
                                    0x0D | 0x1B => {
                                        self.host.menu_host.welcome_guide_mut().dismiss();
                                        true
                                    }
                                    _ => false,
                                }
                            } else {
                                matches!(mapped_vk, 0x25 | 0x27)
                            };
                            if guide_consumed {
                                continue;
                            }
                        }
                        if is_fresh_press && mapped_vk == 0xBF {
                            self.host.ui_ctrl.drawer.search_active =
                                !self.host.ui_ctrl.drawer.search_active;
                            continue;
                        }
                        if self.host.ui_ctrl.drawer.search_active {
                            if is_fresh_press {
                                let search_consumed = match mapped_vk {
                                    0x08 => {
                                        self.host.ui_ctrl.drawer.pop_search_char();
                                        true
                                    }
                                    0x1B => {
                                        self.host.ui_ctrl.drawer.clear_search();
                                        true
                                    }
                                    0x0D => {
                                        self.host.ui_ctrl.drawer.search_active = false;
                                        true
                                    }
                                    0x20 => {
                                        self.host.ui_ctrl.drawer.push_search_char(' ');
                                        true
                                    }
                                    0x30..=0x39 => {
                                        let ch = (mapped_vk as u8) as char;
                                        self.host.ui_ctrl.drawer.push_search_char(ch);
                                        true
                                    }
                                    0x41..=0x5A => {
                                        let ch = ((mapped_vk as u8) as char).to_ascii_lowercase();
                                        self.host.ui_ctrl.drawer.push_search_char(ch);
                                        true
                                    }
                                    _ => false,
                                };
                                if search_consumed {
                                    continue;
                                }
                            }
                        } else if is_fresh_press
                            && mapped_vk == 0x1B
                            && !self.host.ui_ctrl.drawer.search_query.is_empty()
                        {
                            self.host.ui_ctrl.drawer.clear_search();
                            continue;
                        }

                        let consumed = match mapped_vk {
                            0x26 => {
                                self.host.ui_ctrl.drawer.move_up(&self.host.menu_host);
                                true
                            }
                            0x28 => {
                                self.host.ui_ctrl.drawer.move_down(&self.host.menu_host);
                                true
                            }
                            0x25 => self
                                .host
                                .ui_ctrl
                                .drawer
                                .adjust_horizontal(&mut self.host.menu_host, -1),
                            0x27 => self
                                .host
                                .ui_ctrl
                                .drawer
                                .adjust_horizontal(&mut self.host.menu_host, 1),
                            0x0D if is_fresh_press => {
                                self.host.ui_ctrl.drawer.activate(&mut self.host.menu_host)
                            }
                            0x09 if is_fresh_press && ev.modifiers & 0x06 == 0
                                && !self.host.ui_ctrl.creator.visible
                                && self.host.menu_host.welcome_guide().dismissed
                                && !self.host.ui_ctrl.drawer.search_active =>
                            {
                                if ev.modifiers & 1 != 0 {
                                    self.host.ui_ctrl.drawer.prev_tab(&self.host.menu_host);
                                } else {
                                    self.host.ui_ctrl.drawer.next_tab(&self.host.menu_host);
                                }
                                true
                            }
                            0xDB if is_fresh_press => {
                                self.host.ui_ctrl.drawer.prev_tab(&self.host.menu_host);
                                true
                            }
                            0xDD if is_fresh_press => {
                                self.host.ui_ctrl.drawer.next_tab(&self.host.menu_host);
                                true
                            }
                            0x1B if is_fresh_press => {
                                self.host.menu_host.set_open(false);
                                true
                            }
                            _ => false,
                        };
                        if consumed {
                            continue;
                        }
                    } else if is_fresh_press && self.host.ui_ctrl.radial.open {
                        let radial_len = self.host.ui_registry.radial_entries().len();
                        let consumed = match mapped_vk {
                            0x25 | 0x26 => {
                                self.host.ui_ctrl.radial.cycle_prev(radial_len);
                                true
                            }
                            0x27 | 0x28 => {
                                self.host.ui_ctrl.radial.cycle_next(radial_len);
                                true
                            }
                            0x1B => {
                                self.host.ui_ctrl.radial.open = false;
                                true
                            }
                            _ => false,
                        };
                        if consumed {
                            continue;
                        }
                    }
                    if matches!(
                        self.host.ui_ctrl.arbiter.focus(),
                        InputFocusLevel::TextInputModal | InputFocusLevel::NativePauseMenu
                    ) {
                        continue;
                    }
                }
                if is_fresh_press {
                    let _ = self.host.dispatch_key_press(
                        KeyChord::new(ev.vk, u32::from(ev.modifiers)),
                        self.tick,
                    );
                }
            }
        }

        let mut capture_plan = None;
        // Snapshot #1 (pre-tick, non-blocking): when a world snapshot is already available
        // (tick 2+), drain pending Studio alignment nudges via a single `try_lock()` so IK
        // retargeting reflects them immediately without ever blocking the 60 Hz script fiber.
        if let Some(server) = &self.ipc {
            let pending_nudges = server.state().try_lock().ok().map(|mut guard| {
                guard.reconcile_capture();
                capture_plan = guard.pose_capture.as_mut().and_then(|c| c.plan_for_tick(self.tick));
                if self.host.main_snapshot.actors.is_empty() {
                    return BTreeMap::new();
                }
                std::mem::take(&mut guard.nudges)
            });
            if let Some(pending_nudges) = pending_nudges {
                let applied = self.host.apply_ipc_nudges_batch(pending_nudges);
                if applied > 0 {
                    self.applied_nudges_count =
                        self.applied_nudges_count.saturating_add(applied as u64);
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "INFO",
                            "ipc",
                            &format!("applied {applied} Studio alignment nudge(s)"),
                        );
                    }
                }
            }
        }

        #[cfg(feature = "menu")]
        {
            let _ = self.host.process_creator_overlay_actions();
        }
        self.host.step_live_freecam();

        let before = capture_plan
            .as_ref()
            .and_then(|_| self.host.bridge.capture_fault_counters());
        let tick_ok = self.host.guarded_tick(self.tick);
        // Observe the engine after command execution, outside all IPC locks.
        let attempt = capture_plan
            .as_ref()
            .filter(|_| self.gate.get().is_confirmed())
            .map(|plan| {
                let mut sample = self.capture_scratch.observe(plan, self.tick, &self.host, tick_ok);
                sample.faults = before
                    .zip(self.host.bridge.capture_fault_counters())
                    .map(|(before, after)| backlot_bridge::pose_capture::ProbeInterval { before, after });
                sample
            });

        #[cfg(feature = "menu")]
        {
            self.host.sync_creator_overlay_timeline();
        }

        if self.tick.is_multiple_of(30) && !self.host.is_safe_mode_active() {
            let mut resync_tabs = false;
            if let Some(watcher) = &mut self.pack_watcher {
                if let Some(res) = self.host.poll_pack_watcher_quarantined(watcher, self.tick) {
                    resync_tabs = true;
                    match res {
                        Ok(gen) => {
                            self.host.push_toast_success(
                                "Packs Reloaded",
                                format!("Auto-reloaded packs (gen={gen})."),
                            );
                            if let Some(log) = &self.logger {
                                let _ = log.log(
                                    "INFO",
                                    "hot_reload",
                                    &format!("auto-reloaded packs (gen={gen})"),
                                );
                            }
                        }
                        Err(err) => {
                            self.host.push_toast_warning(
                                "Pack Reload Error",
                                err.message.clone(),
                            );
                            if let Some(log) = &self.logger {
                                let _ = log.log(
                                    "WARN",
                                    "hot_reload",
                                    &format!("pack hot-reload scan error: {}", err.message),
                                );
                            }
                        }
                    }
                }
            }
            if let Some(watcher) = &mut self.plugin_watcher {
                if watcher.poll_changed().is_some() {
                    let plugins_dir = watcher.root().to_path_buf();
                    match self.host.reload_lua_plugins_from_dir(&plugins_dir) {
                        Ok(rep) => {
                            resync_tabs = true;
                            self.host.push_toast_success(
                                "Lua Reloaded",
                                format!("Reloaded {} Lua plugin(s).", rep.reloaded_count),
                            );
                        }
                        Err(e) => {
                            self.host.push_toast_warning("Lua Reload Failed", e.to_string());
                        }
                    }
                }
            }
            if resync_tabs {
                #[cfg(feature = "menu")]
                self.host.sync_builtin_system_tabs();
            }
        }

        if !self.healthy_boot_marked && self.tick >= HEALTHY_BOOT_TICK_THRESHOLD {
            self.safe_mode_state.mark_boot_healthy(now_unix_ms());
            let _ = save_safe_mode_state_atomic(&self.safe_mode_path, &self.safe_mode_state);
            self.healthy_boot_marked = true;
        }

        let (vw, vh) = backlot_native::global_overlay_queue().viewport_size();
        let cam_proj = self.derive_camera_projection(vw, vh);
        let overlay = self
            .host
            .build_overlay_draw_list(self.tick, cam_proj.as_ref(), vw, vh);
        self.host.last_overlay_command_count = overlay.commands.len() as u64;
        let _ = backlot_native::global_overlay_queue().publish_draw_list(&overlay);

        // Snapshot #2 (post-tick, non-blocking): prepare all telemetry outside the lock and
        // execute ONE brief `try_lock()` to publish state and drain pending nudges/devtools/dumps
        // so the 60 Hz script fiber never stalls behind `StudioIpcServer` probes.
        if let Some(server) = &self.ipc {
            let summary = self.host.live_world_summary();
            let traces = self.host.bridge.recent_native_traces(128);
            let profiler = self.host.build_ipc_profiler_entries();
            let telemetry = self.host.build_ipc_telemetry_payload();
            let perf_summary = self.host.perf_summary();
            let recent_logs = self.host.build_ipc_recent_logs();
            let streaming_stats = self.host.streaming_snapshot();
            let active_scenes = self.host.runner.active_count();
            let loaded_packs = self.host.loaded_pack_count();
            let loaded_plugins = self.host.loaded_plugin_count();

            let live_capabilities = self.host.live_capabilities();
            let drained = if let Ok(mut guard) = server.state().try_lock() {
                if self.gate.get().is_confirmed() {
                    if let Some(window) = &mut guard.pose_capture {
                        if let (Some(plan), Some(sample)) = (&capture_plan, attempt) {
                            window.publish(
                                self.tick, plan, sample, &self.capture_scratch.boxes,
                                Some(&self.capture_scratch.bindings),
                            );
                        }
                        // Count missed snapshots only after arming. A new
                        // window between locks waits for its first snapshot.
                        window.missed_through(self.tick);
                    }
                }
                guard.live_capabilities = Some(live_capabilities);
                guard.status.tick = self.tick;
                guard.status.active_scenes = active_scenes;
                guard.status.loaded_packs = loaded_packs;
                guard.status.loaded_plugins = loaded_plugins;
                guard.snapshot = summary;
                guard.native_traces = traces;
                guard.profiler = profiler;
                guard.telemetry = telemetry;
                guard.perf_summary = perf_summary;
                if let Some((mapped, latest)) = recent_logs {
                    guard.recent_logs = mapped;
                    guard.latest_log_seq = latest;
                }
                guard.streaming_stats = streaming_stats;
                let nudges = std::mem::take(&mut guard.nudges);
                let devtools = DrainedIpcDevtools::take_from(&mut guard);
                let dumps = std::mem::take(&mut guard.dump_requests);
                Some((nudges, devtools, dumps))
            } else {
                if self.gate.get().is_confirmed() {
                    server.missed_capture(self.tick);
                }
                None
            };

            if let Some((pending_nudges, pending_devtools, pending_dumps)) = drained {
                let applied = self.host.apply_ipc_nudges_batch(pending_nudges);
                if applied > 0 {
                    self.applied_nudges_count =
                        self.applied_nudges_count.saturating_add(applied as u64);
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "INFO",
                            "ipc",
                            &format!("applied {applied} Studio alignment nudge(s)"),
                        );
                    }
                }
                let _ = self
                    .host
                    .apply_ipc_devtools_batch(pending_devtools, &self.paths);

                let completed_dumps = self
                    .host
                    .apply_ipc_dumps_batch(pending_dumps, &self.paths.logs_dir);
                for (kind, res) in completed_dumps {
                    match res {
                        Ok(path) => {
                            self.processed_dump_count = self.processed_dump_count.saturating_add(1);
                            if self.recent_dumps.len() >= 64 {
                                self.recent_dumps.remove(0);
                            }
                            self.recent_dumps.push((kind, path.clone()));
                            if let Some(log) = &self.logger {
                                let _ = log.log(
                                    "INFO",
                                    "ipc",
                                    &format!("wrote {kind:?} dump to {}", path.display()),
                                );
                            }
                        }
                        Err(err) => {
                            if let Some(log) = &self.logger {
                                let _ = log.log(
                                    "WARN",
                                    "ipc",
                                    &format!("failed to write {kind:?} dump: {err}"),
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use backlot_bridge::{
        default_biped_bones, hash_canonical_str, ActorStateFlags, AnimDictHash, AnimDictStatus,
        BridgeCapabilities, MockBridge, SkeletonMetrics, SurfaceHit, TransformPod, WitnessEvent,
    };
    use backlot_sdk::pack_opaque_handle;
    use backlot_stage::{
        parse_manifest_toml, ActorContextView, AlignmentNudge, NudgeKey, ScenePhase,
    };

    use super::*;

    const SAMPLE_PACK: &str = include_str!("../../../templates/sample-anim-pack/manifest.toml");
    const SAMPLE_OVERRIDE_PACK: &str =
        include_str!("../../../templates/sample-override-pack/manifest.toml");
    static OVERLAY_QUEUE_TEST_GUARD: Mutex<()> = Mutex::new(());
    /// Serializes tests that publish to, or read, the process-wide custom-mesh queue.
    static CUSTOM_MESH_QUEUE_TEST_GUARD: Mutex<()> = Mutex::new(());

    #[test]
    fn crash_ring_wraps_at_capacity_and_serializes_json() {
        let mut ring = CrashRingBuffer::new(3);
        let events = ["ev_1", "ev_2", "ev_3", "ev_4", "ev_5"];
        for (idx, &ev) in events.iter().enumerate() {
            ring.push((idx + 1) as u64, ev, "test");
        }
        assert_eq!(ring.len(), 3);
        let json = ring.to_json_pretty();
        assert!(json.contains("ev_5"));
        assert!(!json.contains("ev_1"));
    }

    #[test]
    fn runtime_host_isolates_panicking_plugin_and_keeps_ticking() {
        let mut host = RuntimeHost::new(MockBridge::default(), &[]);
        host.hooks.register(
            HookKind::OnTick1Hz,
            "bad_plugin",
            42,
            100,
            Box::new(|_, _| panic!("plugin boom")),
        );

        assert!(host.guarded_tick(1));
        assert!(host.guarded_tick(61));
        assert!(host.guarded_tick(121));
        // After 3 consecutive panics, `bad_plugin` is auto-disabled by the circuit breaker.
        assert!(host
            .hooks
            .is_plugin_disabled(HookKind::OnTick1Hz, "bad_plugin"));
        assert!(!host.crash_ring.is_empty());
    }

    #[test]
    fn off_thread_cast_worker_handles_witness_and_emergency_combat_abort() {
        let pack = parse_manifest_toml(SAMPLE_PACK).unwrap();
        let mut bridge = MockBridge::default();
        bridge.enable_trace_recording();
        let a = bridge.spawn_actor(101, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = bridge.spawn_actor(
            202,
            TransformPod {
                position: [0.0, 0.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let bystander = bridge.spawn_actor(
            303,
            TransformPod {
                position: [4.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut host = RuntimeHost::new(bridge, std::slice::from_ref(&pack));
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), a);
        roles.insert("target".into(), b);
        let scene_hash = hash_canonical_str("acme.grappling-core:cqc_wall_pin");
        let sid = host.start_scene(scene_hash, roles, None).unwrap();

        // Tick 1..3: stream dicts & enter Playing, plus queue a bystander witness alert.
        assert!(host.guarded_tick(1));
        host.flush_cast_worker();
        assert!(host.guarded_tick(2));
        host.bridge.push_witness_event(WitnessEvent {
            witness: bystander,
            subject: b,
            distance_m: 6.0,
            line_of_sight: true,
        });
        assert!(host.guarded_tick(61));
        host.flush_cast_worker();
        assert!(host.guarded_tick(62)); // Drains witness command emitted by worker
        assert_eq!(host.runner.active_count(), 1);

        let trace = host.bridge.trace_recorder().unwrap();
        assert!(trace.frames().iter().any(|f| {
            f.commands.iter().any(|sc| {
                matches!(
                    sc.command,
                    SceneCommand::TriggerNativeWitnessAlert { witness, subject, .. }
                        if witness == bystander && subject == b
                )
            })
        }));

        // Flip target into IN_COMBAT -> SceneRunner aborts synchronously AND worker also flags it cleanly.
        assert!(host.bridge.set_actor_flags(b, ActorStateFlags::IN_COMBAT));
        assert!(host.guarded_tick(120));
        host.flush_cast_worker();
        assert_eq!(host.runner.active_count(), 0);
        assert!(host.runner.scene_phase(sid).is_none());
        assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
    }

    #[test]
    fn plugin_deferred_abort_action_aborts_active_scene_and_fires_on_scene_end() {
        let pack = parse_manifest_toml(SAMPLE_PACK).unwrap();
        let mut bridge = MockBridge::default();
        let a = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = bridge.spawn_actor(
            2,
            TransformPod {
                position: [0.0, 0.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut host = RuntimeHost::new(bridge, &[pack]);
        let end_calls = Arc::new(Mutex::new(Vec::new()));
        let end_ref = Arc::clone(&end_calls);
        host.hooks.register(
            HookKind::OnSceneEnd,
            "end_observer",
            1,
            50,
            Box::new(move |ev, _| {
                end_ref.lock().unwrap().push(ev.scene_handle);
                Ok(HookResult::PassThrough)
            }),
        );
        host.hooks.register(
            HookKind::OnInputOverride,
            "abort_trigger",
            2,
            100,
            Box::new(|ev, ctx| {
                assert_eq!(ctx.queue_abort_scene(ev.scene_handle), SdkStatus::Ok);
                Ok(HookResult::Handled)
            }),
        );

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), a);
        roles.insert("target".into(), b);
        let sid = host
            .start_scene(
                hash_canonical_str("acme.grappling-core:cqc_wall_pin"),
                roles,
                None,
            )
            .unwrap();
        assert!(host.guarded_tick(1));
        assert_eq!(host.runner.active_count(), 1);
        assert_eq!(host.bridge.unclosed_appearance_snapshots(), 2);
        assert_eq!(host.bridge.ai_locked_count(), 2);

        let ev = HookEvent::new(
            HookKind::OnInputOverride,
            2,
            sid,
            pack_opaque_handle(a.raw, a.gen),
            0,
        );
        assert_eq!(host.dispatch_hook(&ev), Ok(HookResult::Handled));
        assert_eq!(host.runner.active_count(), 0);
        assert_eq!(*end_calls.lock().unwrap(), vec![sid]);
        assert!(host.guarded_tick(3));
        assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
        assert_eq!(host.bridge.ai_locked_count(), 0);
    }

    #[test]
    fn runtime_host_sidecar_and_nudge_persistence_roundtrip() {
        let mut bridge = MockBridge::default();
        bridge.spawn_actor(
            777,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = RuntimeHost::new(bridge, &[]);
        let meter_id = host.set_cast_custom_meter(
            777,
            "needs:composure",
            CustomMeterState {
                value: 0.72,
                decay_per_sec: 0.0,
                min: 0.0,
                max: 1.0,
            },
        );
        assert!(host.guarded_tick(1));
        host.flush_cast_worker();

        let key = NudgeKey {
            scene_hash: 0x1111,
            skel_a: 0x2222,
            skel_b: 0x3333,
        };
        host.nudges.set(
            key,
            AlignmentNudge {
                dx_m: 0.03,
                dy_m: -0.05,
                dz_m: 0.01,
                yaw_rad: 0.0,
            },
        );

        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let sidecar_path = dir.join(format!("backlot_asi_cast_{pid}.simstate"));
        let nudge_path = dir.join(format!("backlot_asi_nudges_{pid}.json"));
        let _ = std::fs::remove_file(&sidecar_path);
        let _ = std::fs::remove_file(&nudge_path);

        let saved = host.save_cast_sidecar(&sidecar_path, 0xCAFE).unwrap();
        assert_eq!(saved.payload.profiles.len(), 1);
        host.save_nudges(&nudge_path).unwrap();

        let mut host2 = RuntimeHost::new(MockBridge::default(), &[]);
        host2.load_cast_sidecar(&sidecar_path).unwrap();
        host2.load_nudges(&nudge_path).unwrap();
        assert!((host2.nudges.get(key).dy_m + 0.05).abs() < 1e-5);

        let mut b2 = MockBridge::default();
        let p2 = b2.spawn_actor(
            777,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        host2.bridge = b2;
        assert!(host2.guarded_tick(1));
        host2.flush_cast_worker();
        assert!(host2.guarded_tick(2));
        assert!((host2.cached_cast_view.custom_meter(p2, meter_id).unwrap() - 0.72).abs() < 1e-5);

        let _ = std::fs::remove_file(&sidecar_path);
        let _ = std::fs::remove_file(dir.join(format!("backlot_asi_cast_{pid}.simstate.bak")));
        let _ = std::fs::remove_file(&nudge_path);
    }

    #[test]
    fn asi_lifecycle_controller_state_transitions() {
        let unsafe_ctrl = AsiLifecycleController::new();
        assert_eq!(unsafe_ctrl.state(), AsiLifecycleState::Dormant);
        assert!(!unsafe_ctrl.is_shutdown_requested());
        assert_eq!(
            unsafe_ctrl.request_attach_with_safety(false),
            AsiLifecycleState::Dormant
        );
        assert!(!unsafe_ctrl.mark_running());
        assert_eq!(unsafe_ctrl.state(), AsiLifecycleState::Dormant);

        let ctrl = AsiLifecycleController::new();
        assert_eq!(ctrl.state(), AsiLifecycleState::Dormant);
        assert_eq!(
            ctrl.request_attach_with_safety(true),
            AsiLifecycleState::Starting
        );
        assert!(ctrl.mark_running());
        assert_eq!(ctrl.state(), AsiLifecycleState::Running);

        ctrl.request_detach();
        assert!(ctrl.is_shutdown_requested());
        assert_eq!(ctrl.state(), AsiLifecycleState::ShuttingDown);

        ctrl.mark_stopped();
        assert_eq!(ctrl.state(), AsiLifecycleState::Stopped);
        assert!(!ctrl.mark_running());
    }

    #[test]
    fn runtime_host_flushes_crash_ring_atomically_to_json() {
        #[derive(serde::Deserialize)]
        struct DecodedBreadcrumb {
            tick: TickId,
            event: String,
            source: String,
        }

        let mut host = RuntimeHost::new(MockBridge::default(), &[]);
        assert!(host.guarded_tick(10));
        host.crash_ring.push(11, "custom_marker", "unit_test");

        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let file_name = format!("backlot_asi_crash_ring_{pid}.json");
        let path = dir.join(&file_name);
        let _ = std::fs::remove_file(&path);

        host.flush_crash_ring_to_file(&path).unwrap();
        assert!(path.exists());
        let tmp_prefix = format!("{file_name}.{pid}.");
        let leftover_tmp = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with(&tmp_prefix) && n.ends_with(".tmp"))
            });
        assert!(!leftover_tmp, "temporary sibling file should not remain");

        let raw = std::fs::read_to_string(&path).unwrap();
        let decoded: Vec<DecodedBreadcrumb> = serde_json::from_str(&raw).unwrap();
        assert!(decoded
            .iter()
            .any(|b| b.tick == 10 && b.event == "tick_start" && b.source == "backlot-asi"));
        assert!(decoded
            .iter()
            .any(|b| b.tick == 11 && b.event == "custom_marker" && b.source == "unit_test"));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn runtime_host_with_rage9_bridge_runs_scene_camera_override_and_save_teardown() {
        let base_pack = parse_manifest_toml(SAMPLE_PACK).unwrap();
        let override_pack = parse_manifest_toml(SAMPLE_OVERRIDE_PACK).unwrap();
        let mut host =
            RuntimeHost::new(backlot_native::Rage9Bridge::default(), &[base_pack, override_pack]);

        let initiator = host.bridge.ops_mut().spawn_actor(
            101,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let target = host.bridge.ops_mut().spawn_actor(
            202,
            TransformPod {
                position: [0.0, 0.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        host.bridge.bind_current_thread_as_script_fiber();

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), initiator);
        roles.insert("target".into(), target);
        let sid = host
            .start_scene(
                hash_canonical_str("acme.grappling-core:cqc_wall_pin"),
                roles,
                None,
            )
            .unwrap();

        let mut playing_tick = 0;
        for tick in 1..=10 {
            assert!(host.guarded_tick(tick));
            if matches!(host.runner.scene_phase(sid), Some(ScenePhase::Playing)) {
                playing_tick = tick;
                break;
            }
        }
        assert!(playing_tick > 0);
        assert!(host.guarded_tick(playing_tick + 1));
        assert!(matches!(host.runner.scene_phase(sid), Some(ScenePhase::Playing)));
        assert_eq!(host.bridge.active_outfit_count(), 2);
        assert_eq!(host.bridge.active_camera_count(), 1);
        assert_eq!(host.bridge.fiber_violations(), 0);

        assert_eq!(host.prepare_for_save_or_load(20), 1);
        assert_eq!(host.runner.active_count(), 0);
        assert_eq!(host.bridge.active_outfit_count(), 0);
        assert_eq!(host.bridge.active_camera_count(), 0);

        let new_gen = host.swap_packs(&[], 21);
        assert_eq!(new_gen, 2);
        assert_eq!(host.manifests.ledger.active_dict_count(), 0);
    }

    #[test]
    fn guarded_tick_auto_flushes_crash_ring_on_bridge_panic() {
        #[derive(Debug, Default)]
        struct PanickingBridge;

        impl GameBridge for PanickingBridge {
            fn capabilities(&self) -> BridgeCapabilities {
                BridgeCapabilities {
                    supports_additive_bone_masks: false,
                    supports_two_bone_ik: false,
                    supports_continuous_euphoria: false,
                    supports_scaleform_hud: false,
                    live: backlot_bridge::CapabilitySet::EMPTY,
                }
            }

            fn capture_snapshot(&mut self, _tick: TickId, _out: &mut WorldSnapshot) {
                panic!("simulated bridge panic");
            }

            fn execute_commands(&mut self, _tick: TickId, _cmds: &[StampedCommand]) -> u32 {
                0
            }

            fn anim_dict_status(&self, _dict: AnimDictHash) -> AnimDictStatus {
                AnimDictStatus::Unloaded
            }

            fn raycast_surface(
                &self,
                _origin: [f32; 3],
                _dir: [f32; 3],
                _max_dist: f32,
                _ignore: &[EntityHandle],
            ) -> Option<SurfaceHit> {
                None
            }
        }

        #[derive(serde::Deserialize)]
        struct DecodedBreadcrumb {
            tick: TickId,
            event: String,
            source: String,
        }

        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let crash_path = dir.join(format!("backlot_asi_auto_flush_panic_{pid}.json"));
        let _ = std::fs::remove_file(&crash_path);

        let mut host = RuntimeHost::new(PanickingBridge, &[]);
        host.set_crash_log_path(&crash_path);
        assert!(!host.guarded_tick(99));
        assert!(crash_path.exists());

        let raw = std::fs::read_to_string(&crash_path).unwrap();
        let decoded: Vec<DecodedBreadcrumb> = serde_json::from_str(&raw).unwrap();
        assert!(decoded
            .iter()
            .any(|b| b.tick == 99 && b.event == "panic_caught" && b.source == "backlot-asi"));

        let _ = std::fs::remove_file(&crash_path);
    }

    #[test]
    fn recover_after_load_tears_down_active_scene_and_restores_cast_and_nudges() {
        let mut b1 = MockBridge::default();
        b1.spawn_actor(
            888,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut host1 = RuntimeHost::new(b1, &[]);
        let meter_id = host1.set_cast_custom_meter(
            888,
            "needs:focus",
            CustomMeterState {
                value: 0.64,
                decay_per_sec: 0.0,
                min: 0.0,
                max: 1.0,
            },
        );
        assert!(host1.guarded_tick(1));
        host1.flush_cast_worker();

        let key = NudgeKey {
            scene_hash: 0xABCD,
            skel_a: 0x1234,
            skel_b: 0x5678,
        };
        host1.nudges.set(
            key,
            AlignmentNudge {
                dx_m: 0.02,
                dy_m: -0.04,
                dz_m: 0.01,
                yaw_rad: 0.1,
            },
        );

        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let sidecar_path = dir.join(format!("backlot_asi_recover_cast_{pid}.simstate"));
        let nudge_path = dir.join(format!("backlot_asi_recover_nudges_{pid}.json"));
        let _ = std::fs::remove_file(&sidecar_path);
        let _ = std::fs::remove_file(&nudge_path);

        host1.save_cast_sidecar(&sidecar_path, 0xBEEF).unwrap();
        host1.save_nudges(&nudge_path).unwrap();

        let pack = parse_manifest_toml(SAMPLE_PACK).unwrap();
        let mut b2 = MockBridge::default();
        let initiator = b2.spawn_actor(
            888,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let target = b2.spawn_actor(
            999,
            TransformPod {
                position: [0.0, 0.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut host2 = RuntimeHost::new(b2, &[pack]);
        let end_calls = Arc::new(Mutex::new(Vec::new()));
        let end_ref = Arc::clone(&end_calls);
        host2.hooks.register(
            HookKind::OnSceneEnd,
            "recover_end_observer",
            1,
            100,
            Box::new(move |ev, _| {
                end_ref.lock().unwrap().push(ev.scene_handle);
                Ok(HookResult::PassThrough)
            }),
        );

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), initiator);
        roles.insert("target".into(), target);
        let sid = host2
            .start_scene(
                hash_canonical_str("acme.grappling-core:cqc_wall_pin"),
                roles,
                None,
            )
            .unwrap();

        for tick in 1..=10 {
            assert!(host2.guarded_tick(tick));
            if matches!(host2.runner.scene_phase(sid), Some(ScenePhase::Playing)) {
                break;
            }
        }
        assert!(matches!(host2.runner.scene_phase(sid), Some(ScenePhase::Playing)));
        assert_eq!(host2.runner.active_count(), 1);
        assert_eq!(host2.bridge.unclosed_appearance_snapshots(), 2);

        let env = host2
            .recover_after_load(30, &sidecar_path, Some(&nudge_path))
            .unwrap();
        assert_eq!(env.save_slot_hash, 0xBEEF);
        assert_eq!(host2.runner.active_count(), 0);
        assert_eq!(host2.bridge.unclosed_appearance_snapshots(), 0);
        assert_eq!(*end_calls.lock().unwrap(), vec![sid]);
        assert!((host2.nudges.get(key).dy_m + 0.04).abs() < 1e-5);

        assert!(host2.guarded_tick(31));
        host2.flush_cast_worker();
        assert!(host2.guarded_tick(32));
        assert!((host2.cached_cast_view.custom_meter(initiator, meter_id).unwrap() - 0.64).abs() < 1e-5);

        let _ = std::fs::remove_file(&sidecar_path);
        let _ = std::fs::remove_file(dir.join(format!("backlot_asi_recover_cast_{pid}.simstate.bak")));
        let _ = std::fs::remove_file(&nudge_path);
    }

    const TEST_MOUNT: &str = r#"
[[vfs_mounts]]
virtual_path = "common:/control.bin"
source_path = "control.bin"
"#;

    #[test]
    fn runtime_host_poll_pack_watcher_hot_reloads_and_isolates_invalid_edits() {
        struct TempDirGuard(std::path::PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let unique = format!(
            "backlot_asi_watcher_test_{}_{}",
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
        let source = root.join("base_pack/control.bin");
        std::fs::write(&source, b"first").unwrap();
        let mounted = format!("{SAMPLE_PACK}\n{TEST_MOUNT}");
        std::fs::write(&base_manifest, &mounted).unwrap();

        let mut host = RuntimeHost::<backlot_native::Rage9Bridge<backlot_native::StubNativeOps>>::new(
            backlot_native::Rage9Bridge::default(),
            &[],
        );
        host.bridge.bind_current_thread_as_script_fiber();

        let mut watcher = backlot_stage::PackDirWatcher::new(&root);

        let gen1 = host
            .poll_pack_watcher(&mut watcher, 1)
            .expect("initial poll should yield Result")
            .expect("base pack should load cleanly");
        assert_eq!(host.manifests.current().generation, gen1);
        assert!(host.manifests.current().overrides.is_empty());

        assert!(host.poll_pack_watcher(&mut watcher, 2).is_none());

        let previous = Arc::clone(&host.vfs_snapshot);
        std::fs::remove_file(&source).unwrap();
        std::fs::write(&base_manifest, format!("{mounted}\n# trigger reload")).unwrap();
        let issues = host.poll_pack_watcher(&mut watcher, 2).unwrap().unwrap_err();
        assert_eq!(issues[0].code, "vfs_preload");
        assert_eq!(host.manifests.current().generation, gen1);
        assert!(Arc::ptr_eq(&previous, &host.vfs_snapshot));
        assert_eq!(previous.read_virtual("common:/control.bin").unwrap(), Some(b"first".to_vec()));
        assert!(host.fi_device.has_override_or_patch("common:/control.bin"));
        std::fs::write(&source, b"next").unwrap();

        std::fs::create_dir_all(root.join("override_pack")).unwrap();
        let override_manifest = root.join("override_pack").join("manifest.toml");
        std::fs::write(&override_manifest, SAMPLE_OVERRIDE_PACK).unwrap();

        let gen2 = host
            .poll_pack_watcher(&mut watcher, 3)
            .expect("added override pack should trigger reload")
            .expect("valid override pack should hot-reload cleanly");
        assert_eq!(gen2, gen1 + 1);
        assert_eq!(host.manifests.current().generation, gen2);
        assert!(!host.manifests.current().overrides.is_empty());

        std::fs::write(&override_manifest, "not = [valid toml").unwrap();
        let issues = host
            .poll_pack_watcher(&mut watcher, 4)
            .expect("invalid edit should trigger reload attempt")
            .expect_err("invalid TOML should return PackLoadIssue errors");
        assert!(issues.iter().any(|i| i.code == "E0225"));
        assert_eq!(host.manifests.current().generation, gen2);

        let initiator = host.bridge.ops_mut().spawn_actor(
            401,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let target = host.bridge.ops_mut().spawn_actor(
            402,
            TransformPod {
                position: [0.0, 0.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), initiator);
        roles.insert("target".into(), target);
        let sid = host
            .start_scene(
                hash_canonical_str("acme.grappling-core:cqc_wall_pin"),
                roles,
                None,
            )
            .expect("live generation should still start scenes after rejected reload");
        for tick in 5..=14 {
            assert!(host.guarded_tick(tick));
            if matches!(host.runner.scene_phase(sid), Some(ScenePhase::Playing)) {
                break;
            }
        }
        assert!(matches!(host.runner.scene_phase(sid), Some(ScenePhase::Playing)));
        assert_eq!(host.bridge.fiber_violations(), 0);
        assert_eq!(host.prepare_for_save_or_load(15), 1);
    }

    #[test]
    fn runtime_host_load_plugins_from_dir_wires_hooks_and_ui_registry() {
        struct TempDirGuard(std::path::PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let unique = format!(
            "backlot_asi_plugin_dir_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&root).unwrap();
        let _guard = TempDirGuard(root.clone());

        std::fs::write(
            root.join("sample_input.lua"),
            r#"
            host.register_prompt("test.prompt.greet", "acme.grappling-core:cqc_wall_pin", "Test Prompt", "E", 25)
            function on_input_override(ev)
                host.verify_view_epoch(ev.tick)
                return "handled"
            end
            "#,
        )
        .unwrap();

        let mut host = RuntimeHost::new(MockBridge::default(), &[]);
        let set = host.load_plugins_from_dir(&root).unwrap();
        assert_eq!(set.loaded.len(), 1);
        assert!(set.failures.is_empty());

        let prompts = host.ui_registry.prompts();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].label, "Test Prompt");
        assert_eq!(prompts[0].input_hint, "E");
        assert_eq!(prompts[0].priority, 25);

        let ev = HookEvent::new(
            HookKind::OnInputOverride,
            7,
            1,
            pack_opaque_handle(1, 1),
            0,
        );
        assert_eq!(host.dispatch_hook(&ev), Ok(HookResult::Handled));
        assert!(host.crash_ring.to_json_pretty().contains("plugins_loaded"));
    }

    #[test]
    fn guarded_tick_panic_preserves_pending_init_cmds() {
        #[derive(Debug, Default)]
        struct PanickingCaptureBridge;

        impl GameBridge for PanickingCaptureBridge {
            fn capabilities(&self) -> BridgeCapabilities {
                BridgeCapabilities {
                    supports_additive_bone_masks: false,
                    supports_two_bone_ik: false,
                    supports_continuous_euphoria: false,
                    supports_scaleform_hud: false,
                    live: backlot_bridge::CapabilitySet::EMPTY,
                }
            }

            fn capture_snapshot(&mut self, _tick: TickId, _out: &mut WorldSnapshot) {
                panic!("simulated capture_snapshot panic");
            }

            fn execute_commands(&mut self, _tick: TickId, _cmds: &[StampedCommand]) -> u32 {
                0
            }

            fn anim_dict_status(&self, _dict: AnimDictHash) -> AnimDictStatus {
                AnimDictStatus::Unloaded
            }

            fn raycast_surface(
                &self,
                _origin: [f32; 3],
                _dir: [f32; 3],
                _max_dist: f32,
                _ignore: &[EntityHandle],
            ) -> Option<SurfaceHit> {
                None
            }
        }

        let pack = parse_manifest_toml(SAMPLE_PACK).unwrap();
        let mut host = RuntimeHost::new(PanickingCaptureBridge, &[pack]);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), EntityHandle::new(1, 1));
        roles.insert("target".into(), EntityHandle::new(2, 1));
        let sid = host
            .start_scene(
                hash_canonical_str("acme.grappling-core:cqc_wall_pin"),
                roles,
                None,
            )
            .unwrap();
        assert_eq!(host.runner.active_count(), 1);
        let pending_before = host.pending_init_cmds.len();
        assert!(
            pending_before > 0,
            "start_scene should queue init commands into pending_init_cmds"
        );

        assert!(!host.guarded_tick(1));
        assert_eq!(
            host.pending_init_cmds.len(),
            pending_before,
            "panicking tick must preserve pending_init_cmds intact"
        );
        assert!(host.runner.scene_phase(sid).is_some());
    }

    #[test]
    fn runtime_host_drains_dynamic_lua_on_tick_1hz_ui_updates() {
        struct TempDirGuard(std::path::PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let unique = format!(
            "backlot_asi_lua_ui_drain_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&root).unwrap();
        let _guard = TempDirGuard(root.clone());

        std::fs::write(
            root.join("dynamic_meter.lua"),
            r#"
            host.set_hud_meter("meter.energy", "needs:energy", "Energy", 0.25, true)
            function on_tick_1hz(ev)
                host.set_hud_meter("meter.energy", "needs:energy", "Energy", 0.80, true)
                return "pass_through"
            end
            "#,
        )
        .unwrap();

        let mut host = RuntimeHost::new(MockBridge::default(), &[]);
        {
            let set = host.load_plugins_from_dir(&root).unwrap();
            assert_eq!(set.loaded.len(), 1);
            assert!(set.failures.is_empty());
        }

        let initial_meters = host.ui_registry.hud_meters();
        assert_eq!(initial_meters.len(), 1);
        assert!((initial_meters[0].value_norm - 0.25).abs() < 1e-5);

        // Tick 1 triggers the 1Hz hook and automatically drains dynamic Lua UI updates.
        assert!(host.guarded_tick(1));
        let updated_meters = host.ui_registry.hud_meters();
        assert_eq!(updated_meters.len(), 1);
        assert!((updated_meters[0].value_norm - 0.80).abs() < 1e-5);
    }

    #[test]
    fn recover_after_load_falls_back_to_bak_and_clears_stale_cast_outputs() {
        let mut b1 = MockBridge::default();
        b1.spawn_actor(
            707,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut host1 = RuntimeHost::new(b1, &[]);
        let meter_id = host1.set_cast_custom_meter(
            707,
            "needs:stamina_reserve",
            CustomMeterState {
                value: 0.55,
                decay_per_sec: 0.0,
                min: 0.0,
                max: 1.0,
            },
        );
        assert!(host1.guarded_tick(1));
        host1.flush_cast_worker();

        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let sidecar_path = dir.join(format!("backlot_asi_bak_recover_{pid}.simstate"));
        let bak_path = dir.join(format!("backlot_asi_bak_recover_{pid}.simstate.bak"));
        let _ = std::fs::remove_file(&sidecar_path);
        let _ = std::fs::remove_file(&bak_path);

        // First save writes primary with 0x1111; second save rotates 0x1111 into `.bak`.
        host1.save_cast_sidecar(&sidecar_path, 0x1111).unwrap();
        host1.set_cast_custom_meter(
            707,
            "needs:stamina_reserve",
            CustomMeterState {
                value: 0.90,
                decay_per_sec: 0.0,
                min: 0.0,
                max: 1.0,
            },
        );
        host1.save_cast_sidecar(&sidecar_path, 0x2222).unwrap();
        assert!(bak_path.exists());

        // Corrupt the primary sidecar so recovery must fall back to `.bak`.
        std::fs::write(&sidecar_path, b"corrupted-primary-sidecar").unwrap();

        let pack = parse_manifest_toml(SAMPLE_PACK).unwrap();
        let mut b2 = MockBridge::default();
        let initiator = b2.spawn_actor(
            707,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let target = b2.spawn_actor(
            808,
            TransformPod {
                position: [0.0, 0.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let bystander = b2.spawn_actor(
            909,
            TransformPod {
                position: [4.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut host2 = RuntimeHost::new(b2, &[pack]);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), initiator);
        roles.insert("target".into(), target);
        let sid = host2
            .start_scene(
                hash_canonical_str("acme.grappling-core:cqc_wall_pin"),
                roles,
                None,
            )
            .unwrap();
        assert!(host2.guarded_tick(1));
        host2.flush_cast_worker();
        assert!(host2.guarded_tick(2));

        // Queue a witness event and run a 1Hz worker sweep WITHOUT running the next main tick,
        // leaving a real `TriggerNativeWitnessAlert` queued in `cast_cmd_consumer`.
        host2.bridge.push_witness_event(WitnessEvent {
            witness: bystander,
            subject: target,
            distance_m: 5.0,
            line_of_sight: true,
        });
        assert!(host2.guarded_tick(61));
        host2.flush_cast_worker();

        // Also inject a stale emergency-abort proposal into `worker_shared.proposals`.
        host2
            .worker_shared
            .proposals
            .lock()
            .unwrap()
            .push(SimProposal::EmergencyAbortActor {
                actor: initiator,
                reason: "combat_or_ragdoll".into(),
            });

        // Recover after load: must fall back to `.bak` (0x1111) and discard stale outputs.
        let env = host2.recover_after_load(70, &sidecar_path, None).unwrap();
        assert_eq!(env.save_slot_hash, 0x1111);
        assert_eq!(host2.runner.active_count(), 0);
        assert!(host2.runner.scene_phase(sid).is_none());
        assert!(host2.worker_shared.proposals.lock().unwrap().is_empty());

        // Enable trace recording AFTER recovery and tick; no pre-load witness alert may leak.
        host2.bridge.enable_trace_recording();
        assert!(host2.guarded_tick(71));
        host2.flush_cast_worker();
        assert!(host2.guarded_tick(72));
        let trace = host2.bridge.trace_recorder().unwrap();
        assert!(
            !trace.frames().iter().any(|f| {
                f.commands
                    .iter()
                    .any(|sc| matches!(sc.command, SceneCommand::TriggerNativeWitnessAlert { .. }))
            }),
            "pre-load witness commands must not leak past recover_after_load"
        );
        assert!(
            (host2
                .cached_cast_view
                .custom_meter(initiator, meter_id)
                .unwrap()
                - 0.55)
                .abs()
                < 1e-5
        );

        let _ = std::fs::remove_file(&sidecar_path);
        let _ = std::fs::remove_file(&bak_path);
    }

    #[test]
    fn runtime_host_loads_quarantined_packs_user_overrides_and_plugins_from_paths() {
        let base = std::env::temp_dir().join(format!(
            "backlot_asi_paths_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let game_root = base.join("game");
        let data_root = base.join("data");
        let paths = BacklotPaths::resolve(&game_root, Some(data_root));
        paths.ensure_dirs().unwrap();

        // Healthy pack + broken pack in packs_dir.
        let good_pack = paths.packs_dir.join("good");
        let bad_pack = paths.packs_dir.join("broken");
        std::fs::create_dir_all(&good_pack).unwrap();
        std::fs::create_dir_all(&bad_pack).unwrap();
        std::fs::write(good_pack.join("manifest.toml"), SAMPLE_PACK).unwrap();
        std::fs::write(bad_pack.join("manifest.toml"), "not valid toml [[[").unwrap();

        // User overrides disabling nothing but setting plugin config.
        let mut overrides = UserOverrides::default();
        overrides
            .plugin_config
            .entry("menu_probe".to_string())
            .or_default()
            .insert("greeting".to_string(), "hi".to_string());
        backlot_stage::save_user_overrides_atomic(&paths.user_overrides_path(), &overrides)
            .unwrap();

        // Lua plugin registering a menu tab.
        let plugin_dir = paths.plugins_dir.join("menu_probe");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.toml"),
            r#"
id = "menu_probe"
name = "Menu Probe"
version = "0.1.0"
entry = "plugin.lua"
"#,
        )
        .unwrap();
        std::fs::write(
            plugin_dir.join("plugin.lua"),
            r#"
            assert(host.get_config("greeting") == "hi")
            host.register_menu_tab("probe.tab", "Probe Tab", 10)
            host.register_menu_toggle("probe.tab", "probe.toggle", "Enable", true, 5)
            "#,
        )
        .unwrap();

        let mut host = RuntimeHost::new(MockBridge::default(), &[]);
        host.load_from_paths(&paths, 1).unwrap();

        assert_eq!(host.quarantined_packs.len(), 1);
        assert_eq!(host.manifests.current().scenes.len(), 2);

        #[cfg(feature = "menu")]
        {
            assert_eq!(host.menu_host.tab_count(), 1);
            assert_eq!(host.menu_host.item_count(), 1);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn runtime_host_loads_and_applies_bclip_pose_overrides() {
        use backlot_bridge::{SkeletonMetrics, TransformPod};
        use backlot_stage::{parse_manifest_toml, Bclip, BclipFlags, BclipHeader, BclipTrack};

        let toml = r#"
schema_version = 1

[pack]
id = "asi.bclip-test"
name = "ASI Bclip Test"
version = "0.1.0"

[assets]
clips_dir = "clips"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "wave"
display_name = "Wave"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 1.0
[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "dict_wave"
anim_clip = "clip_wave"
bone_mask = "full"
bclip_path = "clips/n1_initiator.bclip"
"#;
        let pack = parse_manifest_toml(toml).unwrap();
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let actor = bridge.spawn_actor(
            1,
            TransformPod {
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut host = RuntimeHost::new(bridge, &[pack]);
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
                clip_id_hash: 0x1234,
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.1, 0.0, 0.0]]),
                rotations: Some(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]]),
            }],
            root_motion: None,
            markers: vec![],
        };
        host.bclip_library_mut()
            .insert("clips/n1_initiator.bclip", Arc::new(bclip));

        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor);
        host.start_scene(hash_canonical_str("asi.bclip-test:wave"), roles, None)
            .unwrap();

        for t in 1..=5 {
            assert!(host.guarded_tick(t));
        }
        assert!(
            host.bridge.pose_override_apply_count() > 0,
            "RuntimeHost must forward .bclip pose overrides to bridge"
        );
    }

    #[test]
    fn crash_diagnostics_logger_and_studio_ipc_loopback_work_offline() {
        use backlot_bridge::{DumpKind, StudioIpcRequest, StudioIpcResponse};

        let dir = std::env::temp_dir().join(format!(
            "backlot_asi_diag_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let logger = StructuredFileLogger::new(&dir, 4096).unwrap();
        logger.log("INFO", "backlot::boot", "runtime initialized").unwrap();
        let log_txt = std::fs::read_to_string(logger.path()).unwrap();
        assert!(log_txt.contains("runtime initialized"));

        let report = build_crash_report(0xC000_0005, 0x7FF7_1234, "test access violation", &[], None);
        let crash_path = write_crash_report_atomic(&dir, &report).unwrap();
        assert!(crash_path.exists());

        let mut scratch = [0u8; 8];
        assert!(!try_read_bytes(0, &mut scratch));

        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        {
            let mut st = state.lock().unwrap();
            st.status.attached = true;
            st.status.tick = 42;
            st.status.active_scenes = 1;
        }

        let ping_req = serde_json::to_string(&StudioIpcRequest::Ping).unwrap();
        let pong_line = dispatch_ipc_line(&ping_req, &state);
        let pong: StudioIpcResponse = backlot_bridge::decode_ipc_line(&pong_line).unwrap();
        assert_eq!(pong, StudioIpcResponse::Pong { version: 1 });

        let st_req = serde_json::to_string(&StudioIpcRequest::GetStatus).unwrap();
        let st_line = dispatch_ipc_line(&st_req, &state);
        let st_resp: StudioIpcResponse = backlot_bridge::decode_ipc_line(&st_line).unwrap();
        assert!(matches!(
            st_resp,
            StudioIpcResponse::Status(s) if s.attached && s.tick == 42
        ));

        let dump_req = serde_json::to_string(&StudioIpcRequest::TriggerDump {
            kind: DumpKind::Skeleton,
        })
        .unwrap();
        let dump_line = dispatch_ipc_line(&dump_req, &state);
        let dump_resp: StudioIpcResponse = backlot_bridge::decode_ipc_line(&dump_line).unwrap();
        assert!(matches!(
            dump_resp,
            StudioIpcResponse::DumpQueued { dump: DumpKind::Skeleton, .. }
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flagship_living_world_showcase_loads_runs_and_cleans_up_via_public_sdk() {
        let showcase_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/living-world");
        let packs_dir = showcase_root.join("packs");
        let plugins_dir = showcase_root.join("plugins");

        let mut bridge = MockBridge::default();
        bridge.set_streaming_delay_ticks(0);
        let player = bridge.spawn_actor(
            101,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let npc = bridge.spawn_actor(
            202,
            TransformPod {
                position: [0.0, 0.8, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_5ft0(),
            false,
        );

        let quarantined = load_packs_quarantined(&packs_dir).unwrap();
        assert!(
            quarantined.quarantined.is_empty(),
            "showcase packs should have 0 quarantined packs: {:?}",
            quarantined.quarantined
        );
        assert_eq!(quarantined.loaded.packs.len(), 1);

        let mut host = RuntimeHost::new(bridge, &quarantined.loaded.packs);
        let plugin_set = host.load_plugins_from_dir(&plugins_dir).unwrap();
        assert!(
            plugin_set.failures.is_empty(),
            "showcase plugins should have 0 failures: {:?}",
            plugin_set.failures
        );
        assert_eq!(plugin_set.loaded.len(), 1);
        assert!(!host.ui_registry.prompts().is_empty());
        assert_eq!(host.ui_registry.radial_entries().len(), 2);
        assert!(!host.ui_registry.hud_meters().is_empty());

        #[cfg(feature = "menu")]
        {
            assert!(!host.menu_host.tabs().is_empty());
            assert!(host.menu_host.items_for_tab(hash_canonical_str("lw.tab")).len() >= 3);
        }

        // Start a showcase scene and run to completion, verifying zero leaks.
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), player);
        roles.insert("target".to_string(), npc);
        let sid = host
            .start_scene(
                hash_canonical_str("backlot.living-world:street_greeting_favor"),
                roles,
                None,
            )
            .unwrap();
        for t in 1..=140 {
            assert!(host.guarded_tick(t));
        }
        assert!(host.runner.scene_phase(sid).is_none());
        host.swap_packs(&[], 140);
        assert!(host.guarded_tick(141));
        assert_eq!(host.bridge.loaded_dict_count(), 0);
        assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
        assert_eq!(host.bridge.active_prop_count(), 0);
        assert_eq!(host.bridge.active_camera_count(), 0);
    }

    #[test]
    fn stage10a_framework_and_addon_lua_mods_run_end_to_end() {
        use backlot_stage::{Bclip, BclipFlags, BclipHeader, BclipTrack};

        let tmp = std::env::temp_dir().join(format!(
            "backlot_stage10a_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let paths = BacklotPaths::resolve(&tmp, Some(tmp.clone()));
        paths.ensure_dirs().unwrap();

        let pack_dir = paths.packs_dir.join("defeat_pack");
        let clips_dir = pack_dir.join("clips");
        std::fs::create_dir_all(&clips_dir).unwrap();
        std::fs::write(
            pack_dir.join("manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "community.defeat-pack"
name = "Community Defeat Pack"
version = "1.0.0"

[assets]
clips_dir = "clips"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "downed_capture"
display_name = "Downed Capture"
entry_node = "hold"
tags = ["defeat", "grapple"]
allow_combat_or_downed = true
allowed_anchors = ["open_ground"]

[scenes.trigger]
mode = "l2_prompt"
prompt_label = "Capture Target"
input_hint = "E"

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "clips/entry.bclip"
  [[scenes.nodes.clips]]
  role = "target"
  bone_mask = "full"
  bclip_path = "clips/entry.bclip"

[[scenes.nodes]]
id = "branch_alt"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "clips/entry.bclip"

[[scenes.nodes]]
id = "jumped_end"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "clips/entry.bclip"

[[scenes.edges]]
from = "hold"
to = "branch_alt"
trigger = "on_input"
input_action = "next_stage"
"#,
        )
        .unwrap();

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
                clip_id_hash: 0xABCD,
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: Some(vec![[0.0; 3], [0.1, 0.0, 0.0]]),
                rotations: Some(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]]),
            }],
            root_motion: None,
            markers: vec![],
        };
        std::fs::write(clips_dir.join("entry.bclip"), bclip.to_bytes()).unwrap();

        // Framework Lua plugin (like OStim/SexLab/Acheron) + Addon Lua plugin listening to custom events.
        let fw_dir = paths.plugins_dir.join("01_framework");
        let addon_dir = paths.plugins_dir.join("02_addon");
        std::fs::create_dir_all(&fw_dir).unwrap();
        std::fs::create_dir_all(&addon_dir).unwrap();
        std::fs::write(
            fw_dir.join("plugin.toml"),
            r#"
id = "community.framework"
name = "Framework"
version = "0.4.0"
entry = "plugin.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            fw_dir.join("plugin.lua"),
            r#"
local triggered = false
local active_sid = 0

function on_tick_1hz(ev)
    if triggered then
        return "pass_through"
    end
    local player = host.get_player()
    if not player then return "pass_through" end
    local p_snap = host.query_actor(player)
    local nearby = host.find_nearby_actors(p_snap.pos.x, p_snap.pos.y, p_snap.pos.z, 10.0)
    local scenes = host.query_scenes({ tags = { "defeat" }, min_roles = 2 })
    if #nearby >= 2 and #scenes >= 1 then
        local target = nearby[2].actor_handle
        host.set_custom_meter(target, "arousal", 0.77, 0.0, 0.0, 1.0)
        host.add_status_tag(target, "defeated", 60.0)
        host.set_save_data("framework_state", "active_ok")
        host.queue_trigger_scene(scenes[1].id, { player, target }, "open_ground")
        host.emit_event("fw:scene_requested", target, scenes[1].id)
        triggered = true
    end
    return "pass_through"
end

function on_scene_start(ev)
    active_sid = ev.scene_handle
    local player = host.get_player()
    if player then
        local ps = host.query_actor(player)
        if ps and ps.in_scene then
            host.set_save_data("in_scene_verified", "yes")
        end
    end
    host.set_scene_intensity(active_sid, 0.9)
    host.submit_scene_input(active_sid, "initiator", "next_stage")
    return "pass_through"
end

function on_menu_action(ev)
    if active_sid ~= 0 then
        host.jump_to_node(active_sid, "jumped_end")
    end
    return "pass_through"
end
"#,
        )
        .unwrap();

        std::fs::write(
            addon_dir.join("plugin.toml"),
            r#"
id = "community.addon"
name = "Addon"
version = "0.1.0"
entry = "plugin.lua"
kind = "lua"
dependencies = ["community.framework"]
"#,
        )
        .unwrap();
        std::fs::write(
            addon_dir.join("plugin.lua"),
            r#"
function on_custom_event(ev)
    local target = ev.actor_handle
    local meter = host.get_custom_meter(target, "arousal")
    if meter and meter > 0.7 then
        host.set_save_data("addon_saw_meter", "yes")
    end
    return "pass_through"
end
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        let _player = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let npc = bridge.spawn_actor(
            2,
            TransformPod {
                position: [0.0, 0.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        // Set NPC DOWNED to verify defeat scenes stay alive.
        bridge.set_actor_flags(npc, ActorStateFlags::DOWNED);

        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_from_paths(&paths, 0).unwrap();

        // Stage 9 auto-registered the pack's [scenes.trigger] into UiRegistry.
        assert_eq!(host.ui_registry.prompts().len(), 1);
        assert_eq!(host.ui_registry.prompts()[0].label, "Capture Target");

        // Tick 1 triggers 1Hz -> framework queries scenes + nearby actors, sets meter/tag/save_data,
        // triggers defeat scene (firing OnSceneStart), and emits custom event to addon.
        for t in 1..=3 {
            assert!(host.guarded_tick(t));
        }

        // Verify scene is active on DOWNED NPC and branched via input_action = "next_stage".
        assert_eq!(host.runner.active_count(), 1);
        let mut sids = Vec::new();
        host.runner.active_scene_ids(&mut sids);
        let sid = sids[0];
        assert_eq!(host.runner.current_node_id(sid), Some("branch_alt"));

        // Verify addon observed custom event & custom meter, and framework observed in_scene == 1.
        assert_eq!(
            host.cached_cast_view
                .plugin_data()
                .get("community.framework")
                .and_then(|m| m.get("in_scene_verified"))
                .map(String::as_str),
            Some("yes")
        );
        assert_eq!(
            host.cached_cast_view
                .plugin_data()
                .get("community.addon")
                .and_then(|m| m.get("addon_saw_meter"))
                .map(String::as_str),
            Some("yes")
        );

        // Trigger MenuHost action -> OnMenuAction -> host.jump_to_node("jumped_end").
        #[cfg(feature = "menu")]
        {
            host.menu_host
                .register_tab(backlot_menu::MenuTab {
                    id_hash: hash_canonical_str("fw.tab"),
                    owner_id: 1,
                    title: "FW".into(),
                    priority: 1,
                })
                .unwrap();
            host.menu_host
                .register_item(backlot_menu::MenuItem {
                    id_hash: hash_canonical_str("fw.jump"),
                    tab_id_hash: hash_canonical_str("fw.tab"),
                    owner_id: 1,
                    label: "Jump".into(),
                    value: backlot_menu::MenuValue::Action,
                    priority: 1,
                })
                .unwrap();
            host.menu_host
                .activate_item(hash_canonical_str("fw.jump"))
                .unwrap();
            assert!(host.guarded_tick(4));
            assert_eq!(host.runner.current_node_id(sid), Some("jumped_end"));
        }

        // Save sidecar -> recover_after_load -> verify plugin_data persists across reload.
        let sidecar_path = paths.saves_dir.join("e2e_slot.simstate");
        host.save_cast_sidecar(&sidecar_path, 77).unwrap();
        host.recover_after_load(10, &sidecar_path, None).unwrap();
        assert_eq!(
            host.cached_cast_view
                .plugin_data()
                .get("community.framework")
                .and_then(|m| m.get("framework_state"))
                .map(String::as_str),
            Some("active_ok")
        );
        assert_eq!(
            host.cached_cast_view
                .plugin_data()
                .get("community.addon")
                .and_then(|m| m.get("addon_saw_meter"))
                .map(String::as_str),
            Some("yes")
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stage10b1_rage9_bolo_disguise_distributions_and_conditional_layers_e2e() {
        use backlot_stage::{Bclip, BclipFlags, BclipHeader, BclipTrack};

        let tmp = std::env::temp_dir().join(format!(
            "backlot_stage10b1_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let paths = BacklotPaths::resolve(&tmp, Some(tmp.clone()));
        paths.ensure_dirs().unwrap();

        let pack_dir = paths.packs_dir.join("bolo_reactive");
        let clips_dir = pack_dir.join("clips");
        std::fs::create_dir_all(&clips_dir).unwrap();
        std::fs::write(
            pack_dir.join("manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "community.bolo-reactive"
name = "BOLO Reactive"
version = "1.0.0"

[assets]
clips_dir = "clips"

[bone_masks.upper]
mode = "additive"
bones = ["SKEL_Spine3"]

[[distributions]]
id = "tag_suspect_hat"
target_kind = "actor"
match_wearables = ["hat"]
chance = 1.0
add_tags = ["suspect:hatted"]

[[anim_layers]]
id = "nervous_bolo_idle"
slot = "idle_upper"
priority = 90
bone_mask = "upper"
bclip_path = "clips/nervous.bclip"
[anim_layers.condition]
op = "and"
children = [
  { op = "bolo_match_gte", value = 0.65 },
  { op = "wearable_present", wearable = "hat" }
]
"#,
        )
        .unwrap();

        let bclip = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::ADDITIVE,
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1000,
                clip_id_hash: 0x77,
            },
            tracks: vec![BclipTrack {
                bone_id: 24818,
                translations: Some(vec![[0.0; 3], [0.02, 0.0, 0.0]]),
                rotations: Some(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]]),
            }],
            root_motion: None,
            markers: vec![],
        };
        std::fs::write(clips_dir.join("nervous.bclip"), bclip.to_bytes()).unwrap();

        let plugin_dir = paths.plugins_dir.join("disguise_mod");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.toml"),
            r#"
id = "community.disguise"
name = "Disguise"
version = "0.1.0"
entry = "plugin.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            plugin_dir.join("plugin.lua"),
            r#"
local step = 0
function on_tick_1hz(ev)
    local player = host.get_player()
    if not player then return "pass_through" end
    step = step + 1
    if step == 1 then
        if host.has_entity_tag(player, "bolo:recognized") and host.has_entity_tag(player, "suspect:hatted") then
            host.set_save_data("saw_recognized", "yes")
            host.set_wearable(player, "hat", false)
            host.set_wearable(player, "glasses", false)
        end
    elseif step >= 2 then
        local bolo = host.get_police_bolo(player)
        local traces = host.trace_anim_layers(player)
        if host.has_entity_tag(player, "bolo:disguise_reduced") and bolo.match_score < 0.65 then
            host.set_save_data("saw_disguise_reduced", "yes")
        end
        if #traces == 1 and not traces[1].matched then
            host.set_save_data("saw_layer_disabled", "yes")
        end
    end
    return "pass_through"
end
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        bridge.set_actor_wearables(player, WearableFlags::HAT | WearableFlags::GLASSES);
        bridge.record_police_sighting(player);

        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_from_paths(&paths, 0).unwrap();

        // Tick 1 (1Hz fires): player recognized, layer active, Lua removes hat + glasses.
        assert!(host.guarded_tick(1));
        assert_eq!(host.layer_runner.active_layer_count(), 1);

        // Advance >= 1 sim second so 1Hz fires again with updated wearables & BOLO score.
        for t in 2..=65 {
            assert!(host.guarded_tick(t));
        }

        assert_eq!(host.layer_runner.active_layer_count(), 0);
        let pdata = host.cached_cast_view.plugin_data().get("community.disguise").unwrap();
        assert_eq!(pdata.get("saw_recognized").map(String::as_str), Some("yes"));
        assert_eq!(pdata.get("saw_disguise_reduced").map(String::as_str), Some("yes"));
        assert_eq!(pdata.get("saw_layer_disabled").map(String::as_str), Some("yes"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stage10b2a_acheron_defeat_handoff_leases_vip_and_game_clock_e2e() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_stage10b2a_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let paths = BacklotPaths::resolve(&tmp, Some(tmp.join("data")));
        std::fs::create_dir_all(&paths.packs_dir).unwrap();
        std::fs::create_dir_all(&paths.plugins_dir).unwrap();

        // Plugin 1: Defeat coordinator (enables lethal interception, leases actor, promotes VIP,
        // schedules game-clock timer, handles on_handoff & pacifies combatants, handles on_game_timer).
        let coord_dir = paths.plugins_dir.join("defeat_coordinator");
        std::fs::create_dir_all(&coord_dir).unwrap();
        std::fs::write(
            coord_dir.join("plugin.toml"),
            r#"id = "community.defeat_coordinator"
name = "Defeat Coordinator"
version = "0.1.0"
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            coord_dir.join("main.lua"),
            r#"local initialized = false
function on_tick_1hz(ev)
  if not initialized then
    initialized = true
    local p = host.get_player()
    local vehicles = host.get_vehicles()
    local clk = host.get_game_clock()
    if #vehicles == 1 and clk >= 1000 then
      host.set_save_data("saw_vehicle_and_clock", "yes")
    end
    host.set_lethal_interception(p, true, 0.08)
    host.acquire_lease(p, "gaze_and_speech", 10, 5.0)
    for _, a in ipairs(host.find_nearby_actors(0, 0, 0, 100.0)) do
      if a.actor_handle ~= p then
        host.promote_actor_vip(a.actor_handle, "Rival")
        host.set_game_timer(a.actor_handle, "payback", 1800.0)
      end
    end
  end
end

function on_handoff(ev)
  if ev.scene_handle == host.intern("community.defeat:mugged_scene") and ev.param_hash == host.intern("mugged_and_left") then
    host.set_save_data("handoff_consequence", "mugged_and_left")
  end
  local p = host.get_player()
  for _, a in ipairs(host.find_nearby_actors(0, 0, 0, 100.0)) do
    if a.actor_handle ~= p then
      host.set_pacified(p, a.actor_handle, true, true)
    end
  end
  return "handled"
end

function on_game_timer(ev)
  if ev.param_hash == host.intern("payback") then
    host.set_save_data("game_timer_fired", "yes")
  end
end
"#,
        )
        .unwrap();

        // Plugin 2: Consequence provider (proposes defeat consequence during on_consequence_resolve).
        let prov_dir = paths.plugins_dir.join("defeat_provider");
        std::fs::create_dir_all(&prov_dir).unwrap();
        std::fs::write(
            prov_dir.join("plugin.toml"),
            r#"id = "community.defeat_provider"
name = "Defeat Provider"
version = "0.1.0"
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            prov_dir.join("main.lua"),
            r#"function on_consequence_resolve(ev)
  host.propose_consequence(ev.actor_handle, "defeat", "mugged_and_left", 50, 1.0, "community.defeat:mugged_scene")
end
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let rival = bridge.spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        bridge.set_actor_flags(rival, ActorStateFlags::IN_COMBAT);
        let car = bridge.spawn_vehicle(0x1234, hash_canonical_str("coupe"), TransformPod::IDENTITY, 2);
        bridge.set_actor_vehicle_seat(player, Some((car, -1)));
        bridge.set_game_clock_sec(1200.0);

        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_from_paths(&paths, 0).unwrap();

        // Tick 1: on_tick_1hz runs, sets lethal interception, acquires lease, promotes VIP & sets game timer.
        assert!(host.guarded_tick(1));
        host.flush_cast_worker();
        assert_eq!(host.leases.leases_for(player).len(), 1);

        // Apply lethal damage on tick 2 -> MockBridge clamps & flags LETHAL_PENDING.
        assert!(host.bridge.apply_damage(player, 2.0));
        // Tick 3: guarded_tick sees LETHAL_PENDING -> OnPreDeath -> OnConsequenceResolve -> OnHandoff -> set_pacified.
        assert!(host.guarded_tick(3));
        // Tick 4 executes set_pacified command queued by on_handoff on tick 3.
        assert!(host.guarded_tick(4));
        assert!(host.bridge.is_pacified(player, rival));

        // Advance game clock by 2000s and advance sim_time >= 1s (tick 70) so 1Hz cast worker fires GameTimerFired.
        host.bridge.advance_game_clock_sec(2000.0);
        for t in 5..=70 {
            assert!(host.guarded_tick(t));
        }
        host.flush_cast_worker();
        // Tick 71 drains SimProposal::GameTimerFired and dispatches on_game_timer.
        assert!(host.guarded_tick(71));
        host.flush_cast_worker();
        assert!(host.guarded_tick(72));

        let pdata = host
            .cached_cast_view
            .plugin_data()
            .get("community.defeat_coordinator")
            .unwrap();
        assert_eq!(pdata.get("saw_vehicle_and_clock").map(String::as_str), Some("yes"));
        assert_eq!(
            pdata.get("handoff_consequence").map(String::as_str),
            Some("mugged_and_left")
        );
        assert_eq!(pdata.get("game_timer_fired").map(String::as_str), Some("yes"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stage10b2b_addresslib_crossmap_veh_ring_profiler_hotkeys_and_menu_toml_e2e() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_stage10b2b_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let paths = BacklotPaths::resolve(&tmp, Some(tmp.join("data")));
        std::fs::create_dir_all(&paths.packs_dir).unwrap();
        std::fs::create_dir_all(&paths.plugins_dir).unwrap();
        std::fs::create_dir_all(&paths.user_dir).unwrap();

        let mod_a = paths.plugins_dir.join("mod_a");
        std::fs::create_dir_all(&mod_a).unwrap();
        std::fs::write(
            mod_a.join("plugin.toml"),
            r#"id = "community.mod_a"
name = "Mod A"
version = "1.0.0"
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            mod_a.join("menu.toml"),
            r#"[tab]
id = "mod_a.tab"
title = "Mod A"
priority = 10

[[items]]
id = "mod_a.enabled"
label = "Enabled"
kind = "toggle"
default_bool = true

[[hotkeys]]
id = "mod_a.open"
label = "Open Mod A"
vk = 0x74
"#,
        )
        .unwrap();
        std::fs::write(
            mod_a.join("main.lua"),
            r#"function on_hotkey(ev)
  if ev.param_hash == host.intern("mod_a.open") then
    host.set_save_data("hotkey_pressed", "yes")
    return "handled"
  end
end
"#,
        )
        .unwrap();

        // Second plugin registering the same F5 (0x74) hotkey -> conflict detected.
        let mod_b = paths.plugins_dir.join("mod_b");
        std::fs::create_dir_all(&mod_b).unwrap();
        std::fs::write(
            mod_b.join("plugin.toml"),
            r#"id = "community.mod_b"
name = "Mod B"
version = "1.0.0"
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            mod_b.join("main.lua"),
            r#"local ran = false
function on_tick_1hz(ev)
  if not ran then
    ran = true
    host.register_hotkey("mod_b.open", "Open Mod B", 0x74)
  end
end
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut host = RuntimeHost::new(bridge, &[]);

        // Wire an AddressLib + NativeCrossmap (using RDR2 testbed profile to verify game-agnostic wiring).
        host.target_profile = GameTargetProfile::rdr2_testbed();
        let mut addr_lib = AddressLib::new(backlot_native::AddressLibHeader {
            game_id: "rdr2_testbed".into(),
            build_version: "1491.50".into(),
            pe_timestamp: 0x1234_5678,
            module_name: "RDR2.exe".into(),
        });
        addr_lib.insert(42, 0x10_2000, Some("ped_pool".into()));
        let mut cm = NativeCrossmap::new("rdr2_testbed", "1491.50");
        cm.insert(0xAAAA_BBBB, 0xCCCC_DDDD);
        host.set_address_lib_and_crossmap(0x7FF6_0000_0000, Some(&addr_lib), Some(&cm));
        assert_eq!(host.address_table.resolve_va(42), Some(0x7FF6_0010_2000));
        assert_eq!(host.address_table.resolve_native(0xAAAA_BBBB), Some(0xCCCC_DDDD));

        host.load_from_paths(&paths, 0).unwrap();

        #[cfg(feature = "menu")]
        {
            assert_eq!(host.menu_host.tab_count(), 1);
            assert_eq!(host.menu_host.item_count(), 1);

            // Save & reload menu settings roundtrip.
            let toggle_id = hash_canonical_str("mod_a.enabled");
            host.menu_host.set_toggle(toggle_id, false).unwrap();
            let settings_path = paths.user_dir.join("menu_settings.json");
            host.save_menu_settings(&settings_path).unwrap();
            host.menu_host.set_toggle(toggle_id, true).unwrap();
            assert_eq!(host.load_menu_settings(&settings_path).unwrap(), 1);
        }

        // Tick 1 runs on_tick_1hz -> mod_b attempts to register conflicting 0x74 hotkey.
        assert!(host.guarded_tick(1));
        assert_eq!(host.hotkeys.conflicts().len(), 1);

        // Dispatch F5 (0x74) -> invokes mod_a's on_hotkey and sets save data.
        assert_eq!(host.dispatch_key_press(KeyChord::new(0x74, 0), 2), 1);
        assert!(host.guarded_tick(2));
        host.flush_cast_worker();
        assert!(host.guarded_tick(3));

        let pdata = host.cached_cast_view.plugin_data().get("community.mod_a").unwrap();
        assert_eq!(pdata.get("hotkey_pressed").map(String::as_str), Some("yes"));

        // Lock-free VEH breadcrumb ring & blame attribution.
        let veh_crumbs = snapshot_veh_breadcrumbs();
        assert!(!veh_crumbs.is_empty());
        let blamed = attribute_crash_blame(
            &veh_crumbs,
            &["ntdll.dll+0x10".into(), "my_combat_mod.dll+0x420".into()],
        );
        assert_eq!(blamed.as_deref(), Some("my_combat_mod.dll+0x420"));

        // Studio IPC profiler query.
        let ipc_state = Arc::new(Mutex::new(LiveIpcState::default()));
        host.sync_ipc_profiler(&ipc_state);
        let req = String::from_utf8(
            backlot_bridge::encode_ipc_line(&backlot_bridge::StudioIpcRequest::GetProfilerStats)
                .unwrap(),
        )
        .unwrap();
        let resp_line = dispatch_ipc_line(&req, &ipc_state);
        let resp: backlot_bridge::StudioIpcResponse =
            backlot_bridge::decode_ipc_line(&resp_line).unwrap();
        match resp {
            backlot_bridge::StudioIpcResponse::ProfilerStats { entries } => {
                assert!(!entries.is_empty());
            }
            other => panic!("unexpected IPC response: {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn session_stays_inert_until_single_player_is_proved() {
        use backlot_bridge::StudioIpcRequest;

        let tmp = std::env::temp_dir().join(format!(
            "backlot_gate_unknown_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        std::fs::create_dir_all(game_root.join("Backlot/packs")).unwrap();

        let mut bridge = MockBridge::default();
        let _player = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        // A backend whose session natives do not answer: "cannot tell".
        bridge.session_probe_override = Some(backlot_bridge::SessionProbe::Unknown);

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session =
            LiveBootstrapSession::start(bridge, &game_root, "RDR2.exe", 0, Some(data_root.clone()));
        let ipc_safe = |s: &LiveBootstrapSession<MockBridge>| {
            s.ipc
                .as_ref()
                .map(|ipc| ipc.state().lock().unwrap().status.single_player_safe)
        };
        assert_eq!(ipc_safe(&session), Some(false), "nothing is proved at start");

        for _ in 0..120 {
            session.step_once();
        }
        assert!(!session.is_halted_by_safety_gate());
        assert_eq!(session.safety_gate().state(), backlot_bridge::GateState::Unknown);
        assert!(!session.restore_game_state());
        assert_eq!(
            session.last_restore,
            Some(RestoreReport::all(Outcome::NotNeeded))
        );
        assert_eq!(
            session.host.bridge.executed_command_total, 0,
            "an unproved session must not send any command"
        );
        assert_eq!(session.host.last_tick, 0, "the runtime must not have ticked");
        assert_eq!(ipc_safe(&session), Some(false));

        // Once the natives answer "not online", the gate confirms and the runtime runs.
        session.host.bridge.session_probe_override = None;
        session.step_once();
        assert!(session.safety_gate().is_confirmed());
        assert_eq!(ipc_safe(&session), Some(true));
        assert!(session.host.last_tick > 0);

        let state = Arc::clone(session.ipc.as_ref().unwrap().state());
        let start = StudioIpcRequest::StartPoseCapture {
            plan: Box::new(pose_capture::tests::plan()),
        };
        assert_eq!(
            pose_capture::tests::request(&state, start.clone()),
            StudioIpcResponse::PoseCaptureStarted { capture_id: 1 }
        );
        session.step_once();

        // Losing the answer again pauses the runtime without latching.
        let ticked = session.host.last_tick;
        session.host.bridge.session_probe_override = Some(backlot_bridge::SessionProbe::Unknown);
        session.step_once();
        assert_eq!(session.safety_gate().state(), backlot_bridge::GateState::Unknown);
        assert!(!session.is_halted_by_safety_gate());
        assert_eq!(session.host.last_tick, ticked);
        assert_eq!(ipc_safe(&session), Some(false));
        let StudioIpcResponse::PoseCapturePage(page) = pose_capture::tests::request(
            &state,
            StudioIpcRequest::ReadPoseCapture {
                capture_id: 1,
                after_seq: 0,
            },
        ) else {
            panic!("missing stopped capture")
        };
        assert_eq!(
            page.stopped,
            Some(backlot_bridge::pose_capture::CaptureStop::Safety)
        );
        assert_eq!((page.latest_seq, page.failed), (1, 1));
        assert_eq!(page.attempts[0].tick, ticked);
        assert!(matches!(
            pose_capture::tests::request(&state, start),
            StudioIpcResponse::Error { .. }
        ));

        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unsupported_bootstrap_never_runs_or_serves_ipc() {
        static CONFIRMED: backlot_bridge::SafetyGate = backlot_bridge::SafetyGate::new(1);
        CONFIRMED.observe(backlot_bridge::SessionProbe::SinglePlayer, false);
        let root = std::env::temp_dir().join(format!(
            "backlot_refused_{}_{}", std::process::id(), now_unix_ms()
        ));
        let mut session = LiveBootstrapSession::start(
            MockBridge::default(), &root, "renamed.exe", 0, Some(root.join("data")),
        );
        session.bind_process_safety_gate(&CONFIRMED);
        session.step_once();
        assert!(!session.restore_game_state());
        assert!(session.is_halted_by_safety_gate());
        assert!(!session.safety_gate().is_confirmed());
        assert!(session.ipc.is_none());
        assert!(session.logger.is_none());
        assert_eq!(session.tick, 0);
        assert_eq!(session.host.loaded_plugin_count(), 0);
        session.shutdown();
        drop(session);
        assert!(!root.exists());
    }

    #[test]
    fn live_bootstrap_session_detects_profile_loads_packs_and_serves_ipc() {
        assert_eq!(detect_target_profile("RDR2.exe").game_id, "rdr2_testbed");
        assert_eq!(detect_target_profile("RDR2.exe").engine_gen, "rage8");
        assert_eq!(detect_target_profile("games/rDr2.EXE").game_id, "rdr2_testbed");
        for name in ["", "rdr2", "GTA6.exe", "renamed.exe", "RDR2.exe.bak", "RDR2.exe/"] {
            let profile = detect_target_profile(name);
            assert_eq!(profile.game_id, "unsupported");
            assert!(profile.module_name.is_empty());
        }

        let tmp = std::env::temp_dir().join(format!(
            "backlot_live_bootstrap_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let pack_dir = game_root.join("Backlot/packs/backlot.living-world");
        std::fs::create_dir_all(&pack_dir).unwrap();

        let src_manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/living-world/packs/backlot.living-world/manifest.toml");
        std::fs::copy(&src_manifest, pack_dir.join("manifest.toml")).unwrap();

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session = LiveBootstrapSession::start(
            backlot_native::Rage9Bridge::default(),
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        session.step_once();

        if let Some(ipc) = &session.ipc {
            let req = String::from_utf8(
                backlot_bridge::encode_ipc_line(&backlot_bridge::StudioIpcRequest::GetStatus)
                    .unwrap(),
            )
            .unwrap();
            let resp_line = dispatch_ipc_line(&req, ipc.state());
            let resp: backlot_bridge::StudioIpcResponse =
                backlot_bridge::decode_ipc_line(&resp_line).unwrap();
            match resp {
                backlot_bridge::StudioIpcResponse::Status(status) => {
                    assert!(status.attached);
                    assert!(status.single_player_safe);
                    assert_eq!(status.game_build, "rdr2_testbed:rage8");
                    assert_eq!(status.tick, 1);
                    assert_eq!(status.loaded_packs, 1);
                }
                other => panic!("unexpected IPC response: {other:?}"),
            }
        }
        assert_eq!(session.host.loaded_pack_count(), 1);
        assert_eq!(session.host.target_profile.game_id, "rdr2_testbed");

        session.shutdown();
        let log_contents = std::fs::read_to_string(data_root.join("logs/backlot.log")).unwrap();
        assert!(log_contents.contains("rdr2_testbed"));
        assert!(log_contents.contains("loaded 1 pack(s)"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tiered_ticks_20hz_cadence_lag_clamp_zero_listener_skip_and_hot_refresh() {
        use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

        // Custom step-controlled wrapper over MockBridge so we can drive exact 60 FPS deltas and lag spikes.
        struct StepTimeBridge {
            inner: backlot_bridge::MockBridge,
            player: EntityHandle,
            sim_time_sec: f64,
            step_sec: f64,
            player_health: f32,
        }
        impl StepTimeBridge {
            fn new(step_sec: f64, player_health: f32) -> Self {
                let mut inner = backlot_bridge::MockBridge::new(step_sec as f32);
                let player = inner.spawn_actor(
                    101,
                    backlot_bridge::TransformPod::IDENTITY,
                    backlot_bridge::SkeletonMetrics::preset_average(),
                    true,
                );
                Self {
                    inner,
                    player,
                    sim_time_sec: 0.0,
                    step_sec,
                    player_health,
                }
            }
        }
        impl GameBridge for StepTimeBridge {
            fn capabilities(&self) -> backlot_bridge::BridgeCapabilities {
                self.inner.capabilities()
            }
            fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
                self.inner.capture_snapshot(tick, out);
                self.sim_time_sec += self.step_sec;
                out.sim_time_sec = self.sim_time_sec;
                out.game_clock_sec = self.sim_time_sec;
                if let Some(a) = out.actors.iter_mut().find(|a| a.handle == self.player) {
                    a.health_norm = self.player_health;
                }
            }
            fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32 {
                self.inner.execute_commands(tick, cmds)
            }
            fn anim_dict_status(&self, dict_hash: InternedId) -> backlot_bridge::AnimDictStatus {
                self.inner.anim_dict_status(dict_hash)
            }
            fn raycast_surface(
                &self,
                origin: [f32; 3],
                dir: [f32; 3],
                max_dist: f32,
                ignore: &[EntityHandle],
            ) -> Option<backlot_bridge::SurfaceHit> {
                self.inner.raycast_surface(origin, dir, max_dist, ignore)
            }
        }

        // 1. Zero-listener fast path: 60 ticks with no registered hooks does 0 HookQueryState builds.
        let mut idle_host = RuntimeHost::new(StepTimeBridge::new(1.0 / 60.0, 1.0), &[]);
        for tick in 1..=60 {
            assert!(idle_host.guarded_tick(tick));
        }
        assert_eq!(
            idle_host.hook_query_counters(),
            (0, 0),
            "zero-listener ticks must skip HookQueryState construction completely"
        );

        // 2. Active 20 Hz OnTickSim + 60 Hz OnFrame cadence, lag-spike clamping (max 1 fire/frame),
        //    and hot-path query refresh without rebuilding cold state on every frame.
        let mut host = RuntimeHost::new(StepTimeBridge::new(1.0 / 60.0, 0.85), &[]);
        let player_opaque = pack_opaque_handle(host.bridge.player.raw, host.bridge.player.gen);
        assert_eq!(host.sim_tick_hz(), DEFAULT_SIM_TICK_HZ);
        host.set_sim_tick_hz(100.0);
        assert_eq!(host.sim_tick_hz(), MAX_SIM_TICK_HZ);
        host.set_sim_tick_hz(1.0);
        assert_eq!(host.sim_tick_hz(), MIN_SIM_TICK_HZ);
        host.set_sim_tick_hz(20.0);

        let sim_fires = Arc::new(AtomicU32::new(0));
        let frame_fires = Arc::new(AtomicU32::new(0));
        let last_seen_health = Arc::new(Mutex::new(0.0f32));
        let last_sim_dt = Arc::new(Mutex::new(0.0f32));

        let sf = Arc::clone(&sim_fires);
        let ldt = Arc::clone(&last_sim_dt);
        host.hooks.register(
            HookKind::OnTickSim,
            "combat_parry",
            hash_canonical_str("combat_parry"),
            10,
            Box::new(move |ev, ctx| {
                sf.fetch_add(1, AtomicOrdering::Relaxed);
                *ldt.lock().unwrap() = ev.delta_sec();
                assert!(ctx.query.delta_sec > 0.0);
                Ok(HookResult::PassThrough)
            }),
        );
        let ff = Arc::clone(&frame_fires);
        let lsh = Arc::clone(&last_seen_health);
        host.hooks.register(
            HookKind::OnFrame,
            "camera_track",
            hash_canonical_str("camera_track"),
            10,
            Box::new(move |ev, ctx| {
                ff.fetch_add(1, AtomicOrdering::Relaxed);
                assert!(ev.delta_sec() > 0.0);
                if let Some(a) = ctx.query_actor(player_opaque) {
                    *lsh.lock().unwrap() = a.health_norm;
                }
                Ok(HookResult::PassThrough)
            }),
        );

        // Run 60 ticks at 60 FPS (1.0 second): expect 20 OnTickSim fires and 60 OnFrame fires.
        for tick in 1..=60 {
            if tick == 45 {
                host.bridge.player_health = 0.42;
            }
            assert!(host.guarded_tick(tick));
        }
        assert_eq!(sim_fires.load(AtomicOrdering::Relaxed), 20);
        assert_eq!(frame_fires.load(AtomicOrdering::Relaxed), 60);
        assert!((*last_sim_dt.lock().unwrap() - 0.05).abs() < 1e-4);
        assert!(
            (*last_seen_health.lock().unwrap() - 0.42).abs() < 1e-4,
            "hot-path refresh must expose updated live actor health"
        );

        let (full_rebuilds, hot_refreshes) = host.hook_query_counters();
        assert!(
            full_rebuilds <= 2,
            "expected at most 2 full query rebuilds across 1.0s (got {full_rebuilds})"
        );
        assert!(
            hot_refreshes >= 70,
            "expected hot-path refreshes for high-frequency ticks (got {hot_refreshes})"
        );

        // 3. Lag spike (1.5s hitch on a single frame): must fire OnTickSim AT MOST ONCE on that frame.
        let before_hitch = sim_fires.load(AtomicOrdering::Relaxed);
        host.bridge.step_sec = 1.5;
        assert!(host.guarded_tick(61));
        let after_hitch = sim_fires.load(AtomicOrdering::Relaxed);
        assert!(
            after_hitch - before_hitch <= 1,
            "lag spike must fire OnTickSim at most once per frame (fired {})",
            after_hitch - before_hitch
        );

        // 4. Studio IPC profiler reports separate OnTickSim and OnFrame entries.
        let ipc_state = Arc::new(Mutex::new(LiveIpcState::default()));
        host.sync_ipc_profiler(&ipc_state);
        let entries = &ipc_state.lock().unwrap().profiler;
        assert!(
            entries.iter().any(|e| e.plugin_id == "combat_parry::on_tick_sim" && e.call_count >= 20),
            "expected combat_parry::on_tick_sim profiler entry, got {entries:?}"
        );
        assert!(
            entries.iter().any(|e| e.plugin_id == "camera_track::on_frame" && e.call_count == 61),
            "expected camera_track::on_frame profiler entry, got {entries:?}"
        );
    }

    #[test]
    fn runtime_host_isolates_runaway_lua_sim_and_frame_callbacks() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_tiered_lua_isolation_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let p_bad = tmp.join("bad_frame");
        let p_good = tmp.join("good_sim");
        std::fs::create_dir_all(&p_bad).unwrap();
        std::fs::create_dir_all(&p_good).unwrap();

        std::fs::write(
            p_bad.join("plugin.toml"),
            r#"
            id = "community.bad_frame"
            name = "Runaway Frame Plugin"
            entry = "plugin.lua"
            capabilities = ["on_frame"]
            "#,
        )
        .unwrap();
        std::fs::write(
            p_bad.join("plugin.lua"),
            r#"
            function on_frame(ev)
                while true do end
            end
            "#,
        )
        .unwrap();

        std::fs::write(
            p_good.join("plugin.toml"),
            r#"
            id = "community.good_sim"
            name = "Healthy Sim Plugin"
            entry = "plugin.lua"
            "#,
        )
        .unwrap();
        std::fs::write(
            p_good.join("plugin.lua"),
            r#"
            local ticks = 0
            function on_tick_sim(ev)
                ticks = ticks + 1
                host.set_hud_meter("sim:ticks", "sim:ticks", "Sim Ticks", math.min(1.0, ticks / 10.0), true)
                return "pass_through"
            end
            "#,
        )
        .unwrap();

        let mut host = RuntimeHost::new(backlot_bridge::MockBridge::new(1.0 / 60.0), &[]);
        let loaded = host.load_plugins_from_dir(&tmp).unwrap();
        assert!(loaded.failures.is_empty(), "{:?}", loaded.failures);
        assert!(host.hooks.has_active_listeners(HookKind::OnFrame));
        assert!(host.hooks.has_active_listeners(HookKind::OnTickSim));

        for tick in 1..=15 {
            assert!(host.guarded_tick(tick));
        }

        // Runaway on_frame tripped the circuit breaker (default 3 errors) and disabled itself.
        assert!(host.hooks.is_plugin_disabled(HookKind::OnFrame, "community.bad_frame"));
        assert!(!host.hooks.has_active_listeners(HookKind::OnFrame));
        // Healthy on_tick_sim kept running and updated its HUD meter.
        assert!(!host.hooks.is_plugin_disabled(HookKind::OnTickSim, "community.good_sim"));
        assert!(
            host.ui_registry
                .hud_meters()
                .iter()
                .any(|m| m.label == "Sim Ticks" && m.value_norm >= 0.4),
            "expected healthy on_tick_sim plugin to update HUD meter"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn live_bootstrap_session_ipc_nudges_snapshot_and_dumps_e2e() {
        use std::time::Duration;

        use backlot_bridge::{StudioIpcRequest, StudioIpcResponse};

        let tmp = std::env::temp_dir().join(format!(
            "backlot_live_ipc_e2e_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let pack_dir = game_root.join("Backlot/packs/acme.grappling-core");
        std::fs::create_dir_all(&pack_dir).unwrap();
        std::fs::write(pack_dir.join("manifest.toml"), SAMPLE_PACK).unwrap();

        let mut bridge = MockBridge::default();
        bridge.set_streaming_delay_ticks(0);
        let skel_a = SkeletonMetrics::preset_average();
        let skel_b = SkeletonMetrics::preset_5ft0();
        let initiator = bridge.spawn_actor(
            101,
            TransformPod {
                position: [1.0, 2.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            skel_a,
            true,
        );
        let target = bridge.spawn_actor(
            202,
            TransformPod {
                position: [1.0, 2.45, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            skel_b,
            false,
        );

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session = LiveBootstrapSession::start(
            bridge,
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );

        // Start an active scene so SetNudge resolves the active scene's (skel_a, skel_b) pair.
        let scene_id = "acme.grappling-core:cqc_wall_pin";
        let scene_hash = hash_canonical_str(scene_id);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), initiator);
        roles.insert("target".into(), target);
        session
            .host
            .start_scene(scene_hash, roles, None)
            .expect("sample pack scene should start");

        // Use real TCP loopback when `StudioIpcServer` is reachable, or fall back to
        // `dispatch_ipc_line` against `session.ipc.state()` if running in a socket-restricted sandbox.
        let fallback_state = Arc::new(Mutex::new(LiveIpcState::default()));
        let port_opt = session.ipc_port();
        let send_req = |session: &LiveBootstrapSession<MockBridge>,
                        req: &StudioIpcRequest|
         -> StudioIpcResponse {
            if let Some(port) = port_opt {
                if let Ok(resp) = send_ipc_request(port, req, Duration::from_secs(2)) {
                    return resp;
                }
            }
            let state = session
                .ipc
                .as_ref()
                .map(StudioIpcServer::state)
                .unwrap_or(&fallback_state);
            let line = String::from_utf8(backlot_bridge::encode_ipc_line(req).unwrap()).unwrap();
            let resp_line = dispatch_ipc_line(&line, state);
            backlot_bridge::decode_ipc_line(&resp_line).unwrap()
        };

        // 1. Send SetNudge over IPC -> step_once -> verify host.nudges updated & state drained.
        let nudge_resp = send_req(
            &session,
            &StudioIpcRequest::SetNudge {
                scene_id: scene_id.into(),
                dy_mm: 25.0,
                dz_mm: -15.0,
            },
        );
        assert_eq!(
            nudge_resp,
            StudioIpcResponse::NudgeAck {
                scene_id: scene_id.into(),
                dy_mm: 25.0,
                dz_mm: -15.0,
            }
        );

        session.step_once();
        if session.ipc.is_none() {
            assert_eq!(session.host.sync_ipc_nudges(&fallback_state), 1);
            session.host.sync_ipc_snapshot(&fallback_state);
        }

        let expected_key = NudgeKey {
            scene_hash,
            skel_a: skel_a.hash,
            skel_b: skel_b.hash,
        };
        let applied = session.host.nudges.get(expected_key);
        assert!(
            (applied.dy_m - 0.025).abs() < 1e-5,
            "expected dy_m=0.025, got {}",
            applied.dy_m
        );
        assert!(
            (applied.dz_m + 0.015).abs() < 1e-5,
            "expected dz_m=-0.015, got {}",
            applied.dz_m
        );
        if let Some(ipc) = &session.ipc {
            assert!(
                ipc.state().lock().unwrap().nudges.is_empty(),
                "LiveIpcState.nudges must be drained after step_once"
            );
            assert_eq!(session.applied_nudges_count(), 1);
        }

        // Verify persisted nudges round-trip via `save_nudges`.
        let nudge_file = data_root.join("user/nudges.json");
        session.host.save_nudges(&nudge_file).unwrap();
        let reloaded_nudges = AlignmentNudgeStore::load_or_default(&nudge_file).unwrap();
        assert!((reloaded_nudges.get(expected_key).dy_m - 0.025).abs() < 1e-5);

        // 2. Query GetLiveSnapshot after step_once -> verify live actors and tick populated.
        let snap_resp = send_req(&session, &StudioIpcRequest::GetLiveSnapshot);
        match snap_resp {
            StudioIpcResponse::LiveSnapshot(world) => {
                assert_eq!(world.tick, 1);
                assert_eq!(world.actors.len(), 2);
                let live_a = world
                    .actors
                    .iter()
                    .find(|a| a.handle_raw == initiator.raw && a.handle_gen == initiator.gen)
                    .expect("initiator actor must appear in LiveWorldSummary");
                assert!((live_a.pos[0] - 1.0).abs() < 1e-4);
                assert!((live_a.pos[1] - 2.0).abs() < 1e-4);
                assert!(live_a.bone_count > 0);
                assert!(!live_a.in_combat);
                let live_b = world
                    .actors
                    .iter()
                    .find(|a| a.handle_raw == target.raw && a.handle_gen == target.gen)
                    .expect("target actor must appear in LiveWorldSummary");
                assert!((live_b.pos[1] - 2.45).abs() < 1e-4);
            }
            other => panic!("expected LiveSnapshot, got {other:?}"),
        }

        // 3. Send TriggerDump requests for all 3 DumpKinds -> step_once -> verify drained & files written.
        for kind in [DumpKind::Natives, DumpKind::Skeleton, DumpKind::AnimDicts] {
            let dump_resp = send_req(&session, &StudioIpcRequest::TriggerDump { kind });
            assert!(matches!(
                dump_resp,
                StudioIpcResponse::DumpQueued { dump, .. } if dump == kind
            ));
        }

        session.step_once();
        if let Some(ipc) = &session.ipc {
            assert!(
                ipc.state().lock().unwrap().dump_requests.is_empty(),
                "LiveIpcState.dump_requests must be drained after step_once"
            );
            assert_eq!(session.processed_dump_count(), 3);
            assert_eq!(session.recent_dumps().len(), 3);
        } else {
            let res = session
                .host
                .process_ipc_dumps(&fallback_state, &session.paths.logs_dir);
            assert_eq!(res.len(), 3);
            assert!(fallback_state.lock().unwrap().dump_requests.is_empty());
        }

        // Verify all 3 structured JSON dump files exist and deserialize cleanly.
        let natives_json =
            std::fs::read_to_string(data_root.join("logs/natives_dump.json")).unwrap();
        let natives_dump: NativeTableDump = serde_json::from_str(&natives_json).unwrap();
        assert_eq!(natives_dump.schema_version, 1);
        assert_eq!(natives_dump.game_build, "rdr2_testbed:rage8");

        let skel_json =
            std::fs::read_to_string(data_root.join("logs/skeleton_dump.json")).unwrap();
        let skel_dump: SkeletonRigDump = serde_json::from_str(&skel_json).unwrap();
        assert_eq!(skel_dump.schema_version, 1);
        assert!(!skel_dump.bones.is_empty());
        assert!(backlot_native::validate_rig_dump_against_biped_v1(&skel_dump).is_empty());

        let dicts_json =
            std::fs::read_to_string(data_root.join("logs/anim_dicts_dump.json")).unwrap();
        let dicts_dump: AnimDictTableDump = serde_json::from_str(&dicts_json).unwrap();
        assert_eq!(dicts_dump.schema_version, 1);
        assert!(
            !dicts_dump.dicts.is_empty(),
            "loaded sample pack anim dicts must appear in anim_dicts_dump.json"
        );

        // 4. Verify tick-2+ SetNudge updates immediately (pre-tick) and supports short scene id lookup.
        let nudge_resp2 = send_req(
            &session,
            &StudioIpcRequest::SetNudge {
                scene_id: "cqc_wall_pin".into(),
                dy_mm: -40.0,
                dz_mm: 10.0,
            },
        );
        assert!(matches!(nudge_resp2, StudioIpcResponse::NudgeAck { .. }));
        session.step_once();
        if session.ipc.is_none() {
            assert_eq!(session.host.sync_ipc_nudges(&fallback_state), 1);
            session.host.sync_ipc_snapshot(&fallback_state);
        }
        let updated = session.host.nudges.get(expected_key);
        assert!((updated.dy_m + 0.040).abs() < 1e-5);
        assert!((updated.dz_m - 0.010).abs() < 1e-5);

        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(feature = "menu")]
    #[test]
    fn lua_reads_live_menu_getters_and_guarded_tick_autosaves_settings() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_asi_menu_getters_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let settings_path = tmp.join("menu_settings.json");

        std::fs::write(
            tmp.join("menu_getters.lua"),
            r#"
            host.register_menu_tab("t1", "Getters Tab", 10)
            host.register_menu_toggle("t1", "m:tog", "Enable Feature", false, 20)
            host.register_menu_slider("t1", "m:sld", "Feature Rate", 0.5, 0.0, 2.0, 0.1, 10)

            function on_tick_1hz(ev)
                local tog = host.get_menu_toggle("m:tog")
                local sld = host.get_menu_slider("m:sld")
                host.set_hud_meter("h:tog", "hud_tog", "Tog", tog and 1.0 or 0.0, true)
                host.set_hud_meter("h:sld", "hud_sld", "Sld", (sld or 0.0) / 2.0, true)
                return "handled"
            end
            "#,
        )
        .unwrap();

        let mut host = RuntimeHost::new(MockBridge::new(1.0), &[]);
        host.set_menu_settings_path(settings_path.clone());
        host.load_plugins_from_dir(&tmp).unwrap();

        assert!(host.guarded_tick(1));
        let meters = host.ui_registry.hud_meters();
        assert_eq!(meters.len(), 2);
        let h_tog = hash_canonical_str("h:tog");
        let h_sld = hash_canonical_str("h:sld");
        assert!(
            meters
                .iter()
                .find(|m| m.id_hash == h_tog)
                .is_some_and(|m| m.value_norm == 0.0)
        );
        assert!(
            meters
                .iter()
                .find(|m| m.id_hash == h_sld)
                .is_some_and(|m| (m.value_norm - 0.25).abs() < 1e-4)
        );

        host.menu_host
            .set_toggle(hash_canonical_str("m:tog"), true)
            .unwrap();
        host.menu_host
            .set_slider(hash_canonical_str("m:sld"), 1.5)
            .unwrap();

        assert!(host.guarded_tick(2));
        assert!(
            settings_path.is_file(),
            "menu action must trigger automatic menu_settings.json save"
        );

        let persisted = backlot_sdk::load_menu_settings(&settings_path).unwrap();
        assert_eq!(
            persisted.item_values.get(&hash_canonical_str("m:tog")),
            Some(&backlot_menu::MenuConfigValue::Toggle(true))
        );
        assert_eq!(
            persisted.item_values.get(&hash_canonical_str("m:sld")),
            Some(&backlot_menu::MenuConfigValue::Slider(1.5))
        );

        let updated_meters = host.ui_registry.hud_meters();
        assert!(
            updated_meters
                .iter()
                .find(|m| m.id_hash == h_tog)
                .is_some_and(|m| (m.value_norm - 1.0).abs() < 1e-4),
            "on_tick_1hz must observe updated toggle value"
        );
        assert!(
            updated_meters
                .iter()
                .find(|m| m.id_hash == h_sld)
                .is_some_and(|m| (m.value_norm - 0.75).abs() < 1e-4),
            "on_tick_1hz must observe updated slider value"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn lua_native_prompt_lifecycle_syncs_with_mock_bridge() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_asi_native_prompt_sync_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        std::fs::write(
            tmp.join("prompt_lifecycle.lua"),
            r#"
            function on_tick_1hz(ev)
                local p = host.get_player()
                if ev.tick == 1 then
                    assert(host.register_native_prompt("p:wave", "Wave Hello", {
                        input_hint = "INPUT_CONTEXT",
                        mode = "hold",
                        hold_ms = 500,
                        target_entity = p,
                        priority = 40,
                    }) == true)
                elseif ev.tick == 2 then
                    assert(host.set_prompt_state("p:wave", true, false) == true)
                elseif ev.tick == 3 then
                    assert(host.remove_prompt("p:wave") == true)
                end
                return "handled"
            end
            "#,
        )
        .unwrap();

        let mut bridge = MockBridge::new(1.0);
        let player = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_plugins_from_dir(&tmp).unwrap();

        let prompt_id = hash_canonical_str("p:wave");
        assert!(host.guarded_tick(1));
        assert_eq!(host.bridge.active_native_prompt_count(), 1);
        assert_eq!(
            host.bridge.native_prompt_state(prompt_id),
            Some(&("Wave Hello".to_string(), true, true, Some(player)))
        );

        assert!(host.guarded_tick(2));
        assert_eq!(host.bridge.active_native_prompt_count(), 1);
        assert_eq!(
            host.bridge.native_prompt_state(prompt_id),
            Some(&("Wave Hello".to_string(), true, false, Some(player)))
        );

        assert!(host.guarded_tick(3));
        assert_eq!(host.bridge.active_native_prompt_count(), 0);
        assert!(host.bridge.native_prompt_state(prompt_id).is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn lua_inject_game_event_forwards_to_bridge_pipeline_and_sniffer() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_asi_inject_event_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        std::fs::write(
            tmp.join("inject_event.lua"),
            r#"
            function on_tick_1hz(ev)
                if ev.tick == 1 then
                    local p = host.get_player()
                    assert(host.inject_game_event("EVENT_SHOT_FIRED", {
                        source_actor = p,
                        pos = { x = 12.0, y = -3.0, z = 4.5 },
                        radius_m = 40.0,
                    }) == true)
                end
                return "handled"
            end
            "#,
        )
        .unwrap();

        let mut bridge = MockBridge::new(1.0);
        let player = bridge.spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_plugins_from_dir(&tmp).unwrap();

        assert!(host.guarded_tick(1));
        let injected = host.bridge.injected_events();
        assert_eq!(injected.len(), 1);
        assert_eq!(injected[0].0, joaat("EVENT_SHOT_FIRED"));
        assert_eq!(injected[0].1, Some(player));
        assert_eq!(injected[0].2, None);
        assert_eq!(injected[0].3, [12.0, -3.0, 4.5]);
        assert!((injected[0].4 - 40.0).abs() < 1e-5);
        assert_eq!(host.event_pipeline.stats().injected, 1);
        assert_eq!(host.sniffer_log.event_entries.len(), 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ipc_struct_probe_diff_and_new_dump_kinds_work_e2e() {
        use backlot_bridge::{encode_ipc_line, StudioIpcRequest, StudioIpcResponse};

        let tmp = std::env::temp_dir().join(format!(
            "backlot_asi_probe_and_dumps_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let logs_dir = tmp.join("logs");
        std::fs::create_dir_all(&logs_dir).unwrap();

        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        let base_addr = 0x7FF7_0010_0000u64;
        state
            .lock()
            .unwrap()
            .mock_probe_memory
            .insert(base_addr, vec![0u8; 32]);

        let cap_req = encode_ipc_line(&StudioIpcRequest::StructProbeCapture {
            label: "before".into(),
            base_addr,
            len: 32,
        })
        .unwrap();
        let cap_line = std::str::from_utf8(&cap_req).unwrap();
        let cap_resp: StudioIpcResponse =
            serde_json::from_str(dispatch_ipc_line(cap_line, &state).trim()).unwrap();
        assert!(matches!(
            cap_resp,
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));

        {
            let mut g = state.lock().unwrap();
            let buf = g.mock_probe_memory.get_mut(&base_addr).unwrap();
            buf[0x08..0x0C].copy_from_slice(&42.5f32.to_le_bytes());
            buf[0x14..0x18].copy_from_slice(&7u32.to_le_bytes());
        }

        let after_req = encode_ipc_line(&StudioIpcRequest::StructProbeCapture {
            label: "after".into(),
            base_addr,
            len: 32,
        })
        .unwrap();
        let after_resp: StudioIpcResponse = serde_json::from_str(
            dispatch_ipc_line(std::str::from_utf8(&after_req).unwrap(), &state).trim(),
        )
        .unwrap();
        assert!(matches!(
            after_resp,
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));

        let diff_req = encode_ipc_line(&StudioIpcRequest::StructProbeDiff {
            before_label: "before".into(),
            after_label: "after".into(),
        })
        .unwrap();
        let diff_line = std::str::from_utf8(&diff_req).unwrap();
        let diff_resp: StudioIpcResponse =
            serde_json::from_str(dispatch_ipc_line(diff_line, &state).trim()).unwrap();
        match diff_resp {
            StudioIpcResponse::StructProbeDiffResult { diffs, .. } => {
                assert!(diffs.iter().any(|d| {
                    d.offset == 0x08 && d.after_f32.is_some_and(|v| (v - 42.5).abs() < 1e-4)
                }));
                assert!(diffs.iter().any(|d| d.offset == 0x14 && d.after_u64 == 7));
            }
            other => panic!("expected StructProbeDiffResult, got {other:?}"),
        }

        let mut host = RuntimeHost::new(MockBridge::default(), &[]);
        host.sniffer_log
            .push_databinding(backlot_native::SniffedDatabindingEntry {
                op: "set_bool".into(),
                path: "backlot.sample.enabled".into(),
                alias: "Backlot Sample".into(),
                value_preview: "true".into(),
                tick: 5,
            });
        for kind in [DumpKind::Anchors, DumpKind::Databinding, DumpKind::Events] {
            let dump_req = encode_ipc_line(&StudioIpcRequest::TriggerDump { kind }).unwrap();
            let _ = dispatch_ipc_line(std::str::from_utf8(&dump_req).unwrap(), &state);
        }

        let results = host.process_ipc_dumps(&state, &logs_dir);
        assert_eq!(results.len(), 3);
        for (_, res) in results {
            let p = res.expect("dump file write must succeed");
            let parsed: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
            assert_eq!(parsed["schema_version"], 1);
        }
        let db_val: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(logs_dir.join("databinding_dump.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(db_val["databinding_entries"].as_array().unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn load_from_paths_reload_does_not_duplicate_loaded_plugins_or_hooks() {
        let base = std::env::temp_dir().join(format!(
            "backlot_asi_reload_no_dup_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let paths = BacklotPaths::resolve(base.join("game"), Some(base.join("data")));
        paths.ensure_dirs().unwrap();

        let plugin_dir = paths.plugins_dir.join("tick_counter");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.toml"),
            r#"
id = "acme.tick_counter"
name = "Tick Counter"
version = "0.1.0"
entry = "plugin.lua"
"#,
        )
        .unwrap();
        std::fs::write(
            plugin_dir.join("plugin.lua"),
            r#"
            function on_tick_1hz(ev)
                return "pass_through"
            end
            "#,
        )
        .unwrap();

        let mut host = RuntimeHost::new(MockBridge::default(), &[]);
        host.load_from_paths(&paths, 1).unwrap();
        host.load_from_paths(&paths, 2).unwrap();

        assert_eq!(host.loaded_plugins.len(), 1);
        let ev = HookEvent::new(HookKind::OnTick1Hz, 3, 0, 0, pack_delta_us(1.0));
        host.dispatch_hook_into(&ev, false).unwrap();
        let stats = host.hooks.hook_profiler_snapshot_for_kind(HookKind::OnTick1Hz);
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].call_count, 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn set_garment_state_resolves_rule_from_loaded_garment_registry() {
        let manifest_toml = r#"
schema_version = 1

[pack]
id = "acme.garment-resolve"
name = "Garment Resolve Test"
version = "0.1.0"

[garment_states.casual_jacket]
slot = "outerwear"
worn_drawable_id = 5
worn_thickness_mm = 12.0

[garment_states.casual_jacket.open]
drawable_id = 12
texture_id = 3
thickness_mm = 8.5
exposes_flags = ["exposed_torso"]
"#;
        let pack = backlot_stage::parse_manifest_toml(manifest_toml).unwrap();
        let mut bridge = MockBridge::default();
        let actor = bridge.spawn_actor(
            42,
            backlot_bridge::TransformPod::IDENTITY,
            backlot_bridge::SkeletonMetrics::preset_average(),
            true,
        );

        let mut host = RuntimeHost::new(bridge, &[pack]);
        assert!(host.guarded_tick(1));
        host.pending_init_cmds.clear();

        host.apply_deferred_actions_into(
            vec![DeferredPluginAction::SetGarmentState {
                actor,
                slot: GarmentSlot::Outerwear.as_u8(),
                state: GarmentState::Open.as_u8(),
            }],
            10,
            false,
        );

        assert!(
            host.pending_init_cmds.iter().any(|cmd| matches!(
                cmd,
                SceneCommand::SetGarmentState {
                    actor: cmd_actor,
                    slot,
                    state,
                    drawable: 12,
                    texture: 3,
                    thickness_mm,
                } if *cmd_actor == actor
                    && *slot == GarmentSlot::Outerwear.as_u8()
                    && *state == GarmentState::Open.as_u8()
                    && (*thickness_mm - 8.5).abs() < 1e-4
            )),
            "expected resolved drawable=12, texture=3, thickness_mm=8.5, got {:?}",
            host.pending_init_cmds
        );
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let target = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir_recursive(&path, &target);
            } else {
                std::fs::copy(&path, &target).unwrap();
            }
        }
    }

    #[test]
    fn phase1_pocs_load_together_hot_reload_render_overlay_and_enforce_online_gate() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_phase1_pocs_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let poc_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs");

        copy_dir_recursive(
            &poc_root.join("freecam/packs/backlot.poc.freecam"),
            &game_root.join("Backlot/packs/backlot.poc.freecam"),
        );
        copy_dir_recursive(
            &poc_root.join("floss-emote/packs/backlot.poc.floss"),
            &game_root.join("Backlot/packs/backlot.poc.floss"),
        );
        for (src, dst) in [
            ("freecam/plugins/freecam", "freecam"),
            ("floss-emote/plugins/floss-emote", "floss-emote"),
            ("gameplay-sandbox/plugins/gameplay-sandbox", "gameplay-sandbox"),
        ] {
            copy_dir_recursive(
                &poc_root.join(src),
                &game_root.join("Backlot/plugins").join(dst),
            );
        }

        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            backlot_bridge::SkeletonMetrics::preset_average(),
            true,
        );

        let mut session = LiveBootstrapSession::start(
            bridge,
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        assert_eq!(session.profile.game_id, "rdr2_testbed");
        assert_eq!(session.host.loaded_pack_count(), 2);
        assert_eq!(session.host.loaded_plugin_count(), 3);
        assert!(!session.host.bclip_library.is_empty());

        // Drain any stale key events before stepping.
        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut stale_keys = Vec::new();
        backlot_native::global_overlay_queue().drain_keys(128, &mut stale_keys);

        // Warmup tick populates main_snapshot.player_handle & HookQueryState before hotkey triggers.
        session.step_once();

        // Trigger F2 (Freecam PoC) + F8 (Sandbox Quick Cash PoC) via WndProc overlay key ring.
        assert!(backlot_native::global_overlay_queue().push_key(
            backlot_native::OverlayKeyEvent::key(0x73, true, false)
        ));
        assert!(backlot_native::global_overlay_queue().push_key(
            backlot_native::OverlayKeyEvent::key(0x71, true, false)
        ));
        assert!(backlot_native::global_overlay_queue().push_key(
            backlot_native::OverlayKeyEvent::key(0x77, true, false)
        ));

        for _ in 0..4 {
            session.step_once();
        }
        assert!(!session.is_halted_by_safety_gate());
        assert!(
            session.host.runner.active_count() >= 1,
            "expected PoC scene active after hotkey trigger"
        );

        // Verify DX12 OverlayDrawList + 3D projection + wait-free queue consumption.
        let cam = backlot_native::CameraProjection::from_pose(
            [0.0, -5.0, 2.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            60.0,
            1280,
            720,
        );
        let draw_3d = session.host.build_overlay_draw_list(4, Some(&cam), 1280, 720);
        assert!(
            draw_3d
                .commands
                .iter()
                .any(|c| matches!(c, backlot_native::OverlayCommand::Line2D { .. })),
            "expected projected 3D actor wireframe lines in overlay draw list"
        );
        #[cfg(feature = "menu")]
        {
            assert!(session.host.menu_host.is_open());
            assert!(session.host.menu_host.tab_count() >= 3);
            assert!(draw_3d
                .commands
                .iter()
                .any(|c| matches!(c, backlot_native::OverlayCommand::FilledRect { .. })));
        }
        let rgba = backlot_native::rasterize_draw_list_rgba(&draw_3d, 320, 180);
        assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0));

        // Verify Floss Emote trigger (F7) & hot-reload preserve plugin count without duplication.
        assert!(backlot_native::global_overlay_queue().push_key(
            backlot_native::OverlayKeyEvent::key(0x76, true, false)
        ));
        session.step_once();

        let _ = session.host.swap_packs(&[], 10);
        assert_eq!(session.host.loaded_plugin_count(), 3);
        let _ = player;

        // Flip Online network flag -> continuous safety gate must halt runtime immediately,
        // and must not send a single command to the game while doing so.
        assert!(session.safety_gate().is_confirmed());
        let executed_before_trip = session.host.bridge.executed_command_total;
        assert!(executed_before_trip > 0, "the PoC scene should have issued commands");
        session.host.bridge.online_session_active = true;
        session.step_once();
        assert!(session.is_halted_by_safety_gate());
        assert!(session.safety_gate().is_tripped());
        assert_eq!(session.host.runner.active_count(), 0);
        assert_eq!(
            session.host.bridge.executed_command_total, executed_before_trip,
            "a gate trip must discard queued commands, not execute them"
        );
        if let Some(ipc) = &session.ipc {
            assert!(!ipc.state().lock().unwrap().status.single_player_safe);
        }
        // Going back to single-player answers does not un-latch the gate.
        session.host.bridge.online_session_active = false;
        session.step_once();
        assert!(session.safety_gate().is_tripped());
        let halted_tick = session.tick;
        session.step_once();
        assert_eq!(
            session.tick, halted_tick,
            "halted session must not advance simulation ticks"
        );

        session.shutdown();
        let log_contents = std::fs::read_to_string(data_root.join("logs/backlot.log")).unwrap();
        assert!(log_contents.contains("safety gate tripped"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tonic_care_poc_end_to_end_aligns_spawns_prop_deforms_soft_tissue_and_cleans_up() {
        use backlot_bridge::{resolve_bone_id, StreamResourceKind};

        let quat_rot_neg_y = |q: [f32; 4]| -> [f32; 3] {
            let [x, y, z, w] = q;
            [
                2.0 * (w * z - x * y),
                -1.0 + 2.0 * (x * x + z * z),
                -2.0 * (w * x + y * z),
            ]
        };

        let tmp = std::env::temp_dir().join(format!(
            "backlot_tonic_care_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let poc_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs");

        copy_dir_recursive(
            &poc_root.join("tonic-care/packs/backlot.poc.tonic-care"),
            &game_root.join("Backlot/packs/backlot.poc.tonic-care"),
        );
        copy_dir_recursive(
            &poc_root.join("tonic-care/plugins/tonic-care"),
            &game_root.join("Backlot/plugins/tonic-care"),
        );

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let player = bridge.spawn_actor(
            101,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        // Place NPC ~1.7 m away and turned 90 deg sideways to exercise Stage-1 approach
        // + smooth C^2 Stage-2 face-to-face alignment.
        let s45 = std::f32::consts::FRAC_1_SQRT_2;
        let target = bridge.spawn_actor(
            202,
            TransformPod {
                position: [1.1, -1.3, 0.0],
                rotation: [0.0, 0.0, s45, s45],
            },
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut session = LiveBootstrapSession::start(
            bridge,
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        assert_eq!(session.profile.game_id, "rdr2_testbed");
        assert_eq!(session.host.loaded_pack_count(), 1);
        assert_eq!(session.host.loaded_plugin_count(), 1);
        assert_eq!(session.host.bclip_library.len(), 2);

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut stale_keys = Vec::new();
        backlot_native::global_overlay_queue().drain_keys(128, &mut stale_keys);

        // Warmup tick flushes RegisterPropNames and populates snapshot state.
        session.step_once();
        assert_eq!(
            session.host.bridge.stream_ledger().name(
                StreamResourceKind::Model,
                hash_canonical_str("p_bottlemedicine01x"),
            ),
            Some("p_bottlemedicine01x"),
            "pack prop `p_bottlemedicine01x` must be registered with bridge on startup"
        );

        // Press F11 (0x7A) to trigger Frontier Tonic Care.
        assert!(backlot_native::global_overlay_queue().push_key(
            backlot_native::OverlayKeyEvent::key(0x7A, true, false)
        ));

        let l_calf_id = resolve_bone_id("SKEL_L_Calf");
        let r_calf_id = resolve_bone_id("SKEL_R_Calf");
        let jaw_id = resolve_bone_id("@role:face.jaw");
        let cheek_ids = [
            resolve_bone_id("@role:face.cheek_l"),
            resolve_bone_id("@role:face.cheek_r"),
            resolve_bone_id("@role:face.cheek_lower_l"),
            resolve_bone_id("@role:face.cheek_lower_r"),
            resolve_bone_id("@role:face.cheek_inner_l"),
            resolve_bone_id("@role:face.cheek_inner_r"),
            resolve_bone_id("@role:face.cheek_outer_l"),
            resolve_bone_id("@role:face.cheek_outer_r"),
            resolve_bone_id("@role:face.masseter_l"),
            resolve_bone_id("@role:face.masseter_r"),
        ];
        let lip_lo_id = resolve_bone_id("@role:face.lip_lower");
        let lip_hi_id = resolve_bone_id("@role:face.lip_upper");

        let mut scene_started = false;
        let mut saw_prop_attached = false;
        let mut saw_face_to_face = false;
        let mut min_target_knee_z = f32::INFINITY;
        let mut min_player_knee_z = f32::INFINITY;
        let mut max_jaw_angle_deg = 0.0_f32;
        let mut max_cheek_disp_mm = 0.0_f32;
        let mut saw_lip_lower = false;
        let mut saw_lip_upper = false;
        let mut saw_six_dof_effector = false;

        // Run through Stage-1 approach + Stage-2 alignment + full 4 s feeding cycle (360 ticks = 6 s).
        for _ in 0..360 {
            session.step_once();
            if session.host.runner.active_count() == 1 {
                scene_started = true;
            }
            if session.host.bridge.active_prop_count() >= 1 {
                saw_prop_attached = true;
            }
            if let (Some(p_root), Some(t_root)) = (
                session.host.bridge.actor_root(player),
                session.host.bridge.actor_root(target),
            ) {
                let dx = t_root.position[0] - p_root.position[0];
                let dy = t_root.position[1] - p_root.position[1];
                let horiz = (dx * dx + dy * dy).sqrt();
                let p_fwd = quat_rot_neg_y(p_root.rotation);
                let t_fwd = quat_rot_neg_y(t_root.rotation);
                let dot = p_fwd[0] * t_fwd[0] + p_fwd[1] * t_fwd[1] + p_fwd[2] * t_fwd[2];
                if (0.50..=0.75).contains(&horiz) && dot < -0.95 {
                    saw_face_to_face = true;
                }
            }
            if let Some(bones) = session.host.bridge.actor_bones(target) {
                for &(bid, tf) in bones {
                    if bid == l_calf_id || bid == r_calf_id {
                        min_target_knee_z = min_target_knee_z.min(tf.position[2]);
                    }
                }
            }
            if let Some(bones) = session.host.bridge.actor_bones(player) {
                for &(bid, tf) in bones {
                    if bid == l_calf_id || bid == r_calf_id {
                        min_player_knee_z = min_player_knee_z.min(tf.position[2]);
                    }
                }
            }
            if let Some(effs) = session.host.bridge.actor_six_dof_effectors(player) {
                if !effs.is_empty() {
                    saw_six_dof_effector = true;
                }
            }
            if let Some(layers) = session.host.bridge.actor_pose_override_layers(target) {
                for (_, w, overrides) in layers.values() {
                    if *w <= 1e-4 {
                        continue;
                    }
                    for ov in overrides {
                        let ew = ov.weight * *w;
                        if ew <= 1e-4 {
                            continue;
                        }
                        if ov.bone_id == jaw_id {
                            assert!(
                                ov.local_scale.is_none(),
                                "facial jaw override must enforce unity scale invariant"
                            );
                            if let Some(q) = ov.local_rotation {
                                let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3])
                                    .sqrt()
                                    .max(1e-8);
                                let deg = 2.0 * (q[3] / n).abs().clamp(0.0, 1.0).acos().to_degrees()
                                    * ew;
                                max_jaw_angle_deg = max_jaw_angle_deg.max(deg);
                            }
                        } else if cheek_ids.contains(&ov.bone_id) {
                            assert!(
                                ov.local_scale.is_none(),
                                "facial cheek/masseter override must enforce unity scale invariant"
                            );
                            if let Some(t) = ov.local_translation {
                                let mm = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt()
                                    * 1000.0
                                    * ew;
                                max_cheek_disp_mm = max_cheek_disp_mm.max(mm);
                            }
                        } else if ov.bone_id == lip_lo_id {
                            assert!(
                                ov.local_scale.is_none(),
                                "facial lower lip override must enforce unity scale invariant"
                            );
                            if ov.local_translation.is_some() || ov.local_rotation.is_some() {
                                saw_lip_lower = true;
                            }
                        } else if ov.bone_id == lip_hi_id
                            && (ov.local_translation.is_some() || ov.local_rotation.is_some())
                        {
                            assert!(
                                ov.local_scale.is_none(),
                                "facial upper lip override must enforce unity scale invariant"
                            );
                            saw_lip_upper = true;
                        }
                    }
                }
            }
        }

        assert!(scene_started, "F11 must trigger tonic_care_feed");
        assert!(
            saw_prop_attached,
            "tonic_care_feed must attach spawned prop `p_bottlemedicine01x` to Arthur's right hand"
        );
        assert!(
            saw_face_to_face,
            "Stage-2 PairAlignBlend must smoothly orient both actors face-to-face at ~0.62 m"
        );
        assert!(
            min_target_knee_z < 0.22,
            "target NPC must kneel onto both knees (observed min_target_knee_z={min_target_knee_z:.3}m)"
        );
        assert!(
            min_player_knee_z > 0.38,
            "standing Arthur must remain upright on both feet (observed min_player_knee_z={min_player_knee_z:.3}m)"
        );
        assert!(
            saw_six_dof_effector,
            "bottle-to-mouth corridor must emit active 6-DoF effector telemetry"
        );
        assert!(
            max_jaw_angle_deg > 10.0,
            "corridor mouth insertion must drive @role:face.jaw opening (observed {max_jaw_angle_deg:.2} deg)"
        );
        assert!(
            max_cheek_disp_mm > 0.4 && max_cheek_disp_mm <= 6.0,
            "corridor mouth insertion must drive distributed @role:face.cheek/masseter displacement in (0.4, 6.0] mm (observed {max_cheek_disp_mm:.2} mm)"
        );
        assert!(saw_lip_lower && saw_lip_upper, "lips must deform during insertion");

        // Press F11 (0x7A) again -> graceful blend-out + zero-leak prop/AI/collision cleanup.
        assert!(backlot_native::global_overlay_queue().push_key(
            backlot_native::OverlayKeyEvent::key(0x7A, true, false)
        ));
        for _ in 0..60 {
            session.step_once();
        }
        assert_eq!(
            session.host.runner.active_count(),
            0,
            "second F11 must stop tonic_care_feed cleanly"
        );
        assert_eq!(
            session.host.bridge.active_prop_count(),
            0,
            "stopping scene must detach & delete spawned tonic bottle with zero leaks"
        );
        assert_eq!(session.host.bridge.active_collision_suppressions(), 0);
        assert_eq!(session.host.bridge.ai_locked_count(), 0);

        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cow_cast_mutations_are_visible_same_tick_without_blocking_and_converge() {
        use backlot_stage::ActorContextView;

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let player = bridge.spawn_actor(
            909,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = RuntimeHost::new(bridge, &[]);
        assert!(host.guarded_tick(1));

        let opaque = pack_opaque_handle(player.raw, player.gen);
        let meter_id = host.set_cast_custom_meter(
            909,
            "cow:test_meter",
            CustomMeterState {
                value: 0.85,
                decay_per_sec: 0.0,
                min: 0.0,
                max: 1.0,
            },
        );
        host.apply_deferred_actions_into(
            vec![
                DeferredPluginAction::AddStatusTag {
                    actor_handle: opaque,
                    tag: "cow:tag".to_string(),
                    duration_sec: None,
                },
                DeferredPluginAction::SetPluginData {
                    plugin_id: "cow.plugin".to_string(),
                    key: "k".to_string(),
                    value: "v1".to_string(),
                },
            ],
            1,
            false,
        );

        // Immediately visible before any flush_cast_worker() or next tick!
        assert_eq!(
            host.cached_cast_view
                .custom_meter(player, meter_id)
                .map(|v| (v - 0.85).abs() < 1e-5),
            Some(true)
        );
        assert!(host
            .cached_cast_view
            .has_status_tag(player, hash_canonical_str("cow:tag")));
        assert_eq!(
            host.cached_cast_view
                .plugin_data()
                .get("cow.plugin")
                .and_then(|m| m.get("k"))
                .map(String::as_str),
            Some("v1")
        );

        // Even while running more ticks, stale worker view never regresses optimistic CoW state,
        // and flushing converges cleanly to sidecar persistence.
        assert!(host.guarded_tick(2));
        host.flush_cast_worker();
        assert_eq!(
            host.cached_cast_view
                .plugin_data()
                .get("cow.plugin")
                .and_then(|m| m.get("k"))
                .map(String::as_str),
            Some("v1")
        );
        let sidecar = std::env::temp_dir().join("backlot_cow_test_sidecar.json");
        let _ = std::fs::remove_file(&sidecar);
        let env = host.save_cast_sidecar(&sidecar, 1).unwrap();
        assert_eq!(
            env.payload
                .plugin_data
                .get("cow.plugin")
                .and_then(|m| m.get("k"))
                .map(String::as_str),
            Some("v1")
        );
        let _ = std::fs::remove_file(&sidecar);
    }

    #[cfg(feature = "menu")]
    #[test]
    fn menu_navigation_databinding_suppression_grace_and_clear_owner_work_together() {
        use backlot_menu::{MenuItem, MenuTab, MenuValue};

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let _player = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = RuntimeHost::new(bridge, &[]);

        let owner = 0xD00D_u64;
        let tab_h = hash_canonical_str("test.tab");
        let tog_h = hash_canonical_str("test.tog");
        host.menu_host
            .register_tab(MenuTab {
                id_hash: tab_h,
                owner_id: owner,
                title: "Unified Tab".into(),
                priority: 10,
            })
            .unwrap();
        host.menu_host
            .register_item(MenuItem {
                id_hash: tog_h,
                tab_id_hash: tab_h,
                owner_id: owner,
                label: "Godmode".into(),
                value: MenuValue::Toggle(false),
                priority: 10,
            })
            .unwrap();
        host.menu_host.set_open(true);
        assert!(host.guarded_tick(1));

        // Initial databinding rebuild emitted!
        assert!(!host.bridge.databinding_log().is_empty());
        // Suppression active while drawer is open!
        assert_eq!(
            host.bridge.last_control_suppression(),
            Some((true, Vec::new())).as_ref()
        );

        // Interactive cursor activate toggles item!
        assert!(host.ui_ctrl.drawer.activate(&mut host.menu_host));
        assert_eq!(host.menu_host.get_toggle(tog_h), Some(true));

        // Draw list contains cursor indicator `> Godmode`!
        let dl = host.build_overlay_draw_list(1, None, 1280, 720);
        assert!(dl.commands.iter().any(|c| matches!(
            c,
            backlot_native::OverlayCommand::Text { text, .. } if text.contains("> Godmode")
        )));

        // Close drawer -> 200ms post-close grace keeps suppressing for initial ticks, then clears cleanly!
        host.menu_host.set_open(false);
        assert!(host.guarded_tick(2));
        assert_eq!(
            host.bridge.last_control_suppression(),
            Some((true, Vec::new())).as_ref()
        );
        for t in 3..=25 {
            assert!(host.guarded_tick(t));
        }
        assert_eq!(
            host.bridge.last_control_suppression(),
            Some((false, Vec::new())).as_ref()
        );

        // Owner clear removes menu tab/items cleanly.
        host.menu_host.clear_owner(owner);
        assert_eq!(host.menu_host.tab_count(), 0);
        assert_eq!(host.menu_host.item_count(), 0);
        assert!(ExternalMenuAsiClient::try_connect_loaded().is_none());
    }

    #[test]
    fn runtime_host_direct_play_clip_loads_loose_clips_and_preempts_cleanly() {
        let tmp = std::env::temp_dir().join("backlot_m25_direct_clip_test");
        let _ = std::fs::remove_dir_all(&tmp);
        let paths = BacklotPaths::resolve(&tmp, Some(tmp.join("data")));
        std::fs::create_dir_all(paths.backlot_root.join("clips")).unwrap();
        std::fs::create_dir_all(&paths.user_dir).unwrap();
        std::fs::create_dir_all(&paths.packs_dir).unwrap();
        std::fs::create_dir_all(&paths.plugins_dir).unwrap();

        let clip = backlot_stage::Bclip {
            header: backlot_stage::BclipHeader {
                version: backlot_stage::BCLIP_VERSION,
                flags: backlot_stage::BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 50,
                clip_id_hash: hash_canonical_str("clips/floss_loose.bclip"),
            },
            tracks: vec![backlot_stage::BclipTrack {
                bone_id: backlot_bridge::bones::SKEL_SPINE3,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.15]]),
                rotations: None,
            }],
            root_motion: None,
            markers: Vec::new(),
        };
        std::fs::write(
            paths.backlot_root.join("clips/floss_loose.bclip"),
            clip.to_bytes(),
        )
        .unwrap();

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let player = bridge.spawn_actor(
            123,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_from_paths(&paths, 1).unwrap();
        assert!(host.bclip_library.resolve("floss_loose").is_some());

        host.play_clip(
            player,
            "floss_loose",
            DirectClipOptions {
                looping: Some(true),
                blend_in_sec: 0.0,
                ..DirectClipOptions::default()
            },
        )
        .unwrap();
        assert!(host.is_playing_clip(player, Some("floss_loose")));
        assert!(host.guarded_tick(2));
        assert!(host.bridge.last_pose_overrides(player).is_some());

        // Teardown for save/load cleans up direct clip smoothly.
        let _ = host.prepare_for_save_or_load(3);
        assert!(!host.is_playing_clip(player, None));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn v09_rpc_custom_event_payload_mutable_hooks_lifecycle_prompts_and_lua_play_clip() {
        let tmp = std::env::temp_dir().join("backlot_m26_v09_e2e_test");
        let _ = std::fs::remove_dir_all(&tmp);
        let paths = BacklotPaths::resolve(&tmp, Some(tmp.join("data")));
        std::fs::create_dir_all(paths.backlot_root.join("clips")).unwrap();
        std::fs::create_dir_all(&paths.user_dir).unwrap();
        std::fs::create_dir_all(&paths.packs_dir).unwrap();
        std::fs::create_dir_all(&paths.plugins_dir).unwrap();

        let clip = backlot_stage::Bclip {
            header: backlot_stage::BclipHeader {
                version: backlot_stage::BCLIP_VERSION,
                flags: backlot_stage::BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 50,
                clip_id_hash: hash_canonical_str("clips/floss_sdk.bclip"),
            },
            tracks: vec![backlot_stage::BclipTrack {
                bone_id: backlot_bridge::bones::SKEL_SPINE3,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.2]]),
                rotations: None,
            }],
            root_motion: None,
            markers: Vec::new(),
        };
        std::fs::write(
            paths.backlot_root.join("clips/floss_sdk.bclip"),
            clip.to_bytes(),
        )
        .unwrap();

        let p_alpha = paths.plugins_dir.join("alpha");
        let p_beta = paths.plugins_dir.join("beta");
        std::fs::create_dir_all(&p_alpha).unwrap();
        std::fs::create_dir_all(&p_beta).unwrap();
        std::fs::write(
            p_alpha.join("plugin.toml"),
            r#"
id = "acme.alpha"
name = "Alpha"
version = "0.1.0"
entry = "plugin.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            p_alpha.join("plugin.lua"),
            r#"
host.export("scale_damage", function(payload)
    local v = tonumber(payload) or 1.0
    return tostring(v * 0.5)
end)

host.export("cycle", function(payload)
    local ok, res, status = host.call_export("acme.beta", "ping_alpha", payload)
    return tostring(ok) .. ":" .. tostring(status)
end)

function on_custom_event(ev)
    if ev.payload_hash == host.intern("secret_payload") then
        host.set_save_data("saw_payload", "yes")
    end
    return "pass_through"
end

function on_prompt_selected(ev)
    if ev.param_hash == 7777 then
        host.set_save_data("saw_prompt", "yes")
    end
    return "pass_through"
end
"#,
        )
        .unwrap();

        std::fs::write(
            p_beta.join("plugin.toml"),
            r#"
id = "acme.beta"
name = "Beta"
version = "0.1.0"
entry = "plugin.lua"
kind = "lua"
dependencies = ["acme.alpha"]
"#,
        )
        .unwrap();
        std::fs::write(
            p_beta.join("plugin.lua"),
            r#"
local spawned_count = 0
local despawned_count = 0

host.export("ping_alpha", function(payload)
    return "ok:" .. tostring(payload)
end)

function on_entity_created(ev)
    spawned_count = spawned_count + 1
    host.set_save_data("spawned_count", tostring(spawned_count))
    return "pass_through"
end

function on_entity_removed(ev)
    despawned_count = despawned_count + 1
    host.set_save_data("despawned_count", tostring(despawned_count))
    return "pass_through"
end

function on_actor_damaged(ev)
    local ok, scaled_str = host.call_export("acme.alpha", "scale_damage", tostring(ev.amount))
    if ok then
        ev.amount = tonumber(scaled_str) or ev.amount
    end
    local ok_cyc, res_cyc = host.call_export("acme.alpha", "cycle", "x")
    if ok_cyc and res_cyc == "false:busy" then
        host.set_save_data("cycle_busy_verified", "yes")
    end
    return "modify"
end

function on_shocking_event(ev)
    if ev.event_type_hash == 0xDEAD then
        return "cancel"
    end
    return "allow"
end

function on_tick_1hz(ev)
    local player = host.get_player()
    if player and not host.is_playing_clip(player, "floss_sdk") then
        host.play_clip(player, "floss_sdk", { looping = true, blend_in_sec = 0.0 })
        host.emit_event("topic:alpha", player, "secret_payload")
    end
    return "pass_through"
end
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let player = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let npc = bridge.spawn_actor(
            2,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );
        bridge.push_inbound_event(InterceptedGameEvent {
            tick: 1,
            source: EventSource::DamagePipeline,
            event_type_hash: 0x1111,
            source_actor: Some(npc),
            target_actor: Some(player),
            world_pos: [0.0; 3],
            radius_m: 0.0,
            payload_u64: u64::from(40.0f32.to_bits()),
        });
        bridge.push_inbound_event(InterceptedGameEvent {
            tick: 1,
            source: EventSource::ShockingEventsAddEvent,
            event_type_hash: 0xDEAD,
            source_actor: Some(npc),
            target_actor: Some(player),
            world_pos: [1.0, 2.0, 3.0],
            radius_m: 15.0,
            payload_u64: 0,
        });
        bridge.trigger_prompt_completed(7777);

        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_from_paths(&paths, 0).unwrap();
        assert!(host.rpc.has_export(
            hash_canonical_str("acme.alpha"),
            hash_canonical_str("scale_damage")
        ));

        // Tick 1: spawns both actors, evaluates DamagePipeline (rewritten to 20.0) & Shocking (dropped),
        // fires OnPromptSelected(7777), and runs 1Hz (play_clip + emit_event with secret_payload).
        assert!(host.guarded_tick(1));
        assert_eq!(host.last_evaluated_events().len(), 1);
        let kept = &host.last_evaluated_events()[0];
        assert_eq!(kept.source, EventSource::DamagePipeline);
        assert!((f32::from_bits(kept.payload_u64 as u32) - 20.0).abs() < 1e-4);

        // Wait one worker barrier so async SetPluginData commits reflect before reading CastReadView.
        host.prepare_for_save_or_load(2);
        // After prepare_for_save_or_load, despawn npc and check tick 3 triggers OnEntityRemoved.
        assert!(host.bridge.despawn_actor(npc));
        assert!(host.guarded_tick(3));
        host.save_cast_sidecar(&paths.saves_dir.join("test_v09.bin"), 1)
            .unwrap();
        let pdata = host.cached_cast_view.plugin_data();
        assert_eq!(
            pdata
                .get("acme.alpha")
                .and_then(|m| m.get("saw_payload"))
                .map(String::as_str),
            Some("yes")
        );
        assert_eq!(
            pdata
                .get("acme.alpha")
                .and_then(|m| m.get("saw_prompt"))
                .map(String::as_str),
            Some("yes")
        );
        assert_eq!(
            pdata
                .get("acme.beta")
                .and_then(|m| m.get("spawned_count"))
                .map(String::as_str),
            Some("2")
        );
        assert_eq!(
            pdata
                .get("acme.beta")
                .and_then(|m| m.get("despawned_count"))
                .map(String::as_str),
            Some("1")
        );
        assert_eq!(
            pdata
                .get("acme.beta")
                .and_then(|m| m.get("cycle_busy_verified"))
                .map(String::as_str),
            Some("yes")
        );

        // RAII plugin unload clears RPC registry exports.
        host.unload_loaded_plugins();
        assert!(!host.rpc.has_export(
            hash_canonical_str("acme.alpha"),
            hash_canonical_str("scale_damage")
        ));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn live_session_logs_quarantine_load_errors_hotkey_conflicts_and_lua_tracebacks() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_runtime_diag_logs_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let paths = BacklotPaths::resolve(&game_root, Some(data_root.clone()));
        paths.ensure_dirs().unwrap();

        // 1. Quarantined broken pack.
        let bad_pack = paths.packs_dir.join("broken_pack");
        std::fs::create_dir_all(&bad_pack).unwrap();
        std::fs::write(bad_pack.join("manifest.toml"), "not valid toml = [[[").unwrap();

        // 2. Broken plugin (syntax error) -> logged by plugin_loader.
        let bad_plugin = paths.plugins_dir.join("00_broken");
        std::fs::create_dir_all(&bad_plugin).unwrap();
        std::fs::write(
            bad_plugin.join("plugin.toml"),
            "id = \"acme.broken\"\nname = \"Broken\"\nentry = \"plugin.lua\"\nkind = \"lua\"\n",
        )
        .unwrap();
        std::fs::write(bad_plugin.join("plugin.lua"), "function invalid(").unwrap();

        // 3 & 4. Healthy Lua plugins: hotkey conflict + host.log + runtime traceback + breaker trip.
        let alpha = paths.plugins_dir.join("01_alpha");
        let beta = paths.plugins_dir.join("02_beta");
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::create_dir_all(&beta).unwrap();
        std::fs::write(
            alpha.join("plugin.toml"),
            "id = \"acme.alpha_log\"\nname = \"Alpha Log\"\nentry = \"plugin.lua\"\nkind = \"lua\"\n",
        )
        .unwrap();
        std::fs::write(
            alpha.join("plugin.lua"),
            r#"
host.log("info", "alpha top-level init ok")
host.register_hotkey("acme.alpha.hk", "Shared Key", 0x4C, {}, false)
function on_tick_1hz(ev)
    host.log("warn", "alpha inside hook before traceback")
    error("exploded_in_alpha_hook")
end
"#,
        )
        .unwrap();
        std::fs::write(
            beta.join("plugin.toml"),
            "id = \"acme.beta_hk\"\nname = \"Beta Hk\"\nentry = \"plugin.lua\"\nkind = \"lua\"\n",
        )
        .unwrap();
        std::fs::write(
            beta.join("plugin.lua"),
            r#"
host.register_hotkey("acme.beta.hk", "Colliding Key", 0x4C, {}, false)
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            backlot_bridge::SkeletonMetrics::preset_average(),
            true,
        );
        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session =
            LiveBootstrapSession::start(bridge, &game_root, "RDR2.exe", 0, Some(data_root));
        assert_eq!(session.host.quarantined_packs.len(), 1);
        assert_eq!(session.host.plugin_load_failures().len(), 1);
        assert_eq!(session.host.hotkey_conflicts().len(), 1);

        // Advance past 3+ seconds of mock simulation time so `on_tick_1hz` fires 3 times and trips the breaker.
        for _ in 0..200 {
            session.step_once();
        }

        let log_path = paths.logs_dir.join("backlot.log");
        let log_txt = std::fs::read_to_string(&log_path).expect("read backlot.log");
        assert!(log_txt.contains("pack_loader"), "missing quarantine log:\n{log_txt}");
        assert!(log_txt.contains("plugin_loader"), "missing plugin_loader log:\n{log_txt}");
        assert!(log_txt.contains("hotkeys"), "missing hotkey conflict log:\n{log_txt}");
        assert!(
            log_txt.contains("alpha top-level init ok"),
            "missing top-level host.log:\n{log_txt}"
        );
        assert!(
            log_txt.contains("alpha inside hook before traceback"),
            "missing pre-error host.log:\n{log_txt}"
        );
        assert!(
            log_txt.contains("exploded_in_alpha_hook"),
            "missing Lua traceback error:\n{log_txt}"
        );
        assert!(
            log_txt.contains("circuit breaker tripped"),
            "missing circuit-breaker alert:\n{log_txt}"
        );

        let prof = session.host.hooks.profiler_snapshot();
        let alpha_stats = prof
            .iter()
            .find(|p| p.plugin_id == "acme.alpha_log")
            .expect("alpha profiler entry");
        assert!(alpha_stats
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("exploded_in_alpha_hook")));
        assert_eq!(alpha_stats.disabled_hooks, 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn phase3_part1_vfs_quest_schedule_and_gameplay_diff_e2e() {
        use backlot_bridge::mock::MockAiPackageTask;
        use backlot_bridge::StampedCommand;
        use backlot_cast::{
            AiPackageKind, DynamicAliasSpec, DynamicAliasStrategy, QuestActionSpec, QuestSpec,
            QuestStageSpec, QuestTransitionSpec, QuestTriggerKind, ScheduleWindow,
        };
        use backlot_stage::{EmergencyReleaseMask, LeaseScope};

        let tmp = std::env::temp_dir().join(format!(
            "backlot_p3p1_e2e_{}_{}",
            std::process::id(),
            9101
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("BacklotData");
        std::fs::create_dir_all(&game_root).unwrap();
        std::fs::write(game_root.join("RDR2.exe"), b"MZ").unwrap();

        let paths = BacklotPaths::resolve(&game_root, Some(data_root.clone()));
        paths.ensure_dirs().expect("ensure_dirs");
        let get_ev = |view: &CastReadView, key: &str| -> Option<String> {
            view.plugin_data()
                .get("test.events")
                .and_then(|m| m.get(key))
                .cloned()
        };

        // (a) VFS mount + RAGE XML meta patch + pool hints + BOS world swap pack.
        let pack_dir = paths.packs_dir.join("p3_pack");
        let vfs_file_dir = pack_dir.join("vfs/common/data");
        std::fs::create_dir_all(&vfs_file_dir).unwrap();
        std::fs::write(
            vfs_file_dir.join("catalog_sp.ymt"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<CDataFileMgr>
  <Items>
    <Item>
      <Name>vip_01</Name>
      <Health value="100" />
    </Item>
  </Items>
</CDataFileMgr>
"#,
        )
        .unwrap();
        std::fs::write(
            pack_dir.join("manifest.toml"),
            r#"
schema_version = 1

[pack]
id = "acme.p3-world"
name = "Phase 3 VFS Test Pack"
version = "0.1.0"
authors = ["Backlot Tests"]
min_framework_version = "0.1.0"

[[vfs_mounts]]
virtual_path = "common:/data/catalog_sp.ymt"
source_path = "vfs/common/data/catalog_sp.ymt"
priority = 10

[[meta_patches]]
id = "vip_hp_buff"
domain = "catalog_sp"
target_virtual_path = "common:/data/catalog_sp.ymt"
record_key = "vip_01"
ops = [{ op = "set_field", field = "Health", value = 250 }]

[[pool_hints]]
pool = "c_ped"
min_capacity = 512
add_entries = 128

[[world_swaps]]
id = "velvet_bench"
source_model = "prop_bench_01"
target_models = ["prop_bench_velvet"]
chance = 1.0
"#,
        )
        .unwrap();

        // (d) Lua plugin listening for gameplay diff, spatial zones, and quest events.
        let plug_dir = paths.plugins_dir.join("test_events");
        std::fs::create_dir_all(&plug_dir).unwrap();
        std::fs::write(
            plug_dir.join("plugin.toml"),
            "id = \"test.events\"\nname = \"Phase 3 Event Listener\"\nversion = \"0.1.0\"\nentry = \"plugin.lua\"\nkind = \"lua\"\n",
        )
        .unwrap();
        std::fs::write(
            plug_dir.join("plugin.lua"),
            r#"
local TOPICS = {
    zone_enter = host.intern("backlot:zone_enter"),
    zone_exit = host.intern("backlot:zone_exit"),
    entered_veh = host.intern("backlot:entered_vehicle"),
    left_veh = host.intern("backlot:left_vehicle"),
    weapon = host.intern("backlot:weapon_changed"),
    interior = host.intern("backlot:interior_changed"),
    died = host.intern("backlot:player_died"),
    quest_stage = host.intern("backlot:quest_stage_changed"),
    quest_rebind = host.intern("backlot:quest_alias_rebound"),
}
function on_custom_event(ev)
    for k, h in pairs(TOPICS) do
        if ev.param_hash == h then
            host.set_save_data("ev:" .. k, tostring(ev.payload_hash))
        end
    end
    return "pass_through"
end
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let vip = bridge.spawn_actor(
            1001,
            TransformPod {
                position: [2.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let sched_npc = bridge.spawn_actor(
            2002,
            TransformPod {
                position: [5.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let car = bridge.spawn_vehicle(
            0xABCD,
            hash_canonical_str("sedan"),
            TransformPod::IDENTITY,
            2,
        );
        bridge.set_time_of_day_sec(43_200);

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session =
            LiveBootstrapSession::start(bridge, &game_root, "RDR2.exe", 0, Some(data_root));
        assert!(
            session.host.quarantined_packs.is_empty(),
            "quarantined: {:?}",
            session.host.quarantined_packs
        );

        // Verify VFS patched XML + pool hints + BOS swap.
        let catalog_bytes = session
            .host
            .resolve_virtual_asset("common:/data/catalog_sp.ymt")
            .expect("vfs read")
            .expect("patched catalog exists");
        assert!(
            String::from_utf8_lossy(&catalog_bytes).contains("250"),
            "patched XML should reflect Health=250"
        );
        assert!(!session.host.pool_plan.to_gameconfig_patches().is_empty());
        let swap = session
            .host
            .resolve_world_swap("prop_bench_01", [1.0, 2.0, 0.0], None)
            .expect("world swap rule matched");
        assert_eq!(swap.target_model, "prop_bench_velvet");

        // Promote VIP into cast registry so base_signature survives outfit changes & despawns.
        let vip_sig = ActorSignature {
            archetype_hash: 0x1000,
            skeleton_hash: 0,
            outfit_hash: 1001 ^ 0x5A5A,
            wearables_bits: 0,
            alias: Some("club_vip".into()),
        };
        Arc::make_mut(&mut session.host.cached_cast_view).apply_promote_actor(
            1001,
            ActorTier::Vip,
            Some(vip_sig.clone()),
        );
        session
            .host
            .enqueue_cast_mutation(CastMutation::PromoteActorVip {
                actor_seed: 1001,
                tier: ActorTier::Vip,
                signature: Some(vip_sig.clone()),
            });
        session.host.flush_cast_worker();

        // Register spatial zone + persistent branching QuestSpec.
        session.host.register_spatial_zone(SpatialZoneSpec {
            id: "club_vip".into(),
            shape: SpatialZoneShape::Sphere {
                center: [20.0, 0.0, 0.0],
                radius_m: 5.0,
            },
        });
        let quest_spec = QuestSpec {
            id: "vip_escort".into(),
            title: "VIP Escort".into(),
            initial_stage: "meet".into(),
            aliases: vec![DynamicAliasSpec {
                id: "vip".into(),
                strategy: DynamicAliasStrategy::BySignature {
                    signature: vip_sig,
                },
                optional: false,
                allow_dead: false,
                rebind_on_despawn: true,
            }],
            stages: vec![
                QuestStageSpec {
                    id: "meet".into(),
                    terminal: false,
                    completed_status: false,
                    objectives: Vec::new(),
                    on_enter: vec![
                        QuestActionSpec::SetBlip {
                            blip_id: "vip_blip".into(),
                            target_alias: Some("vip".into()),
                            position: [2.0, 0.0, 0.0],
                            sprite: 1,
                            color: 3,
                            label: "VIP".into(),
                        },
                        QuestActionSpec::SetDoorLocked {
                            door_hash: 0xD001,
                            locked: true,
                        },
                    ],
                    on_exit: Vec::new(),
                    transitions: vec![QuestTransitionSpec {
                        to_stage: "inside".into(),
                        trigger: QuestTriggerKind::EnterZone {
                            zone_id: "club_vip".into(),
                        },
                        conditions: Vec::new(),
                    }],
                },
                QuestStageSpec {
                    id: "inside".into(),
                    terminal: true,
                    completed_status: true,
                    objectives: Vec::new(),
                    on_enter: vec![
                        QuestActionSpec::SetDoorLocked {
                            door_hash: 0xD001,
                            locked: false,
                        },
                        QuestActionSpec::RemoveBlip {
                            blip_id: "vip_blip".into(),
                        },
                    ],
                    on_exit: Vec::new(),
                    transitions: Vec::new(),
                },
            ],
        };
        session.host.register_quest(quest_spec.clone());
        assert!(session.host.start_quest("vip_escort", false));

        // Register 24h AI schedule (day Guard + night midnight-wraparound Sandbox).
        session.host.register_actor_schedule(ActorScheduleSpec {
            actor_seed: 2002,
            windows: vec![
                ScheduleWindow {
                    id: "day_guard".into(),
                    start_sec_of_day: 21_600,
                    end_sec_of_day: 79_200,
                    priority: 5,
                    package: AiPackageKind::Guard {
                        anchor_pos: [5.0, 0.0, 0.0],
                        radius_m: 6.0,
                        engage_hostiles: true,
                    },
                },
                ScheduleWindow {
                    id: "night_sandbox".into(),
                    start_sec_of_day: 79_200,
                    end_sec_of_day: 21_600,
                    priority: 10,
                    package: AiPackageKind::Sandbox {
                        anchor_pos: [5.0, 0.0, 0.0],
                        radius_m: 4.0,
                        scenario_tag: "WORLD_HUMAN_SMOKING".into(),
                    },
                },
            ],
        });

        // Tick 1 (noon, outside zone): zero false diff events; quest & day schedule activate.
        session.step_once();
        for ev_key in [
            "ev:zone_enter",
            "ev:zone_exit",
            "ev:entered_veh",
            "ev:left_veh",
            "ev:weapon",
            "ev:interior",
            "ev:died",
        ] {
            assert_eq!(
                get_ev(&session.host.cached_cast_view, ev_key),
                None,
                "unexpected tick-1 false positive for {ev_key}"
            );
        }
        let st1 = session.host.quest_state("vip_escort").expect("quest state");
        assert_eq!(st1.current_stage, "meet");
        assert_eq!(st1.aliases["vip"].live_handle, Some(vip));
        assert_eq!(st1.aliases["vip"].resolved_count, 1);
        assert!(session
            .host
            .bridge
            .active_blips()
            .contains_key(&hash_canonical_str("vip_blip")));
        assert_eq!(
            session.host.bridge.door_locks().get(&0xD001),
            Some(&true)
        );
        assert_eq!(
            session.host.schedules.active_window_id(2002),
            Some("day_guard")
        );
        assert!(matches!(
            session.host.bridge.active_ai_packages().get(&sched_npc),
            Some(MockAiPackageTask::GuardPosition { .. })
        ));

        // Nighttime switch -> night_sandbox, then FullBodyScene lease preemption & release resume.
        session.host.bridge.set_time_of_day_sec(82_800);
        session.step_once();
        assert_eq!(
            session.host.schedules.active_window_id(2002),
            Some("night_sandbox")
        );
        assert!(matches!(
            session.host.bridge.active_ai_packages().get(&sched_npc),
            Some(MockAiPackageTask::SandboxScenario { .. })
        ));

        let mut tmp_cmds = Vec::new();
        let lease_id = session
            .host
            .leases
            .acquire(
                sched_npc,
                hash_canonical_str("test.scene"),
                LeaseScope::FullBodyScene,
                50,
                None,
                EmergencyReleaseMask::empty(),
                &mut tmp_cmds,
            )
            .expect("scene lease acquired");
        session.step_once();
        assert_eq!(session.host.schedules.active_window_id(2002), None);
        assert!(session.host.leases.release(lease_id, &mut tmp_cmds));
        session.step_once();
        assert_eq!(
            session.host.schedules.active_window_id(2002),
            Some("night_sandbox")
        );

        // Despawn VIP and respawn with modified outfit -> DynamicAlias rebinds via base_signature.
        assert!(session.host.bridge.despawn_actor(vip));
        session.step_once();
        assert_eq!(
            session.host.quest_state("vip_escort").unwrap().aliases["vip"].live_handle,
            None
        );
        let vip2 = session.host.bridge.spawn_actor(
            1001,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            false,
        );
        assert!(session
            .host
            .bridge
            .set_actor_outfit_hash(vip2, 0x9999_AAAA));
        session.step_once();
        let st_rebound = session.host.quest_state("vip_escort").unwrap();
        assert_eq!(st_rebound.aliases["vip"].live_handle, Some(vip2));
        assert!(st_rebound.aliases["vip"].resolved_count >= 2);
        assert!(get_ev(&session.host.cached_cast_view, "ev:quest_rebind").is_some());

        // Move player into "club_vip" -> ZoneEntered + quest advances to "inside" + door unlocks + blip removed.
        session.host.bridge.execute_commands(
            900,
            &[StampedCommand {
                issued_tick: 900,
                command: SceneCommand::SetActorRootTransform {
                    actor: player,
                    position: [20.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    no_offset: true,
                },
            }],
        );
        session.step_once();
        let st_done = session.host.quest_state("vip_escort").unwrap();
        assert_eq!(st_done.current_stage, "inside");
        assert!(st_done.completed);
        assert_eq!(
            session.host.bridge.door_locks().get(&0xD001),
            Some(&false)
        );
        assert!(session.host.bridge.active_blips().is_empty());

        // Exit zone, enter/leave vehicle, weapon change, interior change, player death.
        session.host.bridge.execute_commands(
            901,
            &[StampedCommand {
                issued_tick: 901,
                command: SceneCommand::SetActorRootTransform {
                    actor: player,
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    no_offset: true,
                },
            }],
        );
        session.step_once();

        assert!(session
            .host
            .bridge
            .set_actor_vehicle_seat(player, Some((car, -1))));
        session.step_once();
        assert!(session.host.bridge.set_actor_vehicle_seat(player, None));
        session.step_once();

        session.host.bridge.set_actor_weapon(player, 0x1B06_D571);
        session.step_once();

        session.host.bridge.set_actor_interior(player, 42);
        session.step_once();

        assert!(session
            .host
            .bridge
            .set_actor_flags(player, ActorStateFlags::IS_PLAYER | ActorStateFlags::DEAD));
        session.step_once();

        for ev_key in [
            "ev:zone_enter",
            "ev:zone_exit",
            "ev:entered_veh",
            "ev:left_veh",
            "ev:weapon",
            "ev:interior",
            "ev:died",
            "ev:quest_stage",
            "ev:quest_rebind",
        ] {
            assert!(
                get_ev(&session.host.cached_cast_view, ev_key).is_some(),
                "missing Lua on_custom_event delivery for {ev_key}"
            );
        }

        // Save GTASIM1 sidecar and reload into a fresh RuntimeHost.
        let sidecar_path = tmp.join("save.gtasim");
        session
            .host
            .save_cast_sidecar(&sidecar_path, 0xCAFE_BEEF)
            .expect("save GTASIM1 sidecar");

        let mut restored = RuntimeHost::new(MockBridge::default(), &[]);
        restored
            .load_cast_sidecar(&sidecar_path)
            .expect("load GTASIM1 sidecar");
        restored.register_quest(quest_spec);
        let st_restored = restored
            .quest_state("vip_escort")
            .expect("restored quest state");
        assert_eq!(st_restored.current_stage, "inside");
        assert!(st_restored.completed);
        assert_eq!(
            restored.schedules.active_window_id(2002),
            Some("night_sandbox")
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn phase3_part2_audio_console_ask_text_and_mod_storage_e2e() {
        use backlot_sdk::{pack_opaque_handle, ModSettingsStore};

        let tmp = std::env::temp_dir().join(format!(
            "backlot_p3p2_e2e_{}_{}",
            std::process::id(),
            9202
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("BacklotData");
        std::fs::create_dir_all(&game_root).unwrap();
        std::fs::write(game_root.join("RDR2.exe"), b"MZ").unwrap();

        let paths = BacklotPaths::resolve(&game_root, Some(data_root.clone()));
        paths.ensure_dirs().expect("ensure_dirs");

        // 1. Pack with [[audio_overrides]], [[radio_stations]], and generated speech WAV.
        let pack_dir = paths.packs_dir.join("p3_audio");
        let audio_dir = pack_dir.join("audio");
        std::fs::create_dir_all(&audio_dir).unwrap();
        let speech_samples: Vec<f32> = (0..5_760)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                (2.0 * std::f32::consts::PI * 190.0 * t).sin() * 0.75
            })
            .collect();
        let wav_bytes = AudioClipBuffer::encode_wav_pcm16_mono(&speech_samples, 48_000);
        std::fs::write(audio_dir.join("npc_greet.wav"), &wav_bytes).unwrap();
        std::fs::write(
            pack_dir.join("manifest.toml"),
            r#"
schema_version = 1

[pack]
id = "acme.p3-audio"
name = "Phase 3 Audio Test Pack"
version = "0.1.0"
authors = ["Backlot Tests"]

[[audio_overrides]]
id = "friendly_greet_ovr"
target_sound_name = "GREETING_FRIENDLY"
replacement_paths = ["audio/npc_greet.wav"]
chance = 1.0
volume_scale = 1.1
bus = "voice"
enable_lipsync = true

[[radio_stations]]
id = "vice_wave"
display_name = "Vice Wave"
genre = "Synthwave"
frequency_mhz = 104.3
[[radio_stations.tracks]]
id = "t1"
title = "Sunset Run"
artist = "Neon"
source_path = "audio/npc_greet.wav"
duration_sec = 90.0
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        let _player = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let npc = bridge.spawn_actor(
            77,
            TransformPod {
                position: [2.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let npc_opaque = pack_opaque_handle(npc.raw, npc.gen);

        // 2. Lua plugin exercising m.command, m.console, m.ask_text, settings.*, mod file I/O, and audio/radio.
        let plug_dir = paths.plugins_dir.join("dx_audio");
        std::fs::create_dir_all(&plug_dir).unwrap();
        std::fs::write(
            plug_dir.join("plugin.toml"),
            "id = \"acme.dx-audio\"\nname = \"DX Audio Plugin\"\nversion = \"0.1.0\"\nentry = \"plugin.lua\"\nkind = \"lua\"\n",
        )
        .unwrap();
        std::fs::write(
            plug_dir.join("plugin.lua"),
            format!(
                r#"
m.command("wave_npc", "Greet NPC with voice and ask text")
m.console("dx_audio initialized")
settings.set("speech_gain", 1.25)
settings.set("enabled", true)
settings.save()
host.write_mod_file("notes/bio.txt", "Leonida voice mod")
assert(host.read_mod_file("notes/bio.txt") == "Leonida voice mod")

local CMD_WAVE = host.intern("backlot:console_cmd:wave_npc")
local PROMPT_DONE = host.intern("backlot:text_prompt_submitted")
local NPC_HANDLE = {npc_opaque}

function on_custom_event(ev)
    if ev.param_hash == CMD_WAVE then
        local vid = host.play_audio("GREETING_FRIENDLY", {{
            actor_handle = NPC_HANDLE,
            volume = 0.9,
        }})
        if vid > 0 then
            host.set_save_data("played_voice", tostring(vid))
        end
        host.set_radio_station("vice_wave")
        m.ask_text("reply_prompt", "What should Lucia say?", {{
            placeholder = "Type line...",
            max_len = 64,
        }})
        host.set_save_data("cmd_ran", "yes")
    elseif ev.param_hash == PROMPT_DONE then
        local txt = host.get_text_prompt_result("reply_prompt")
        if txt then
            host.set_save_data("prompt_reply", txt)
        end
    end
    return "pass_through"
end
"#
            ),
        )
        .unwrap();

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session =
            LiveBootstrapSession::start(bridge, &game_root, "RDR2.exe", 0, Some(data_root.clone()));
        assert!(
            session.host.quarantined_packs.is_empty(),
            "quarantined: {:?}",
            session.host.quarantined_packs
        );
        assert!(
            session.host.plugin_load_failures().is_empty(),
            "plugin failures: {:?}",
            session.host.plugin_load_failures()
        );

        session.step_once();

        // Check tab completion + initial console print + atomic settings.toml persistence.
        assert!(session
            .host
            .dev_console
            .complete_prefix("wa")
            .contains(&"wave_npc".to_string()));
        assert!(session
            .host
            .dev_console
            .lines()
            .iter()
            .any(|l| l.text.contains("dx_audio initialized")));

        let mut store = ModSettingsStore::open_for_plugin(
            &data_root.join("user/mods"),
            "acme.dx-audio",
        )
        .expect("open persisted mod settings");
        assert_eq!(store.get("enabled").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            store.get("speech_gain").and_then(|v| v.as_float()),
            Some(1.25)
        );
        assert_eq!(
            store.read_mod_file("notes/bio.txt").unwrap().as_deref(),
            Some("Leonida voice mod")
        );
        assert!(store.write_mod_file("../escape.txt", "bad").is_err());

        // Check all core console built-ins.
        for cmd in ["help", "mods", "quests", "vfs", "radio", "profile", "selftest", "audio"] {
            let res = session.host.execute_console_command(cmd, 5);
            assert!(res.ok, "built-in console command `{cmd}` failed: {:?}", res.lines);
        }

        // Dispatch plugin console command -> plays overridden WAV on NPC, tunes radio, opens ask_text.
        let custom_res = session.host.execute_console_command("wave_npc hello", 10);
        assert!(custom_res.ok, "custom command failed: {:?}", custom_res.lines);
        assert_eq!(
            session.host.radio.active_station_id(),
            Some("vice_wave")
        );
        assert!(session.host.text_prompts.is_open());

        // Advance a tick -> audio mixer renders PCM window and emits FACIAL_jaw pose overrides.
        session.step_once();
        let jaw_id = resolve_bone_id("FACIAL_jaw");
        let ovs = session
            .host
            .bridge
            .last_pose_overrides(npc)
            .expect("facial lipsync bone overrides emitted during speech");
        assert!(ovs.iter().any(|o| o.bone_id == jaw_id && o.weight > 0.0));

        // Submit modal ask_text prompt -> Lua reads reply cleanly.
        let sub = session
            .host
            .submit_text_prompt("Meet me at Ocean View", 12)
            .expect("submit ask_text");
        assert!(sub.accepted);
        assert!(!session.host.text_prompts.is_open());
        assert_eq!(
            session
                .host
                .cached_cast_view
                .plugin_data()
                .get("acme.dx-audio")
                .and_then(|m| m.get("prompt_reply"))
                .map(String::as_str),
            Some("Meet me at Ocean View")
        );

        // Advance past the 0.12s WAV clip (~8 ticks) plus ~0.4s smooth jaw decay back to neutral.
        for _ in 0..35 {
            session.step_once();
        }
        assert_eq!(session.host.audio.active_voice_count(), 0);
        assert_eq!(session.host.lipsync.active_entity_count(), 0);
        assert!(
            session.host.bridge.last_pose_overrides(npc).is_none(),
            "facial lipsync layer should clear back to neutral after speech ends"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn phase3_5_part1_perf_hud_lua_hot_reload_safe_mode_and_ipc_telemetry_e2e() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_phase3_5_p1_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let plugins_dir = game_root.join("Backlot/plugins/live_mod");
        let packs_dir = game_root.join("Backlot/packs/acme.test_pack");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::create_dir_all(&packs_dir).unwrap();

        std::fs::write(
            packs_dir.join("manifest.toml"),
            SAMPLE_PACK.replace("sample.floss", "acme.p35-pack"),
        )
        .unwrap();
        std::fs::write(
            plugins_dir.join("plugin.lua"),
            r#"
            function on_tick_1hz(ev)
                host.set_custom_meter(ev.actor_handle, "reload_ver", 0.25)
            end
            "#,
        )
        .unwrap();

        let bridge = MockBridge::default();
        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session = LiveBootstrapSession::start(
            bridge,
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        assert!(!session.is_safe_mode_active());
        assert_eq!(session.host.loaded_plugin_count(), 1);

        // Toggle Perf HUD via console command `perf` & verify draw list contains BACKLOT RESMON.
        let perf_res = session.host.execute_console_command("perf", 1);
        assert!(perf_res.ok);
        assert!(session.host.is_perf_hud_visible());
        session.step_once();

        let dl = session.host.build_overlay_draw_list(2, None, 1920, 1080);
        assert!(dl.commands.iter().any(|c| matches!(
            c,
            backlot_native::OverlayCommand::Text { text, .. } if text.contains("BACKLOT RESMON")
        )));

        // Creator Overlay [F9] pause / rate / render actions (menu feature enabled).
        #[cfg(feature = "menu")]
        {
            session.host.ui_ctrl.creator.visible = true;
            session.host.ui_ctrl.creator.activate_selected(); // row 0 -> pause
            assert_eq!(session.host.process_creator_overlay_actions(), 1);
            assert!(session.host.runner.is_paused());
            let creator_dl = session.host.build_overlay_draw_list(3, None, 1920, 1080);
            let row_texts: Vec<&str> = creator_dl
                .commands
                .iter()
                .filter_map(|c| match c {
                    backlot_native::OverlayCommand::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(row_texts.iter().any(|t| t.contains("CREATOR OVERLAY")));
            assert!(row_texts.iter().any(|t| t.contains("Action: Hot Reload")));
        }

        // Lua hot-reload picks up edited script without crashing or duplicating hooks.
        std::fs::write(
            plugins_dir.join("plugin.lua"),
            r#"
            function on_tick_1hz(ev)
                host.log("info", "hot_reloaded_v2")
            end
            "#,
        )
        .unwrap();
        let reload_rep = session
            .host
            .reload_lua_plugins_from_dir(&game_root.join("Backlot/plugins"))
            .unwrap();
        assert_eq!(reload_rep.reloaded_count, 1);
        assert_eq!(reload_rep.failure_count, 0);
        assert_eq!(session.host.loaded_plugin_count(), 1);

        // Verify live IPC endpoints for PerfSummary, LiveLogs, and StreamingStats.
        let ipc_state = session.ipc.as_ref().unwrap().state();
        session.host.sync_ipc_perf(ipc_state);
        session.host.sync_ipc_logs(ipc_state);
        session.host.sync_ipc_streaming(ipc_state);

        let port = session.ipc_port().unwrap();
        let timeout = std::time::Duration::from_secs(2);
        let perf_resp = send_ipc_request(
            port,
            &backlot_bridge::StudioIpcRequest::GetPerfSummary,
            timeout,
        )
        .unwrap();
        assert!(matches!(
            perf_resp,
            backlot_bridge::StudioIpcResponse::PerfSummary(p) if p.sample_count >= 1
        ));
        let logs_resp = send_ipc_request(
            port,
            &backlot_bridge::StudioIpcRequest::GetLiveLogs {
                after_seq: 0,
                min_level: None,
                limit: 32,
            },
            timeout,
        )
        .unwrap();
        assert!(matches!(
            logs_resp,
            backlot_bridge::StudioIpcResponse::LiveLogs { ref entries, .. } if !entries.is_empty()
        ));
        let stream_resp = send_ipc_request(
            port,
            &backlot_bridge::StudioIpcRequest::GetStreamingStats,
            timeout,
        )
        .unwrap();
        assert!(matches!(
            stream_resp,
            backlot_bridge::StudioIpcResponse::StreamingStats(_)
        ));
        session.shutdown();

        // Simulate 3 consecutive unclean boots (writing boot_in_progress streak without shutdown)
        // -> next boot enters crash-loop Safe Mode and skips plugins/packs cleanly.
        let sm_path = safe_mode_path(&data_root);
        let mut crash_state = load_safe_mode_state(&sm_path);
        crash_state.boot_in_progress = true;
        crash_state.unclean_boot_streak = DEFAULT_CRASH_LOOP_THRESHOLD - 1;
        save_safe_mode_state_atomic(&sm_path, &crash_state).unwrap();

        let safe_session = LiveBootstrapSession::start(
            MockBridge::default(),
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        assert!(safe_session.is_safe_mode_active());
        assert_eq!(safe_session.host.loaded_plugin_count(), 0);
        assert_eq!(safe_session.host.loaded_pack_count(), 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn phase3_5_part2_rolling_cosave_recovery_sets_host_flag() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_runtime_rolling_cosave_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let save_path = dir.join("slot.simstate");

        let mut bridge = MockBridge::default();
        let actor = bridge.spawn_actor(
            999,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = RuntimeHost::new(bridge, &[]);
        assert!(host.guarded_tick(1));
        host.save_cast_sidecar(&save_path, 0x1111).unwrap();
        host.save_cast_sidecar(&save_path, 0x2222).unwrap();
        let _ = actor;

        // Corrupt primary; recovery must load `.bak` (0x1111) and mark `cosave_recovered_from_backup()`.
        std::fs::write(&save_path, b"corrupt-primary").unwrap();
        let env = host.recover_after_load(2, &save_path, None).unwrap();
        assert_eq!(env.save_slot_hash, 0x1111);
        assert!(host.cosave_recovered_from_backup());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(feature = "menu")]
    #[test]
    fn phase3_5_part2_builtin_menu_toasts_welcome_drawer_scroll_search_and_cosave_e2e() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_p3_5_part2_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("Game");
        let data_root = tmp.join("Data");
        let packs_dir = game_root.join("Backlot/packs");
        let sample_dir = packs_dir.join("sample");
        let broken_dir = packs_dir.join("broken");
        let plugins_dir = game_root.join("Backlot/plugins/demo_p2");
        std::fs::create_dir_all(&sample_dir).unwrap();
        std::fs::create_dir_all(&broken_dir).unwrap();
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::create_dir_all(data_root.join("logs")).unwrap();
        std::fs::write(sample_dir.join("manifest.toml"), SAMPLE_PACK).unwrap();
        std::fs::write(broken_dir.join("manifest.toml"), "not valid toml = = =").unwrap();
        std::fs::write(
            plugins_dir.join("plugin.toml"),
            "id = \"demo.p2\"\nname = \"Demo P2\"\nversion = \"0.1.0\"\nentry = \"plugin.lua\"\nkind = \"lua\"\nenabled = true\n",
        )
        .unwrap();
        std::fs::write(
            plugins_dir.join("plugin.lua"),
            r#"
host.register_menu_tab("demo.tab", "Demo Mod", 10)
for i = 1, 14 do
  local label = (i == 12) and "Camera Smooth Target" or ("Option " .. i)
  host.register_menu_toggle("demo.tab", "demo.opt_" .. i, label, false, 100 - i)
end
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        let _p = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session = LiveBootstrapSession::start(
            bridge,
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        // Step 1 tick so 1Hz / plugin init settles cleanly.
        session.step_once();

        // Quarantined pack must have queued a Warning toast on bootstrap, plus built-in 3 tabs registered.
        assert!(!session.host.toasts.is_empty(), "expected quarantine toast");
        assert!(session.host.menu_host.tab_count() >= 4, "Demo tab + 3 system tabs");
        let tab_titles: Vec<String> = session
            .host
            .menu_host
            .tabs()
            .iter()
            .map(|t| t.title.clone())
            .collect();
        assert!(tab_titles.contains(&"Mods & Packs".to_string()));
        assert!(tab_titles.contains(&"Keybinds & Conflicts".to_string()));
        assert!(tab_titles.contains(&"Health & Diagnostics".to_string()));

        // Toggle sample pack off via built-in Mods & Packs toggle -> persists overrides.toml & unloads pack!
        let pack_toggle_id = hash_canonical_str("backlot.sys.pack.acme.grappling-core");
        assert_eq!(session.host.menu_host.get_toggle(pack_toggle_id), Some(true));
        session.host.menu_host.set_toggle(pack_toggle_id, false).unwrap();
        session.step_once();
        assert_eq!(session.host.loaded_pack_count(), 0);
        let overrides = load_user_overrides(&session.paths.user_overrides_path()).unwrap();
        assert!(overrides.disabled_packs.contains("acme.grappling-core"));

        // An invalid preload must leave the pack disabled both on disk and in F4.
        std::fs::write(sample_dir.join("manifest.toml"), format!("{SAMPLE_PACK}\n{TEST_MOUNT}")).unwrap();
        let generation = session.host.manifests.current().generation;
        session.host.menu_host.set_toggle(pack_toggle_id, true).unwrap();
        session.step_once();
        assert_eq!(session.host.manifests.current().generation, generation);
        assert_eq!(session.host.menu_host.get_toggle(pack_toggle_id), Some(false));
        assert!(session.host.user_overrides.disabled_packs.contains("acme.grappling-core"));
        let saved = load_user_overrides(&session.paths.user_overrides_path()).unwrap();
        assert!(saved.disabled_packs.contains("acme.grappling-core"));
        assert!(session.host.toasts.active().iter().any(|t|
            t.severity == ToastSeverity::Error && t.title == "Pack Toggle Failed"
        ));
        std::fs::write(sample_dir.join("manifest.toml"), SAMPLE_PACK).unwrap();

        // Re-enable pack via same toggle -> reloads back to 1 pack!
        session.host.menu_host.set_toggle(pack_toggle_id, true).unwrap();
        session.step_once();
        assert_eq!(session.host.loaded_pack_count(), 1);

        // Toggle Safe Mode (Next Boot) from Health tab -> writes safe_mode.toml `forced_enabled = true`.
        let sm_toggle_id = hash_canonical_str("backlot.sys.action.safe_mode_next_boot");
        session.host.menu_host.set_toggle(sm_toggle_id, true).unwrap();
        session.step_once();
        assert!(load_safe_mode_state(&session.safe_mode_path).forced_enabled);

        // Open menu -> Welcome Guide shows first, overlay contains guide text + active toasts; then dismiss guide.
        session.host.menu_host.set_open(true);
        let draw_guide = session.host.build_overlay_draw_list(10, None, 1280, 720);
        assert!(draw_guide.commands.iter().any(|c| matches!(
            c,
            backlot_native::OverlayCommand::Text { text, .. } if text.contains("Welcome to Backlot")
        )));
        session.host.menu_host.welcome_guide_mut().next_page();
        assert_eq!(session.host.menu_host.welcome_guide().current_page, 1);
        session.host.menu_host.welcome_guide_mut().dismiss();

        // Send WndProc events through a refresh cycle on every tab, including plugin tabs.
        let queue = backlot_native::global_overlay_queue();
        queue.drain_keys(128, &mut Vec::new());
        session.host.menu_host.set_open(true);
        session.host.ui_ctrl.drawer.selected_tab = 0;
        let count = session.host.menu_host.tab_count();
        assert!(count >= 6);
        for modifier in [0, 1] {
            for step in 1..=count {
                let expected = if modifier == 0 { step % count } else { count - step };
                for repeat in [false, true] {
                    assert!(queue.push_key(backlot_native::OverlayKeyEvent::with_modifiers(
                        0x09, true, repeat, modifier,
                    )));
                }
                for _ in 0..16 {
                    session.step_once();
                }
                assert_eq!(session.host.ui_ctrl.drawer.selected_tab, expected);
                let title = format!("[{}]", session.host.menu_host.tabs()[expected].title);
                let list = session.host.build_overlay_draw_list(11, None, 1280, 720);
                assert!(list.commands.iter().any(|c| matches!(c,
                    backlot_native::OverlayCommand::Text { x, y, text, color, .. }
                        if *y == 80.0 && *x + text.len() as f32 * 7.0 <= 454.0
                        && *color == backlot_native::OverlayColor::CYAN && text == &title
                )));
            }
        }
        for modifier in [2, 4] {
            assert!(queue.push_key(backlot_native::OverlayKeyEvent::with_modifiers(
                0x09, true, false, modifier,
            )));
            session.step_once();
            assert_eq!(session.host.ui_ctrl.drawer.selected_tab, 0);
        }

        // Scroll & filter the 14 items in "Demo Mod" tab and verify overlay renders filter + rows.
        session.host.ui_ctrl.drawer.selected_tab = 0;
        session.host.ui_ctrl.drawer.clamp_to_host(&session.host.menu_host);
        session.host.ui_ctrl.drawer.scroll_by(&session.host.menu_host, 3);
        assert_eq!(session.host.ui_ctrl.drawer.scroll_offset, 3);

        for ch in "smooth".chars() {
            session.host.ui_ctrl.drawer.push_search_char(ch);
        }
        let draw_filtered = session.host.build_overlay_draw_list(11, None, 1280, 720);
        assert!(draw_filtered.commands.iter().any(|c| matches!(
            c,
            backlot_native::OverlayCommand::Text { text, .. } if text.contains("Camera Smooth Target")
        )));

        // Reopen Welcome Guide via Health tab action!
        let reopen_id = hash_canonical_str("backlot.sys.action.reopen_welcome");
        session.host.menu_host.activate_item(reopen_id).unwrap();
        session.step_once();
        assert!(!session.host.menu_host.welcome_guide().dismissed);

        // Advance time enough to expire toasts cleanly!
        for _ in 0..8 {
            session.host.toasts.tick(1.0);
        }
        assert!(session.host.toasts.is_empty());

        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(feature = "menu")]
    #[test]
    fn wave3a_user_body_profile_save_reload_cascade_and_author_export() {
        use backlot_stage::BodyProfileTier;

        let tmp = std::env::temp_dir().join(format!(
            "backlot_wave3a_body_cal_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let paths = BacklotPaths::resolve(&game_root, Some(data_root.clone()));
        paths.ensure_dirs().expect("ensure_dirs");

        let pack_dir = paths.packs_dir.join("acme.body_pack");
        std::fs::create_dir_all(&pack_dir).unwrap();
        std::fs::write(
            pack_dir.join("manifest.toml"),
            SAMPLE_PACK.replace("sample.floss", "acme.body-pack"),
        )
        .unwrap();

        let key = AnatomyIdentityKey {
            ped_model_hash: 0x00CA_FE12_3400_5678,
            base_body_upper_hash: 0x0011_2233_4455_6677,
            base_body_lower_hash: 0x0022_3344_5566_7788,
            skeleton_sig_hash: 0x9123_4567_89AB_CDEF, // Bit 63 set: verifies TOML u64 safety!
            weight_bucket_q: 2,
        };
        std::fs::write(
            pack_dir.join("body_profile.toml"),
            format!(
                r#"
schema_version = 1

[body]
id = "acme.author_custom_body"
name = "Author Custom Body"
version = "1.0.0"

[match]
ped_model_hashes = [{:#x}]

[metrics_mm]
chest_anterior_mm = 115
chest_posterior_mm = 95
belly_anterior_mm = 105
pelvis_anterior_mm = 92
hip_width_mm = 340
arm_radius_mm = 46
thigh_radius_mm = 84
"#,
                key.ped_model_hash
            ),
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        let actor = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        assert!(bridge.set_actor_anatomy_key(actor, key));

        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_from_paths(&paths, 0).expect("load_from_paths");
        assert!(host.guarded_tick(1));

        // Initial resolution picks Tier-2 AuthorBodyProfile from pack `body_profile.toml`.
        let before = host.runner.body_profiles().resolve_readonly(
            key,
            SkeletonMetrics::preset_average(),
            &[],
        );
        assert_eq!(before.tier, BodyProfileTier::AuthorBodyProfile);
        assert_eq!(before.directional_mm.chest_anterior_mm, 115);

        // Adjust chest anterior (+20 mm) & hip width (+15 mm) via [F9] CreatorOverlayActions, then Save.
        host.ui_ctrl.creator.push_action(CreatorOverlayAction::AdjustBodyRegionMm {
            region: BodyCalibrationRegion::ChestAnterior,
            delta_mm: 20,
        });
        host.ui_ctrl.creator.push_action(CreatorOverlayAction::AdjustBodyRegionMm {
            region: BodyCalibrationRegion::HipWidth,
            delta_mm: 15,
        });
        host.ui_ctrl.creator.push_action(CreatorOverlayAction::SaveUserBodyCalibration);
        assert_eq!(host.process_creator_overlay_actions(), 3);

        let saved_path = host
            .last_saved_user_body_profile_path()
            .expect("saved user body calibration path")
            .to_path_buf();
        assert!(saved_path.is_file(), "saved TOML must exist at {}", saved_path.display());
        let parsed_saved = load_body_profile_from_file(&saved_path).expect("saved TOML valid");
        assert_eq!(parsed_saved.metrics_mm.chest_anterior_mm, Some(135));
        assert_eq!(parsed_saved.metrics_mm.hip_width_mm, Some(355));

        // Immediately active in Tier-1 (`UserCalibration`) without restarting!
        let after_save = host.runner.body_profiles().resolve_readonly(
            key,
            SkeletonMetrics::preset_average(),
            &[],
        );
        assert_eq!(after_save.tier, BodyProfileTier::UserCalibration);
        assert_eq!(after_save.directional_mm.chest_anterior_mm, 135);
        assert_eq!(after_save.directional_mm.hip_width_mm, 355);

        // Export lint-clean author `body_profile.toml` + Toast containing exact saved path.
        host.ui_ctrl
            .creator
            .push_action(CreatorOverlayAction::ExportAuthorBodyProfile);
        assert_eq!(host.process_creator_overlay_actions(), 1);
        let export_path = host
            .last_exported_body_profile_path()
            .expect("exported author body profile path")
            .to_path_buf();
        assert!(export_path.is_file());
        let raw_export = std::fs::read_to_string(&export_path).unwrap();
        let parsed_export = parse_body_profile_toml(&raw_export).expect("lint-clean author export");
        assert_eq!(parsed_export.metrics_mm.chest_anterior_mm, Some(135));
        assert!(host.toasts.active().iter().any(|t| t
            .body
            .contains(&export_path.display().to_string())));

        // Reload into a brand-new RuntimeHost -> Tier-1 user profile automatically beats Tier-2!
        let mut bridge2 = MockBridge::default();
        let actor2 =
            bridge2.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        assert!(bridge2.set_actor_anatomy_key(actor2, key));
        let mut host2 = RuntimeHost::new(bridge2, &[]);
        host2.load_from_paths(&paths, 0).expect("reload host2");
        let reloaded = host2.runner.body_profiles().resolve_readonly(
            key,
            SkeletonMetrics::preset_average(),
            &[],
        );
        assert_eq!(reloaded.tier, BodyProfileTier::UserCalibration);
        assert_eq!(reloaded.directional_mm.chest_anterior_mm, 135);
        assert_eq!(reloaded.directional_mm.hip_width_mm, 355);

        // ResetBodyCalibration restores Tier-2 baseline cleanly.
        assert!(host.guarded_tick(2));
        host.ui_ctrl
            .creator
            .push_action(CreatorOverlayAction::ResetBodyCalibration);
        assert_eq!(host.process_creator_overlay_actions(), 1);
        let after_reset = host.runner.body_profiles().resolve_readonly(
            key,
            SkeletonMetrics::preset_average(),
            &[],
        );
        assert_eq!(after_reset.tier, BodyProfileTier::AuthorBodyProfile);
        assert_eq!(after_reset.directional_mm.chest_anterior_mm, 115);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn wave3a_bsdf_pack_loading_and_body_profile_into_scene_runner() {
        use backlot_stage::BodyProfileTier;

        let tmp = std::env::temp_dir().join(format!("backlot_wave3a_bsdf_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let paths = BacklotPaths::resolve(&game_root, Some(data_root));
        paths.ensure_dirs().expect("ensure_dirs");

        let pack_dir = paths.packs_dir.join("acme.sdf_pack");
        std::fs::create_dir_all(pack_dir.join("sdfs")).unwrap();
        std::fs::write(
            pack_dir.join("manifest.toml"),
            SAMPLE_PACK.replace("sample.floss", "acme.sdf-pack"),
        )
        .unwrap();

        let grid = LocalSdfGrid::bake_from_fn(
            [8, 8, 8],
            25.0,
            [-0.1, -0.1, -0.1],
            SKEL_HEAD,
            |p| p.length() - 0.08,
        )
        .expect("bake_from_fn");
        std::fs::write(pack_dir.join("sdfs/chest.bsdf"), grid.to_bytes()).unwrap();
        std::fs::write(
            pack_dir.join("body_profile.toml"),
            r#"
schema_version = 1

[body]
id = "acme.sdf_body"
name = "SDF Body"
version = "1.0.0"

[match]
ped_model_hashes = [0xBEEF0001]

[sdf_overrides]
chest = "sdfs/chest.bsdf"
"#,
        )
        .unwrap();

        let mut host = RuntimeHost::new(MockBridge::default(), &[]);
        host.load_from_paths(&paths, 0).expect("load_from_paths");

        assert!(
            !host.local_sdf_library.is_empty(),
            "LocalSdfLibrary should load sdfs/*.bsdf from packs"
        );
        let runner_sdfs = host
            .runner
            .local_sdf_library()
            .expect("SceneRunner should receive LocalSdfLibrary");
        assert!(runner_sdfs
            .get_for_pack(Some("acme.sdf-pack"), "sdfs/chest.bsdf")
            .is_some());

        let key = AnatomyIdentityKey {
            ped_model_hash: 0xBEEF0001,
            ..AnatomyIdentityKey::default()
        };
        let resolved = host.runner.body_profiles_mut().resolve(
            key,
            SkeletonMetrics::preset_average(),
            &[],
        );
        assert_eq!(resolved.tier, BodyProfileTier::AuthorBodyProfile);
        assert_eq!(resolved.resolve_sdf_path("chest"), Some("sdfs/chest.bsdf"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn wave3a_non_blocking_live_audio_foley_params_and_audio_cue_override() {
        use backlot_audio::NullAudioSink;

        let tmp = std::env::temp_dir().join(format!(
            "backlot_wave3a_live_audio_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let paths = BacklotPaths::resolve(&game_root, Some(data_root));
        paths.ensure_dirs().expect("ensure_dirs");

        let pack_dir = paths.packs_dir.join("acme.live_audio");
        std::fs::create_dir_all(pack_dir.join("audio")).unwrap();
        let samples: Vec<f32> = (0..14_400)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                (2.0 * std::f32::consts::PI * 220.0 * t).sin() * 0.7
            })
            .collect();
        let wav_bytes = AudioClipBuffer::encode_wav_pcm16_mono(&samples, 48_000);
        std::fs::write(pack_dir.join("audio/cue.wav"), &wav_bytes).unwrap();
        std::fs::write(pack_dir.join("audio/breath.wav"), &wav_bytes).unwrap();
        std::fs::write(
            pack_dir.join("manifest.toml"),
            r#"
schema_version = 1

[pack]
id = "acme.live-audio"
name = "Live Audio Cue & Foley Pack"
version = "0.1.0"
authors = ["Backlot Tests"]

[[audio_overrides]]
id = "cue_ping_ovr"
target_sound_name = "sfx.ping"
replacement_paths = ["audio/cue.wav"]
chance = 1.0
bus = "voice"
enable_lipsync = true

[[audio_overrides]]
id = "foley_breath_ovr"
target_sound_name = "foley.breath"
replacement_paths = ["audio/breath.wav"]
chance = 1.0
bus = "sfx"

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "cue_scene"
display_name = "Cue Scene"
entry_node = "loop_node"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "loop_node"
duration_sec = 2.0
looping = true

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "amb@world_human"
anim_clip = "idle_a"
bone_mask = "full"

[[scenes.nodes.keyframes]]
time_sec = 0.02
kind = "audio_cue"
role = "initiator"
[scenes.nodes.keyframes.params]
cue = "sfx.ping"
volume = 0.9
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        let actor = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);

        let live_audio = AudioEngine::with_sink(Box::new(NullAudioSink::new(
            DEFAULT_OUTPUT_SAMPLE_RATE,
        )));
        assert_ne!(live_audio.output_backend(), OutputBackendKind::Offline);

        let mut host = RuntimeHost::new_with_audio(bridge, &[], live_audio);
        host.load_from_paths(&paths, 0).expect("load_from_paths");

        let mut bindings = BTreeMap::new();
        bindings.insert("initiator".to_string(), actor);
        let sid = host
            .start_scene(hash_canonical_str("acme.live-audio:cue_scene"), bindings, None)
            .expect("start cue_scene");
        assert!(sid > 0);

        // Tick across keyframe (t = 0.02s -> tick 2..4); live sink thread mixes asynchronously
        // while guarded_tick polls lipsync windows lock-free without ever blocking on offline mix.
        let mut saw_lipsync_override = false;
        let jaw_id = resolve_bone_id("FACIAL_jaw");
        for tick in 1..=60u64 {
            assert!(host.guarded_tick(tick));
            if let Some(ovs) = host.bridge.last_pose_overrides(actor) {
                if ovs.iter().any(|o| o.bone_id == jaw_id && o.weight > 0.0) {
                    saw_lipsync_override = true;
                }
            }
            if saw_lipsync_override && tick >= 25 {
                break;
            }
            if !saw_lipsync_override {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert!(
            host.last_voice_param_update().breath_depth > 0.0,
            "continuous foley bus should receive live VoiceParamUpdate while scene runs"
        );
        assert!(
            host.last_foley_params().breath_rate_hz > 0.0,
            "FoleyParams breath rate must be positive during active scene"
        );
        assert!(
            saw_lipsync_override,
            "non-blocking live poll_latest_lipsync_windows should emit jaw overrides for audio_cue"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn wave3a_late_hook_stop_clip_is_not_overwritten_by_same_tick_direct_clip() {
        #[derive(Debug, Default)]
        struct RecordingBridge {
            inner: MockBridge,
            executed_by_tick: Vec<(TickId, Vec<SceneCommand>)>,
        }

        impl GameBridge for RecordingBridge {
            fn capabilities(&self) -> BridgeCapabilities {
                self.inner.capabilities()
            }
            fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
                self.inner.capture_snapshot(tick, out);
            }
            fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32 {
                self.executed_by_tick
                    .push((tick, cmds.iter().map(|s| s.command.clone()).collect()));
                self.inner.execute_commands(tick, cmds)
            }
            fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
                self.inner.anim_dict_status(dict)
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

        let pack_toml = r#"
schema_version = 1

[pack]
id = "acme.order-test"
name = "Order Test Pack"
version = "0.1.0"
authors = ["Backlot Tests"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "short_scene"
display_name = "Short Scene"
entry_node = "only"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "only"
duration_sec = 0.04
looping = false

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "amb@world_human"
anim_clip = "short_a"
bone_mask = "full"
"#;

        let mut bridge = RecordingBridge::default();
        let actor = bridge.inner.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        let actor_opaque = pack_opaque_handle(actor.raw, actor.gen);
        let pack = parse_manifest_toml(pack_toml).expect("parse order pack");
        let mut host = RuntimeHost::new(bridge, &[pack]);

        // Start short scene AND a looping direct clip on the same actor.
        let mut bindings = BTreeMap::new();
        bindings.insert("initiator".to_string(), actor);
        let _sid = host
            .start_scene(hash_canonical_str("acme.order-test:short_scene"), bindings, None)
            .expect("start short_scene");
        host.play_clip(
            actor,
            "amb@direct:loop_idle",
            DirectClipOptions {
                looping: Some(true),
                ..DirectClipOptions::default()
            },
        )
        .expect("play direct clip");

        // Register a late OnSceneEnd hook that tears down the direct clip on that exact tick!
        host.hooks.register(
            HookKind::OnSceneEnd,
            "teardown_plugin",
            77,
            50,
            Box::new(move |_ev, ctx: &mut HookDispatchContext| {
                let _ = ctx.queue_deferred_action(DeferredPluginAction::StopClip {
                    actor_handle: actor_opaque,
                    blend_out_sec: Some(0.1),
                });
                Ok(HookResult::PassThrough)
            }),
        );

        let mut end_tick = None;
        for tick in 1..=10u64 {
            assert!(host.guarded_tick(tick));
            if host.runner.active_count() == 0 {
                end_tick = Some(tick);
                break;
            }
        }
        let end_tick = end_tick.expect("short_scene should finish within 10 ticks");
        assert!(
            !host.is_playing_clip(actor, None),
            "direct clip must remain stopped after OnSceneEnd hook teardown"
        );

        let (_t, cmds) = host
            .bridge
            .executed_by_tick
            .iter()
            .find(|(t, _)| *t == end_tick)
            .expect("recorded end tick commands");
        let last_stop_idx = cmds
            .iter()
            .rposition(|c| matches!(c, SceneCommand::StopLayeredClip { actor: a, .. } if *a == actor))
            .expect("OnSceneEnd hook must emit StopLayeredClip");
        let last_play_idx = cmds
            .iter()
            .rposition(|c| matches!(c, SceneCommand::PlayLayeredClip { actor: a, .. } if *a == actor));
        if let Some(play_idx) = last_play_idx {
            assert!(
                last_stop_idx > play_idx,
                "late-hook StopLayeredClip (idx={last_stop_idx}) must execute AFTER same-tick PlayLayeredClip (idx={play_idx})"
            );
        }
    }

    #[cfg(feature = "menu")]
    #[test]
    fn wave3a_wireframe_projection_body_proxy_and_corridor_debug_draw_list() {
        let pack_toml = r#"
schema_version = 1

[pack]
id = "acme.wire-test"
name = "Wireframe Debug Pack"
version = "0.1.0"
authors = ["Backlot Tests"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[sockets.corridor_portal]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.05, 0.0]
kind = "corridor"
entry_radius_m = 0.035
max_depth_m = 0.16
curve_bend_deg = [12.0, 0.0]
[[sockets.corridor_portal.depth_waypoints]]
depth_m = 0.08
offset_local = [0.0, 0.08, 0.01]
radius_m = 0.03

[[scenes]]
id = "wire_scene"
display_name = "Wire Scene"
entry_node = "main"

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "main"
duration_sec = 5.0
looping = true

[scenes.nodes.contact_anchor]
source_role = "initiator"
target_role = "target"
kind = "corridor_align"
source_bone = "SKEL_Pelvis"
target_bone = "acme.wire-test:corridor_portal"
max_depth_m = 0.16

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "amb@world_human"
anim_clip = "idle_a"
bone_mask = "full"
"#;

        let mut bridge = MockBridge::default();
        bridge.set_ground_z(0.0);
        let a = bridge.spawn_actor(
            1,
            TransformPod {
                position: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            true,
        );
        let b = bridge.spawn_actor(
            2,
            TransformPod {
                position: [0.0, 0.65, 0.0],
                rotation: [0.0, 0.0, 1.0, 0.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let pack = parse_manifest_toml(pack_toml).expect("parse wire pack");
        let mut host = RuntimeHost::new(bridge, &[pack]);
        let mut bindings = BTreeMap::new();
        bindings.insert("initiator".to_string(), a);
        bindings.insert("target".to_string(), b);
        let _sid = host
            .start_scene(hash_canonical_str("acme.wire-test:wire_scene"), bindings, None)
            .expect("start wire_scene");
        assert!(host.guarded_tick(1));
        assert!(host.guarded_tick(2));

        let cam = backlot_native::CameraProjection::from_pose(
            [0.0, -3.2, 1.25],
            [0.0, 1.0, -0.08],
            [0.0, 0.0, 1.0],
            60.0,
            1280,
            720,
        );

        let count_lines = |dl: &backlot_native::OverlayDrawList| -> usize {
            dl.commands
                .iter()
                .filter(|c| matches!(c, backlot_native::OverlayCommand::Line2D { .. }))
                .count()
        };

        let base_lines = count_lines(&host.build_overlay_draw_list(2, Some(&cam), 1280, 720));

        host.ui_ctrl
            .creator
            .push_action(CreatorOverlayAction::ToggleBodyProxyWireframe);
        assert_eq!(host.process_creator_overlay_actions(), 1);
        assert!(host.ui_ctrl.creator.show_body_proxy);
        let body_lines = count_lines(&host.build_overlay_draw_list(3, Some(&cam), 1280, 720));
        assert!(
            body_lines > base_lines + 80,
            "show_body_proxy must emit torso ellipsoid & limb capsule wireframes (base={base_lines}, body={body_lines})"
        );

        // Toggle body proxy OFF, toggle corridor debug ON.
        host.ui_ctrl
            .creator
            .push_action(CreatorOverlayAction::ToggleBodyProxyWireframe);
        host.ui_ctrl
            .creator
            .push_action(CreatorOverlayAction::ToggleCorridorDebugWireframe);
        assert_eq!(host.process_creator_overlay_actions(), 2);
        assert!(!host.ui_ctrl.creator.show_body_proxy);
        assert!(host.ui_ctrl.creator.show_corridor_debug);
        let corridor_lines = count_lines(&host.build_overlay_draw_list(4, Some(&cam), 1280, 720));
        assert!(
            corridor_lines > base_lines + 20,
            "show_corridor_debug must emit Hermite splines, waypoints, contact normals & foot-lock markers (base={base_lines}, corridor={corridor_lines})"
        );
    }

    #[test]
    fn wave3a_first_person_stabilizer_ground_probes_and_non_blocking_ipc_step() {
        let mut bridge = MockBridge::default();
        bridge.set_ground_z(0.25);
        let player = bridge.spawn_actor(
            1,
            TransformPod {
                position: [0.0, 0.0, 0.25],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            true,
        );
        let partner = bridge.spawn_actor(
            2,
            TransformPod {
                position: [0.0, 0.5, 0.25],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let pack = parse_manifest_toml(SAMPLE_PACK).expect("parse SAMPLE_PACK");
        let mut host = RuntimeHost::new(bridge, &[pack]);

        let mut bindings = BTreeMap::new();
        bindings.insert("initiator".to_string(), player);
        bindings.insert("target".to_string(), partner);
        let _sid = host
            .start_scene(
                hash_canonical_str("acme.grappling-core:cqc_wall_pin"),
                bindings,
                None,
            )
            .expect("start scene");

        // Enable FirstPersonStabilizer and feed 4 Hz vertical head bob + roll jitter.
        host.set_first_person_stabilizer(true);
        let mut raw_z_samples = Vec::new();
        let mut filtered_z_samples = Vec::new();
        for tick in 1..=45u64 {
            let t = tick as f32 * (1.0 / 60.0);
            let bob_z = 0.06 * (std::f32::consts::TAU * 4.0 * t).sin();
            let roll_rad = 0.18 * (std::f32::consts::TAU * 4.0 * t).sin();
            let head_z = 1.65 + bob_z;
            let head_q = [0.0, (roll_rad * 0.5).sin(), 0.0, (roll_rad * 0.5).cos()];
            let mut bones = backlot_bridge::default_biped_bones(
                TransformPod {
                    position: [0.0, 0.0, 0.25],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
                SkeletonMetrics::preset_average(),
            );
            for (bid, tf) in &mut bones {
                if *bid == SKEL_HEAD {
                    tf.position = [0.0, 0.0, head_z];
                    tf.rotation = head_q;
                }
            }
            host.bridge.set_actor_bones(player, bones);
            assert!(host.guarded_tick(tick));
            if tick >= 10 {
                raw_z_samples.push(head_z);
                let cam = host
                    .first_person_camera()
                    .expect("FirstPersonStabilizer output populated");
                filtered_z_samples.push(cam.world_pos[2]);
            }
        }

        // Grounding probes were queried and populated for the active scene actor!
        assert!(
            host.ground_probes_map.contains_key(&player),
            "guarded_tick should query dual heel+ball ground probes for active scene actors"
        );
        // Local head hidden and freecam stabilized pose driven.
        assert_eq!(host.bridge.actor_head_visibility(player).map(|(v, _)| v), Some(false));
        assert!(host.bridge.freecam_state().is_some_and(|(en, _, _, _)| en));

        let range = |xs: &[f32]| -> f32 {
            let lo = xs.iter().copied().fold(f32::INFINITY, f32::min);
            let hi = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            hi - lo
        };
        assert!(
            range(&filtered_z_samples) < range(&raw_z_samples) * 0.85,
            "FirstPersonStabilizer must attenuate 4Hz vertical head bob (raw={:.4}, filtered={:.4})",
            range(&raw_z_samples),
            range(&filtered_z_samples),
        );

        // Non-blocking IPC proof: hold the StudioIpcServer mutex on THIS thread and invoke
        // `LiveBootstrapSession::step_once()`. If `step_once()` used any blocking `.lock()`,
        // this would deadlock immediately!
        let tmp = std::env::temp_dir().join(format!(
            "backlot_wave3a_nonblock_ipc_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        std::fs::create_dir_all(&game_root).unwrap();
        let mut b2 = MockBridge::default();
        let _ = b2.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session = LiveBootstrapSession::start(b2, &game_root, "RDR2.exe", 0, Some(data_root));
        session.step_once(); // populate tick 1 snapshot so Snapshot #1 + #2 both execute
        let ipc_arc = Arc::clone(session.ipc.as_ref().expect("ipc bound").state());
        {
            let _held_ipc_lock = ipc_arc.lock().expect("acquire ipc_state lock");
            session.step_once();
        }
        assert_eq!(session.host.last_tick, 2);
        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sfw_scene_without_foley_beds_or_corridor_contacts_stays_100pct_silent() {
        let pack_toml = r#"
schema_version = 1

[pack]
id = "acme.sfw-dance"
name = "SFW Dance Pack"
version = "0.1.0"
authors = ["Backlot Tests"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[[scenes]]
id = "solo_dance"
display_name = "Solo Dance"
entry_node = "loop_node"

[[scenes.roles]]
slot = "initiator"

[[scenes.nodes]]
id = "loop_node"
duration_sec = 2.0
looping = true

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "amb@world_human"
anim_clip = "dance_a"
bone_mask = "full"
"#;
        let pack = parse_manifest_toml(pack_toml).expect("parse sfw pack");
        let mut bridge = MockBridge::default();
        let player =
            bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut host = RuntimeHost::new(bridge, &[pack]);
        let mut bindings = BTreeMap::new();
        bindings.insert("initiator".to_string(), player);
        let sid = host
            .start_scene(hash_canonical_str("acme.sfw-dance:solo_dance"), bindings, None)
            .expect("start solo_dance");
        assert!(sid > 0);

        // Swing actor hands rapidly (~4 m/s) across 10 ticks to mimic Floss arm swings.
        for tick in 1..=10u64 {
            let mut bones = backlot_bridge::default_biped_bones(
                TransformPod::IDENTITY,
                SkeletonMetrics::preset_average(),
            );
            let swing = (tick as f32 * 0.7).sin() * 0.35;
            for (bid, tf) in &mut bones {
                if *bid == backlot_bridge::bones::SKEL_L_HAND
                    || *bid == backlot_bridge::bones::SKEL_R_HAND
                {
                    tf.position[0] += swing;
                }
            }
            host.bridge.set_actor_bones(player, bones);
            assert!(host.guarded_tick(tick));
        }

        // Neither corridor contacts nor attached foley audio beds -> VoiceParamUpdate stays quiet!
        assert_eq!(host.last_voice_param_update(), VoiceParamUpdate::default());
        assert_eq!(host.last_voice_param_update().friction_velocity_mps, 0.0);
        assert_eq!(host.last_voice_param_update().breath_depth, 0.0);

        let (pcm, stats) = host.audio.render_offline_frames(960);
        assert_eq!(stats.peak_abs, 0.0, "SFW emote without foley beds must render exact silence");
        assert!(pcm.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn corridor_sliding_hysteresis_and_impact_modulate_foley_audio_smoothly() {
        let pack_toml = r#"
schema_version = 1

[pack]
id = "acme.corridor-foley"
name = "Corridor Foley Test Pack"
version = "0.1.0"
authors = ["Backlot Tests"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_Pelvis"]
include_children = true

[sockets.corridor_entry]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, 0.0, 0.0]
kind = "corridor"
entry_radius_m = 0.06
max_depth_m = 0.20
compliance = 0.0

[sockets.probe_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.22, 0.0]
kind = "point"
entry_radius_m = 0.025
compliance = 0.0

[[scenes]]
id = "corridor_slide"
display_name = "Corridor Slide"
entry_node = "slide_loop"

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "slide_loop"
duration_sec = 5.0
looping = true

[scenes.nodes.contact_anchor]
source_role = "initiator"
target_role = "target"
kind = "corridor_align"
source_bone = "acme.corridor-foley:probe_tip"
target_bone = "acme.corridor-foley:corridor_entry"
max_depth_m = 0.20

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "amb@world_human"
anim_clip = "idle_a"
bone_mask = "full"
"#;

        let pack = parse_manifest_toml(pack_toml).expect("parse corridor foley pack");
        let avg = SkeletonMetrics::preset_average();
        let init_root = TransformPod::IDENTITY;
        let target_root = TransformPod {
            position: [0.0, 0.40, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };

        let mut bridge = MockBridge::default();
        let initiator = bridge.spawn_actor(1, init_root, avg, true);
        let target = bridge.spawn_actor(2, target_root, avg, false);
        let target_bones = backlot_bridge::default_biped_bones(target_root, avg);
        let target_pelvis = target_bones
            .iter()
            .find_map(|&(bid, tf)| {
                (bid == backlot_bridge::bones::SKEL_PELVIS).then_some(tf.position)
            })
            .expect("target SKEL_Pelvis");

        let mut host = RuntimeHost::new(bridge, &[pack]);
        let mut bindings = BTreeMap::new();
        bindings.insert("initiator".to_string(), initiator);
        bindings.insert("target".to_string(), target);
        let sid = host
            .start_scene(
                hash_canonical_str("acme.corridor-foley:corridor_slide"),
                bindings,
                None,
            )
            .expect("start corridor_slide");
        assert!(sid > 0);

        let set_probe_depth = |host: &mut RuntimeHost<MockBridge>, depth_m: f32| {
            host.bridge.set_actor_bones(target, target_bones.clone());
            let mut init_bones = backlot_bridge::default_biped_bones(init_root, avg);
            for (bid, tf) in &mut init_bones {
                if *bid == backlot_bridge::bones::SKEL_R_HAND {
                    tf.position = [
                        target_pelvis[0],
                        target_pelvis[1] + depth_m - 0.22,
                        target_pelvis[2],
                    ];
                    tf.rotation = [0.0, 0.0, 0.0, 1.0];
                }
            }
            host.bridge.set_actor_bones(initiator, init_bones);
        };

        let mut tick = 0u64;

        // 1. Disengaged outside corridor (`depth = -0.35 m`): foley stays completely quiet.
        for _ in 0..4 {
            tick += 1;
            set_probe_depth(&mut host, -0.35);
            assert!(host.guarded_tick(tick));
        }
        assert_eq!(
            host.last_voice_param_update(),
            VoiceParamUpdate::default(),
            "disengaged corridor must keep VoiceParamUpdate quiet"
        );
        assert_eq!(host.last_voice_param_update().friction_velocity_mps, 0.0);

        // 2. Active inward thrust (`0.02 -> 0.16 m`) followed by peak-depth reversal impact,
        //    brief 2-tick turnaround pause (< 0.12 s grace window), and smooth withdrawal.
        let stroke_depths = [
            0.02_f32, 0.04, 0.06, 0.08, 0.10, 0.12, 0.14, 0.16, // inward thrust (+1.2 m/s)
            0.145, 0.145, 0.145, // peak-depth reversal + brief apex dwell
            0.125, 0.105, 0.085, // smooth withdrawal
        ];
        let mut saw_sliding = false;
        let mut saw_peak_impact = false;
        let mut max_friction_vel = 0.0_f32;
        let mut sliding_dropped_mid_stroke = false;
        let mut friction_dropped_to_zero_while_sliding = false;

        for &d in &stroke_depths {
            tick += 1;
            set_probe_depth(&mut host, d);
            assert!(host.guarded_tick(tick));

            let tel = host
                .runner
                .all_corridor_telemetry(sid)
                .into_iter()
                .next()
                .map(|(_, t)| t.clone())
                .expect("expected active corridor telemetry");
            let vpu = host.last_voice_param_update();

            if tel.is_sliding {
                saw_sliding = true;
                if vpu.friction_velocity_mps <= 1e-3 {
                    friction_dropped_to_zero_while_sliding = true;
                }
            } else if saw_sliding {
                sliding_dropped_mid_stroke = true;
            }
            if tel.impact_impulse > 0.2 {
                saw_peak_impact = true;
                assert!(
                    vpu.friction_velocity_mps > 0.2,
                    "peak impact tick must drive positive friction_velocity_mps, got {}",
                    vpu.friction_velocity_mps
                );
                assert!(
                    vpu.breath_depth > 0.0,
                    "active corridor contact + impact must engage breath_depth"
                );
            }
            max_friction_vel = max_friction_vel.max(vpu.friction_velocity_mps);
        }

        assert!(saw_sliding, "active corridor thrust must engage is_sliding");
        assert!(
            saw_peak_impact,
            "peak-depth stroke reversal must fire corridor impact_impulse"
        );
        assert!(
            max_friction_vel > 0.4,
            "corridor sliding must raise last_voice_param_update().friction_velocity_mps (got {max_friction_vel:.3})"
        );
        assert!(
            !sliding_dropped_mid_stroke,
            "is_sliding hysteresis must not flicker off during a brief turnaround pause"
        );
        assert!(
            !friction_dropped_to_zero_while_sliding,
            "friction_velocity_mps must not flicker to zero while is_sliding is active"
        );

        // 3. Full disengagement outside corridor: returns cleanly to quiet default VoiceParamUpdate.
        for _ in 0..4 {
            tick += 1;
            set_probe_depth(&mut host, -0.35);
            assert!(host.guarded_tick(tick));
        }
        assert_eq!(
            host.last_voice_param_update(),
            VoiceParamUpdate::default(),
            "disengaged corridor must reset VoiceParamUpdate back to quiet"
        );
        assert_eq!(host.last_voice_param_update().friction_velocity_mps, 0.0);

        // Keep moving after exit. The measured speed must survive for diagnostics
        // without sustaining friction audio or delaying the quiet transition.
        tick += 1;
        set_probe_depth(&mut host, -0.30);
        assert!(host.guarded_tick(tick));
        let samples = host.runner.all_corridor_telemetry(sid);
        let (_, exit) = samples.first().expect("measured exit");
        assert!(!exit.entry_contact && !exit.is_sliding);
        assert!(exit.axial_velocity_mps.abs() > 0.1);
        assert_eq!(host.last_voice_param_update(), VoiceParamUpdate::default());
    }

    #[cfg(feature = "menu")]
    #[test]
    fn f9_creator_overlay_1440p_auto_enables_body_proxy_telemetry_toast_and_focused_actors() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_f9_hidpi_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        std::fs::create_dir_all(&game_root).unwrap();

        let mut bridge = MockBridge::default();
        let _player =
            bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        // Spawn 12 nearby background NPCs to prove generic bounding boxes do NOT spam them.
        for i in 2..=13u64 {
            let _ = bridge.spawn_actor(
                i,
                TransformPod {
                    position: [(i as f32) * 0.4 - 2.0, 1.5, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
                SkeletonMetrics::preset_average(),
                false,
            );
        }

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut session = LiveBootstrapSession::start(bridge, &game_root, "RDR2.exe", 0, Some(data_root));
        session.step_once();

        // Press VK_F9 (0x78) -> opens Creator Overlay, auto-enables Body Proxy wireframe & pushes Toast.
        assert!(backlot_native::global_overlay_queue().push_key(
            backlot_native::OverlayKeyEvent::key(0x78, true, false)
        ));
        session.step_once();

        assert!(session.host.ui_ctrl.creator.visible);
        assert!(session.host.ui_ctrl.creator.show_body_proxy);
        assert!(
            session
                .host
                .toasts
                .active()
                .iter()
                .any(|t| t.body.contains("Creator Overlay ON") && t.body.contains("Body Proxy Wireframe ON")),
            "VK_F9 must emit immediate confirmation toast"
        );

        let cam = backlot_native::CameraProjection::from_pose(
            [0.0, -3.5, 1.4],
            [0.0, 1.0, -0.1],
            [0.0, 0.0, 1.0],
            60.0,
            2560,
            1440,
        );
        let dl_1440 = session.host.build_overlay_draw_list(2, Some(&cam), 2560, 1440);
        let texts: Vec<(f32, &str)> = dl_1440
            .commands
            .iter()
            .filter_map(|c| match c {
                backlot_native::OverlayCommand::Text { scale, text, .. } => {
                    Some((*scale, text.as_str()))
                }
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|(_, t)| t.contains("crFrame:")
                && t.contains("BodyProxy: ON")
                && t.contains("GroundDebug: OFF")
                && t.contains("ActiveScenes:")),
            "1440p Creator Overlay must include live telemetry bar"
        );
        assert!(
            texts
                .iter()
                .any(|(sc, t)| t.contains("Play / Pause") && *sc > 1.4),
            "1440p row text must scale up cleanly for HiDPI readability"
        );

        // Focused-actor check: compare line count with 12 background NPCs vs only the player.
        let count_lines = |dl: &backlot_native::OverlayDrawList| -> usize {
            dl.commands
                .iter()
                .filter(|c| matches!(c, backlot_native::OverlayCommand::Line2D { .. }))
                .count()
        };
        let lines_with_12_npcs = count_lines(&dl_1440);
        // Strip non-player actors from snapshot and compare: line count must be identical!
        let saved_actors = session.host.main_snapshot.actors.clone();
        session
            .host
            .main_snapshot
            .actors
            .retain(|a| a.handle == session.host.main_snapshot.player_handle);
        let lines_player_only = count_lines(
            &session.host.build_overlay_draw_list(3, Some(&cam), 2560, 1440),
        );
        session.host.main_snapshot.actors = saved_actors;
        assert_eq!(
            lines_with_12_npcs, lines_player_only,
            "12 background NPCs must NOT receive noisy generic bounding boxes or body proxies"
        );

        // Single-source-of-truth toggle via row 11 (zero double-toggle desync!).
        session.host.ui_ctrl.creator.selected_row = 11;
        session.host.ui_ctrl.creator.activate_selected();
        assert_eq!(session.host.process_creator_overlay_actions(), 1);
        assert!(
            !session.host.ui_ctrl.creator.show_body_proxy,
            "activating row 11 must cleanly toggle Body Proxy OFF without double-toggle desync"
        );

        // Adjusting a Body Calibration slider (row 13) must auto-re-enable show_body_proxy!
        session.host.ui_ctrl.creator.selected_row = 13;
        session.host.ui_ctrl.creator.adjust_horizontal(1);
        assert_eq!(session.host.process_creator_overlay_actions(), 1);
        assert!(
            session.host.ui_ctrl.creator.show_body_proxy,
            "adjusting Body Calibration slider must immediately auto-enable Body Proxy wireframe"
        );

        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(feature = "menu")]
    #[test]
    fn f9_creator_overlay_close_via_f9_or_esc_clears_all_wireframes_and_emits_zero_3d_lines() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_f9_close_clears_wireframes_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        std::fs::create_dir_all(&game_root).unwrap();

        let mut bridge = MockBridge::default();
        let _player =
            bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let q = backlot_native::global_overlay_queue();
        let mut stale_k = Vec::new();
        let mut stale_p = Vec::new();
        q.drain_keys(128, &mut stale_k);
        q.drain_pointers(128, &mut stale_p);
        q.set_viewport_size(2560, 1440);

        let mut session = LiveBootstrapSession::start(bridge, &game_root, "RDR2.exe", 0, Some(data_root));
        session.step_once();

        let count_lines = |dl: &backlot_native::OverlayDrawList| -> usize {
            dl.commands
                .iter()
                .filter(|c| matches!(c, backlot_native::OverlayCommand::Line2D { .. }))
                .count()
        };

        // 1. Press F9 -> opens overlay + enables show_body_proxy + emits Collision Proxy header & 3D wireframes.
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x78, true, false)));
        session.step_once();
        assert!(session.host.ui_ctrl.creator.visible);
        assert!(session.host.ui_ctrl.creator.show_body_proxy);
        assert!(session.host.body_proxy_wireframe_on);
        assert!(
            session.derive_camera_projection(2560, 1440).is_some(),
            "opening F9 must activate 3D camera projection"
        );
        // Clear MockBridge's player-root listener override so derive_camera_projection uses its
        // third-person camera behind the player and projects the full body proxy wireframe.
        session.host.main_snapshot.listener_transform = None;
        let open_dl = session.host.build_overlay_draw_list(
            session.tick,
            session.derive_camera_projection(2560, 1440).as_ref(),
            2560,
            1440,
        );
        assert!(
            count_lines(&open_dl) > 80,
            "opening F9 must emit 3D body proxy wireframe Line2D commands"
        );
        assert!(open_dl.commands.iter().any(|c| matches!(
            c,
            backlot_native::OverlayCommand::Text { text, .. }
                if text.contains("CREATOR OVERLAY") && text.contains("Collision Proxy Volumes")
        )));

        // Enable ALL wireframe/debug flags before closing via F9.
        session.host.ui_ctrl.creator.show_corridor_debug = true;
        session.host.corridor_debug_wireframe_on = true;
        session.host.ui_ctrl.creator.wireframes = OverlayWireframeFlags {
            show_sockets: true,
            show_corridors: true,
            show_ik_pins: true,
            show_sdf_slice: true,
        };

        // 2. Press F9 again -> clears visibility, body proxy, corridor debug, and all wireframes -> 0 Line2D!
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x78, true, false)));
        session.step_once();
        assert!(!session.host.ui_ctrl.creator.visible);
        assert!(!session.host.ui_ctrl.creator.show_body_proxy);
        assert!(!session.host.body_proxy_wireframe_on);
        assert!(!session.host.ui_ctrl.creator.show_corridor_debug);
        assert!(!session.host.corridor_debug_wireframe_on);
        assert_eq!(
            session.host.ui_ctrl.creator.wireframes,
            OverlayWireframeFlags::default()
        );
        assert!(session.derive_camera_projection(2560, 1440).is_none());
        let closed_f9_dl = session.host.build_overlay_draw_list(
            session.tick,
            session.derive_camera_projection(2560, 1440).as_ref(),
            2560,
            1440,
        );
        assert_eq!(
            count_lines(&closed_f9_dl),
            0,
            "closing via F9 must leave 0 3D wireframe Line2D commands"
        );
        let published_f9_lines = q
            .consume_draw_list(|dl, _| count_lines(dl))
            .expect("published draw list");
        assert_eq!(published_f9_lines, 0);
        assert!(session
            .host
            .toasts
            .active()
            .iter()
            .any(|t| t.body == "Creator Overlay OFF"));

        // 3. Re-open with F9, turn all wireframes back ON, then close via ESC (0x1B) -> 0 Line2D!
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x78, true, false)));
        session.step_once();
        assert!(session.host.ui_ctrl.creator.visible);
        assert!(session.host.ui_ctrl.creator.show_body_proxy);
        session.host.ui_ctrl.creator.show_corridor_debug = true;
        session.host.corridor_debug_wireframe_on = true;
        session.host.ui_ctrl.creator.wireframes = OverlayWireframeFlags {
            show_sockets: true,
            show_corridors: true,
            show_ik_pins: true,
            show_sdf_slice: true,
        };

        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x1B, true, false)));
        session.step_once();
        assert!(!session.host.ui_ctrl.creator.visible);
        assert!(!session.host.ui_ctrl.creator.show_body_proxy);
        assert!(!session.host.body_proxy_wireframe_on);
        assert!(!session.host.ui_ctrl.creator.show_corridor_debug);
        assert!(!session.host.corridor_debug_wireframe_on);
        assert_eq!(
            session.host.ui_ctrl.creator.wireframes,
            OverlayWireframeFlags::default()
        );
        assert!(session.derive_camera_projection(2560, 1440).is_none());
        let closed_esc_dl = session.host.build_overlay_draw_list(
            session.tick,
            session.derive_camera_projection(2560, 1440).as_ref(),
            2560,
            1440,
        );
        assert_eq!(
            count_lines(&closed_esc_dl),
            0,
            "closing via ESC must leave 0 3D wireframe Line2D commands"
        );
        let published_esc_lines = q
            .consume_draw_list(|dl, _| count_lines(dl))
            .expect("published draw list");
        assert_eq!(published_esc_lines, 0);

        q.set_viewport_size(1920, 1080);
        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(feature = "menu")]
    #[test]
    fn f9_creator_overlay_key_repeat_and_pointer_jitter_guard_preserve_navigation() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_f9_repeat_jitter_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        std::fs::create_dir_all(&game_root).unwrap();

        let mut bridge = MockBridge::default();
        let _player =
            bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let q = backlot_native::global_overlay_queue();
        let mut stale_k = Vec::new();
        let mut stale_p = Vec::new();
        q.drain_keys(128, &mut stale_k);
        q.drain_pointers(128, &mut stale_p);
        q.set_viewport_size(2560, 1440);

        let mut session = LiveBootstrapSession::start(bridge, &game_root, "RDR2.exe", 0, Some(data_root));
        session.step_once();

        // Open F9 with fresh press + repeated F9 (was_down = true) in the same batch:
        // repeated F9 must NEVER toggle the overlay back OFF!
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x78, true, false)));
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x78, true, true)));
        session.step_once();
        assert!(
            session.host.ui_ctrl.creator.visible,
            "key-repeat on F9 must NEVER double-toggle Creator Overlay OFF"
        );
        assert_eq!(session.host.ui_ctrl.creator.selected_row, 0);

        // Fresh Enter toggles pause ON, but repeated Enter (was_down = true) must NOT double-toggle!
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x0D, true, false)));
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x0D, true, true)));
        session.step_once();
        assert!(
            session.host.ui_ctrl.creator.timeline.paused,
            "fresh Enter toggles Play/Pause once and repeated Enter must NOT double-toggle"
        );

        // Down arrow fresh press + 16 OS key-repeats (was_down = true) smoothly reach row 17 (Body Hip Width).
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x28, true, false)));
        for _ in 0..16 {
            assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x28, true, true)));
        }
        session.step_once();
        assert_eq!(session.host.ui_ctrl.creator.selected_row, 17);

        // Up arrow key-repeat moves up smoothly, then Down repeat returns to row 17.
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x26, true, true)));
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x26, true, true)));
        session.step_once();
        assert_eq!(session.host.ui_ctrl.creator.selected_row, 15);

        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x28, true, true)));
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x28, true, true)));
        session.step_once();
        assert_eq!(session.host.ui_ctrl.creator.selected_row, 17);

        // Right/Left key-repeat adjusts Body Hip Width slider smoothly (+4 steps = +20mm, -1 step = +15mm).
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x27, true, false)));
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x27, true, true)));
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x27, true, true)));
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x27, true, true)));
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x25, true, true)));
        session.step_once();
        assert_eq!(session.host.ui_ctrl.creator.body_hip_width_delta_mm, 15);

        // Hover row 3 with a real pointer move -> selects row 3 and anchors last_creator_pointer_pos.
        let lay = CreatorOverlayLayout::compute(2560, 1440, session.host.perf_hud_visible);
        let row3_x = (lay.x + lay.width * 0.5).round() as i16;
        let row3_y = (lay.row_y0 + 3.5 * lay.row_h).round() as i16;
        assert!(q.push_pointer(backlot_native::OverlayPointerEvent::new(
            backlot_native::OverlayPointerKind::Move,
            row3_x,
            row3_y,
            0
        )));
        session.step_once();
        assert_eq!(session.host.ui_ctrl.creator.selected_row, 3);

        // Navigate down via arrow keys to row 6.
        for _ in 0..3 {
            assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x28, true, false)));
        }
        session.step_once();
        assert_eq!(session.host.ui_ctrl.creator.selected_row, 6);

        // Stationary (0px) and 1px jittering WM_MOUSEMOVE events over row 3 must NOT snap selected_row back!
        for (dx, dy) in [(0i16, 0i16), (1, 0), (0, 1), (0, 0), (-1, 0), (0, 0)] {
            assert!(q.push_pointer(backlot_native::OverlayPointerEvent::new(
                backlot_native::OverlayPointerKind::Move,
                row3_x + dx,
                row3_y + dy,
                0
            )));
            session.step_once();
            assert_eq!(
                session.host.ui_ctrl.creator.selected_row, 6,
                "stationary/jitter Move (dx={dx}, dy={dy}) must not snap selected_row back to hovered row 3"
            );
        }

        // Intentional pointer motion (>= 2px) onto row 10 DOES move selection to row 10.
        let row10_y = (lay.row_y0 + 10.5 * lay.row_h).round() as i16;
        assert!(q.push_pointer(backlot_native::OverlayPointerEvent::new(
            backlot_native::OverlayPointerKind::Move,
            row3_x,
            row10_y,
            0
        )));
        session.step_once();
        assert_eq!(session.host.ui_ctrl.creator.selected_row, 10);

        q.set_viewport_size(1920, 1080);
        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(feature = "menu")]
    #[test]
    fn f9_creator_overlay_hip_width_slider_updates_resolved_profile_and_pelvis_wireframe_immediately() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_f9_hip_width_wireframe_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        std::fs::create_dir_all(&game_root).unwrap();

        let mut bridge = MockBridge::default();
        let player =
            bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let anatomy_key = AnatomyIdentityKey {
            ped_model_hash: 0x00A1_B2C3_D4E5_F601,
            base_body_upper_hash: 0,
            base_body_lower_hash: 0,
            skeleton_sig_hash: 0,
            weight_bucket_q: 0,
        };
        assert!(bridge.set_actor_anatomy_key(player, anatomy_key));

        let _overlay_guard = OVERLAY_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let q = backlot_native::global_overlay_queue();
        let mut stale_k = Vec::new();
        let mut stale_p = Vec::new();
        q.drain_keys(128, &mut stale_k);
        q.drain_pointers(128, &mut stale_p);
        q.set_viewport_size(2560, 1440);

        let mut session = LiveBootstrapSession::start(bridge, &game_root, "RDR2.exe", 0, Some(data_root));
        session.step_once();

        // Open Creator Overlay with F9 so Body Proxy wireframe is active.
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x78, true, false)));
        session.step_once();
        assert!(session.host.ui_ctrl.creator.visible);
        assert!(session.host.ui_ctrl.creator.show_body_proxy);

        let cam = backlot_native::CameraProjection::from_pose(
            [0.0, -3.5, 1.4],
            [0.0, 1.0, -0.1],
            [0.0, 0.0, 1.0],
            60.0,
            2560,
            1440,
        );

        let green_pelvis_x_span = |dl: &backlot_native::OverlayDrawList| -> f32 {
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            for cmd in &dl.commands {
                if let backlot_native::OverlayCommand::Line2D {
                    x0, x1, color, ..
                } = cmd
                {
                    if *color == backlot_native::OverlayColor::GREEN {
                        min_x = min_x.min(*x0).min(*x1);
                        max_x = max_x.max(*x0).max(*x1);
                    }
                }
            }
            max_x - min_x
        };

        let before_hip_mm = session
            .host
            .runner
            .body_profiles()
            .resolve_readonly(anatomy_key, SkeletonMetrics::preset_average(), &[])
            .directional_mm
            .hip_width_mm;
        let dl_before = session
            .host
            .build_overlay_draw_list(session.tick, Some(&cam), 2560, 1440);
        let span_before = green_pelvis_x_span(&dl_before);
        assert!(span_before > 10.0, "pelvis wireframe must project visibly");

        // Select row 17 (Body Hip Width) and press Right 10 times (+50 mm) via key events + repeat.
        session.host.ui_ctrl.creator.selected_row = 17;
        assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x27, true, false)));
        for _ in 0..9 {
            assert!(q.push_key(backlot_native::OverlayKeyEvent::key(0x27, true, true)));
        }
        session.step_once();

        let after_hip_mm = session
            .host
            .runner
            .body_profiles()
            .resolve_readonly(anatomy_key, SkeletonMetrics::preset_average(), &[])
            .directional_mm
            .hip_width_mm;
        assert_eq!(
            after_hip_mm,
            before_hip_mm + 50,
            "adjusting Body Hip Width (row 17) must immediately update resolved hip_width_mm"
        );

        let dl_after = session
            .host
            .build_overlay_draw_list(session.tick, Some(&cam), 2560, 1440);
        let span_after = green_pelvis_x_span(&dl_after);
        assert!(
            span_after > span_before + 10.0,
            "pelvis ellipsoid wireframe width must grow immediately (before={span_before:.2}px, after={span_after:.2}px)"
        );

        q.set_viewport_size(1920, 1080);
        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn custom_body_ipc_loads_bmesh_skins_morphs_and_clears_cleanly() {
        let _mesh_guard = CUSTOM_MESH_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_actor = bridge.spawn_actor(42, TransformPod::IDENTITY, skel, false);
        bridge.set_actor_bones(h_actor, default_biped_bones(TransformPod::IDENTITY, skel));

        let mut host = RuntimeHost::new(bridge, &[]);
        host.main_snapshot = WorldSnapshot::with_capacity(2, 64, 1, 1);
        host.bridge.capture_snapshot(1, &mut host.main_snapshot);

        // Save the generated 3-orifice `.bmesh` from custom-body-qa (or construct a compact valid asset).
        let repo_bmesh = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/body.bmesh");
        assert!(
            repo_bmesh.is_file(),
            "expected custom-body-qa body.bmesh at {}",
            repo_bmesh.display()
        );

        let resp_bind = host.apply_custom_body_request(
            u64::from(h_actor.raw),
            Some(repo_bmesh.to_string_lossy().into_owned()),
            true,
            true,
        );
        match resp_bind {
            StudioIpcResponse::CustomBodyStatus {
                ok,
                actor_handle,
                active,
                vertex_count,
                morph_count,
                ..
            } => {
                assert!(ok && active);
                assert_eq!(actor_handle, u64::from(h_actor.raw));
                assert!(vertex_count > 100);
                assert_eq!(morph_count, 15);
            }
            other => panic!("unexpected bind response: {other:?}"),
        }

        // Verify custom mesh queue received non-empty vertices, indices, and cutaway flag.
        let custom_q = backlot_native::global_custom_mesh_queue();
        let guard = custom_q.acquire_packet();
        assert_eq!(guard.actors.len(), 1);
        assert!(guard.vertices.len() > 100);
        assert!(!guard.indices.is_empty());
        assert_eq!(
            guard.actors[0].flags & backlot_native::CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE,
            backlot_native::CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE
        );
        drop(guard);

        // Clear and confirm empty packet clears custom draws cleanly.
        let resp_clear = host.apply_custom_body_request(u64::from(h_actor.raw), None, false, false);
        assert!(matches!(
            resp_clear,
            StudioIpcResponse::CustomBodyStatus {
                ok: true,
                active: false,
                ..
            }
        ));
        let guard_after = custom_q.acquire_packet();
        assert!(guard_after.actors.is_empty());
    }

    #[test]
    fn hide_vanilla_hides_the_actor_only_while_its_custom_body_is_drawn() {
        use backlot_bridge::ipc::{LiveNativeArg, LiveNativeCallResult};
        use backlot_native::PostPresentMeshPolicy;

        /// `MockBridge` plus a log of every `SET_ENTITY_VISIBLE` the runtime issues.
        #[derive(Debug)]
        struct VisibilityBridge {
            inner: MockBridge,
            calls: Arc<Mutex<Vec<(u32, bool)>>>,
        }

        impl GameBridge for VisibilityBridge {
            fn capabilities(&self) -> BridgeCapabilities {
                self.inner.capabilities()
            }
            fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
                self.inner.capture_snapshot(tick, out);
            }
            fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32 {
                self.inner.execute_commands(tick, cmds)
            }
            fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
                self.inner.anim_dict_status(dict)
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
            fn invoke_live_native(
                &mut self,
                name_or_hash: &str,
                args: &[LiveNativeArg],
            ) -> LiveNativeCallResult {
                let ok = match (name_or_hash, args) {
                    ("SET_ENTITY_VISIBLE", [LiveNativeArg::Int(raw), LiveNativeArg::Bool(v)]) => {
                        self.calls.lock().unwrap().push((*raw as u32, *v));
                        true
                    }
                    _ => false,
                };
                LiveNativeCallResult {
                    ok,
                    native_name: name_or_hash.to_string(),
                    ..LiveNativeCallResult::default()
                }
            }
        }

        /// Puts the process-wide post-Present policy back even if an assertion fails.
        struct RestorePolicy;
        impl Drop for RestorePolicy {
            fn drop(&mut self) {
                backlot_native::global_custom_mesh_queue()
                    .set_post_present_mesh_policy(PostPresentMeshPolicy::DebugCutawayOnly);
            }
        }

        let _mesh_guard = CUSTOM_MESH_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore_policy = RestorePolicy;
        let queue = backlot_native::global_custom_mesh_queue();
        queue.set_post_present_mesh_policy(PostPresentMeshPolicy::DebugCutawayOnly);

        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut inner = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let actor = inner.spawn_actor(42, TransformPod::IDENTITY, skel, false);
        inner.set_actor_bones(actor, default_biped_bones(TransformPod::IDENTITY, skel));
        let mut host = RuntimeHost::new(
            VisibilityBridge {
                inner,
                calls: Arc::clone(&calls),
            },
            &[],
        );

        let bmesh = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/body.bmesh")
            .to_string_lossy()
            .into_owned();
        let log = || calls.lock().unwrap().clone();
        let hide = (actor.raw, false);
        let show = (actor.raw, true);
        // Stands in for the DX12 present hook reporting one completed custom-mesh draw.
        let renderer_draws = |tick: u64| queue.record_gpu_draw(tick, 1, 3, 3, false);
        let tick = std::cell::Cell::new(0u64);
        let step = |host: &mut RuntimeHost<VisibilityBridge>| {
            tick.set(tick.get() + 1);
            assert!(host.guarded_tick(tick.get()));
            tick.get()
        };
        let bind = |host: &mut RuntimeHost<VisibilityBridge>, cutaway: bool| {
            let resp =
                host.apply_custom_body_request(u64::from(actor.raw), Some(bmesh.clone()), true, cutaway);
            assert!(
                matches!(resp, StudioIpcResponse::CustomBodyStatus { ok: true, active: true, .. }),
                "{resp:?}"
            );
        };
        step(&mut host);

        // 1. The reported bug: `hide_vanilla` on a body the overlay policy does not draw. The
        //    vanilla actor must stay visible, even with the renderer busy drawing other things.
        bind(&mut host, false);
        for _ in 0..3 {
            let t = step(&mut host);
            renderer_draws(t);
        }
        assert_eq!(log(), vec![], "nothing replaces the actor, so it must not be hidden");
        for _ in 0..=CUSTOM_BODY_DRAW_GRACE_TICKS + 1 {
            step(&mut host);
        }

        // 2. A drawable (cutaway) body is published, but no renderer has drawn it yet.
        bind(&mut host, true);
        for _ in 0..3 {
            step(&mut host);
        }
        assert_eq!(log(), vec![], "published is not drawn: no renderer has reported a draw");

        // 3. The renderer draws it: now, and only now, the vanilla actor is hidden. Once.
        for _ in 0..4 {
            let t = step(&mut host);
            renderer_draws(t);
        }
        assert_eq!(log(), vec![hide]);

        // 4. The renderer stops. Within the grace window nothing changes; past it the actor is
        //    shown again.
        for _ in 0..CUSTOM_BODY_DRAW_GRACE_TICKS {
            step(&mut host);
        }
        assert_eq!(log(), vec![hide], "a few ticks without a draw is normal");
        step(&mut host);
        step(&mut host);
        assert_eq!(log(), vec![hide, show], "nothing is drawing: the actor must come back");

        // 5. Drawing resumes, then the body stops being drawable (cutaway off under the
        //    debug-only policy). Visibility is restored in the same call, not a tick later.
        renderer_draws(tick.get());
        step(&mut host);
        assert_eq!(log(), vec![hide, show, hide]);
        bind(&mut host, false);
        assert_eq!(log(), vec![hide, show, hide, show]);

        // 6. An orderly shutdown un-hides through a native...
        queue.set_post_present_mesh_policy(PostPresentMeshPolicy::ForceAllCustomBodies);
        renderer_draws(tick.get());
        step(&mut host);
        assert_eq!(log(), vec![hide, show, hide, show, hide]);
        host.restore_native_state(tick.get());
        assert_eq!(log(), vec![hide, show, hide, show, hide, show]);
        assert!(host.active_custom_bodies.is_empty());

        // 7. ...but a safety-gate trip must not: after `halt_without_native_output` no native is
        //    issued for the hidden actor, not even when the host is dropped.
        bind(&mut host, true);
        renderer_draws(tick.get());
        step(&mut host);
        assert_eq!(log().len(), 7);
        assert_eq!(log().last(), Some(&hide));
        host.halt_without_native_output(tick.get());
        assert!(host.active_custom_bodies.is_empty());
        drop(host);
        assert_eq!(log().len(), 7, "a tripped gate allows no native, restore included");
        assert!(queue.acquire_packet().actors.is_empty());
    }

    #[test]
    fn epic26_direct_touch_and_tether_work_via_lua_host_and_ipc() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.epic26_runtime"
name = "Epic 26 Runtime"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "solo"
display_name = "Solo"
entry_node = "hold"

[[scenes.roles]]
slot = "actor"

[[scenes.nodes]]
id = "hold"
duration_sec = 5.0
looping = true
  [[scenes.nodes.clips]]
  role = "actor"
  anim_dict = "t@epic26_rt"
  anim_clip = "hold"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let h_player = bridge.spawn_actor(
            10,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        bridge.set_actor_bones(
            h_player,
            default_biped_bones(TransformPod::IDENTITY, SkeletonMetrics::preset_average()),
        );
        let mut host = RuntimeHost::new(bridge, &[pack]);
        assert!(host.guarded_tick(1));

        let start_resp = host.apply_start_scene_ipc("test.epic26_runtime:solo", &[1]);
        assert!(matches!(start_resp, StudioIpcResponse::ActionAck { ok: true, .. }));

        // Advance past approach into Playing.
        assert!(host.guarded_tick(2));
        assert!(host.guarded_tick(3));

        // IPC direct-touch grab + XPBD tether drive active scene cleanly.
        let grab_resp = host.apply_direct_touch_grab_ipc(
            None,
            1,
            "SKEL_R_Hand",
            [0.35, -0.45, 1.25],
            Some(1.1),
            false,
        );
        assert!(matches!(grab_resp, StudioIpcResponse::ActionAck { ok: true, .. }));

        let tether_resp = host.apply_xpbd_tether_ipc(
            None,
            42,
            1,
            "SKEL_L_Hand",
            [0.0, -1.0, 1.2],
            0.35,
            0.0,
            false,
        );
        assert!(matches!(tether_resp, StudioIpcResponse::ActionAck { ok: true, .. }));

        assert!(host.guarded_tick(4));

        let effs = host.bridge.actor_six_dof_effectors(h_player).unwrap();
        assert!(
            effs.contains_key(&resolve_bone_id("SKEL_R_Hand")),
            "expected Direct Touch 6-DoF effector on SKEL_R_Hand via IPC: {effs:?}"
        );
        assert!(
            effs.contains_key(&resolve_bone_id("SKEL_L_Hand")),
            "expected XPBD tether 6-DoF effector on SKEL_L_Hand via IPC: {effs:?}"
        );
    }

    #[test]
    fn epic27_live_pose_composer_keyframe_scrub_and_export_via_ipc() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_player = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        bridge.set_actor_bones(h_player, default_biped_bones(TransformPod::IDENTITY, skel));

        let b_tf = TransformPod {
            position: [0.0, -0.8, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        let h_partner = bridge.spawn_actor(2, b_tf, skel, false);
        bridge.set_actor_bones(h_partner, default_biped_bones(b_tf, skel));

        let mut host = RuntimeHost::new(bridge, &[]);
        assert!(host.guarded_tick(1));

        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        let mk_req = |action: &str, time_sec: Option<f32>, out_dir: Option<String>| {
            ipc_server::PendingPoseComposer {
                action: action.to_string(),
                clip_id: Some("ipc_duet".to_string()),
                pack_id: Some("acme.composer.ipc".to_string()),
                fps: Some(30),
                looping: Some(true),
                time_sec,
                out_dir,
                roles: vec!["initiator".to_string(), "target".to_string()],
                reply: tx.clone(),
            }
        };

        assert!(matches!(
            host.apply_pose_composer_ipc(&mk_req("start", None, None)),
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));
        assert!(matches!(
            host.apply_pose_composer_ipc(&mk_req("keyframe", Some(0.0), None)),
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));

        // Perturb partner right arm slightly and capture second keyframe at 1.0s.
        let mut moved_bones = default_biped_bones(b_tf, skel);
        for (bid, tf) in &mut moved_bones {
            if *bid == resolve_bone_id("SKEL_R_Hand") {
                tf.position[2] += 0.25;
            }
        }
        host.bridge.set_actor_bones(h_partner, moved_bones);
        assert!(host.guarded_tick(2));
        assert!(matches!(
            host.apply_pose_composer_ipc(&mk_req("keyframe", Some(1.0), None)),
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));

        // Scrub to mid-frame 0.5s and verify pending ApplyBonePoseOverrides commands for both roles.
        assert!(matches!(
            host.apply_pose_composer_ipc(&mk_req("scrub", Some(0.5), None)),
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));
        let has_scrub_overrides = host.pending_init_cmds.iter().any(|c| {
            matches!(
                c,
                SceneCommand::ApplyBonePoseOverrides { actor, overrides, .. }
                    if (*actor == h_player || *actor == h_partner) && !overrides.is_empty()
            )
        });
        assert!(has_scrub_overrides, "scrub must queue ApplyBonePoseOverrides");

        let export_dir = std::env::temp_dir().join(format!(
            "backlot_epic27_composer_ipc_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&export_dir);
        assert!(matches!(
            host.apply_pose_composer_ipc(&mk_req(
                "export",
                None,
                Some(export_dir.display().to_string())
            )),
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));

        let bclip_a = backlot_stage::Bclip::load_from_file(
            &export_dir.join("clips/ipc_duet_initiator.bclip"),
        )
        .expect("load initiator bclip");
        assert_eq!(bclip_a.header.frame_count, 31);
        let manifest_raw =
            std::fs::read_to_string(export_dir.join("manifest.toml")).expect("read manifest");
        let manifest =
            backlot_stage::parse_manifest_toml(&manifest_raw).expect("parse exported manifest");
        let lint = backlot_stage::lint_manifest(&manifest);
        assert!(
            !lint
                .iter()
                .any(|i| matches!(i.severity, backlot_stage::LintSeverity::Error)),
            "exported composer manifest must lint cleanly: {lint:?}"
        );
        let rt_json =
            std::fs::read_to_string(export_dir.join("ipc_duet.composer.json")).expect("read json");
        let rt_sess: backlot_stage::PoseComposerSession =
            serde_json::from_str(&rt_json).expect("deserialize composer json");
        assert_eq!(rt_sess.keyframes.len(), 2);

        let _ = std::fs::remove_dir_all(&export_dir);
    }

    #[test]
    fn vs4_world_physics_euphoria_and_environment_primitives_work_via_lua() {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_player = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        let h_npc = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);
        bridge.set_environment(backlot_bridge::EnvironmentTelemetrySnapshot {
            weather_hash: hash_canonical_str("thunder"),
            precipitation_norm: 0.9,
            wetness_norm: 0.8,
            time_of_day_sec: 79_200,
            ambient_light_norm: 0.2,
            interior_id: 17,
            ground_material_hash: hash_canonical_str("wet_cobble"),
        });

        let lua_src = r#"
            function on_tick_1hz(ev)
                local env = host.get_environment()
                if ev.actor_handle ~= 0 and env.wetness > 0.5 and env.interior_id == 17 then
                    local ok_e = host.trigger_euphoria(ev.actor_handle, "stagger", 350, 0.4)
                    local ok_i = host.apply_actor_impulse(ev.actor_handle, 500.0, 0.0, 0.0, "SKEL_Spine2")
                    local ok_w = host.set_wanted_level(3)
                    local ok_s = host.emit_shocking_event("rumble", 1.0, 2.0, 0.0, 20.0, ev.actor_handle)
                    local ok_r = host.instruct_ped_reaction(ev.actor_handle, "investigate", ev.actor_handle)
                    if ok_e and ok_i and ok_w and ok_s and ok_r then
                        return "handled"
                    end
                end
                return "pass_through"
            end
        "#;

        let plugin_dir =
            std::env::temp_dir().join(format!("backlot_vs4_lua_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&plugin_dir);
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("vs4.test.lua"), lua_src).unwrap();

        let mut host = RuntimeHost::new(bridge, &[]);
        let report = host
            .reload_lua_plugins_from_dir(&plugin_dir)
            .expect("load vs4 lua plugin");
        assert_eq!(report.reloaded_count, 1);
        assert_eq!(report.failure_count, 0);

        assert!(host.guarded_tick(1));
        assert!(host.guarded_tick(2));

        let npc_opaque = pack_opaque_handle(h_npc.raw, h_npc.gen);
        let ev = HookEvent::new(HookKind::OnTick1Hz, 2, 0, npc_opaque, 0);
        assert_eq!(host.dispatch_hook(&ev), Ok(HookResult::Handled));
        assert!(host.guarded_tick(3));

        assert_eq!(host.bridge.wanted_level(), 3);
        let imps = host.bridge.applied_impulses();
        assert_eq!(imps.len(), 1);
        assert_eq!(imps[0].0, h_npc);
        let imp_len =
            (imps[0].1[0] * imps[0].1[0] + imps[0].1[1] * imps[0].1[1] + imps[0].1[2] * imps[0].1[2])
                .sqrt();
        assert!(
            (imp_len - backlot_stage::MAX_SAFE_IMPULSE_NS).abs() < 0.05,
            "excessive impulse must clamp to MAX_SAFE_IMPULSE_NS, got {imp_len}"
        );
        assert_eq!(host.bridge.emitted_shocking_events().len(), 1);
        assert_eq!(host.bridge.instructed_reactions().len(), 1);
        let _ = h_player;
        let _ = std::fs::remove_dir_all(&plugin_dir);
    }

    #[test]
    fn vs2_gbuffer_deform_queue_wires_native_entity_ptrs_temporal_velocity_and_debug_only_policy() {
        let _mesh_guard = CUSTOM_MESH_QUEUE_TEST_GUARD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_actor = bridge.spawn_actor(42, TransformPod::IDENTITY, skel, false);
        bridge.set_actor_bones(h_actor, default_biped_bones(TransformPod::IDENTITY, skel));
        let ptr_val = 0x0000_7FF0_CAFE_4200u64;
        let vb_hash = 0x1122_3344_5566_7788u64;
        bridge.set_actor_native_binding(h_actor, ptr_val, 0xCAFE);

        let mut host = RuntimeHost::new(bridge, &[]);
        host.main_snapshot = WorldSnapshot::with_capacity(2, 64, 1, 1);
        host.bridge.capture_snapshot(1, &mut host.main_snapshot);

        // Bind a custom body WITHOUT cutaway_mode: default DebugCutawayOnly policy must suppress
        // post-Present overlay publication so shipping bodies never render x-ray clay over RAGE.
        let repo_bmesh = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/body.bmesh");
        assert!(repo_bmesh.is_file());
        let resp_no_cut = host.apply_custom_body_request(
            u64::from(h_actor.raw),
            Some(repo_bmesh.to_string_lossy().into_owned()),
            false,
            false,
        );
        assert!(matches!(
            resp_no_cut,
            StudioIpcResponse::CustomBodyStatus { ok: true, active: true, .. }
        ));
        let custom_q = backlot_native::global_custom_mesh_queue();
        assert_eq!(
            custom_q.post_present_mesh_policy(),
            backlot_native::PostPresentMeshPolicy::DebugCutawayOnly
        );
        if custom_q.has_published() {
            assert!(
                custom_q.acquire_packet().actors.is_empty(),
                "non-cutaway custom body must not draw post-Present under DebugCutawayOnly"
            );
        }

        // Enabling cutaway publishes strictly for debug cutaway inspection.
        let resp_cut = host.apply_custom_body_request(
            u64::from(h_actor.raw),
            Some(repo_bmesh.to_string_lossy().into_owned()),
            false,
            true,
        );
        assert!(matches!(
            resp_cut,
            StudioIpcResponse::CustomBodyStatus { ok: true, active: true, .. }
        ));
        assert_eq!(custom_q.acquire_packet().actors.len(), 1);
        let _ = host.apply_custom_body_request(u64::from(h_actor.raw), None, false, false);

        // Inject an active Tier 2 deform field for h_actor across two ticks and verify
        // RuntimeHost resolves the native CPed* and carries previous-tick primitives forward.
        let pod_t1 = backlot_stage::DeformFieldPod::new(
            backlot_stage::DeformPrimitiveKind::Indent,
            [0.0, 0.0, 1.0],
            0.12,
            [0.0, 1.0, 0.0],
            0.015,
            [0.0; 3],
            2.0,
            0,
            backlot_stage::DEFORM_REGION_ALL,
            0,
        );
        let pod_t2 = backlot_stage::DeformFieldPod::new(
            backlot_stage::DeformPrimitiveKind::Indent,
            [0.0, 0.0, 1.0],
            0.12,
            [0.0, 1.0, 0.0],
            0.028,
            [0.0; 3],
            2.0,
            0,
            backlot_stage::DEFORM_REGION_ALL,
            0,
        );

        let mut publish_tick = |tick: u64, pod: backlot_stage::DeformFieldPod| {
            host.curr_tier2_snapshot.clear_for_tick(
                tick,
                backlot_native::Tier2GraphicsBackend::DirectX12,
            );
            host.curr_tier2_snapshot.set_previous_frame(
                host.prev_tier2_snapshot.tick,
                &host.prev_tier2_snapshot.actors,
                &host.prev_tier2_snapshot.primitives,
            );
            let (ep, _signature) = host
                .bridge
                .resolve_actor_native_binding(h_actor)
                .expect("mock native binding");
            let npod = backlot_native::NativeDeformFieldPod::from_bytes(&pod.to_bytes());
            let _ = host.curr_tier2_snapshot.push_actor_primitives(
                backlot_native::Tier2ActorBinding {
                    actor: h_actor,
                    actor_slot: 0,
                    actor_entity_ptr: ep,
                    vertex_buffer_hash: 0,
                    primitive_offset: 0,
                    primitive_count: 0,
                    tier1_region_mask: 0,
                },
                &[npod],
            );
            assert!(backlot_native::global_deform_queue().publish_snapshot(&host.curr_tier2_snapshot));
            host.prev_tier2_snapshot
                .copy_from_reusing_capacity(&host.curr_tier2_snapshot);
        };

        publish_tick(10, pod_t1);
        publish_tick(11, pod_t2);

        let snap = backlot_native::global_deform_queue().acquire_snapshot();
        assert_eq!(snap.tick, 11);
        assert_eq!(snap.prev_tick, 10);
        assert_eq!(snap.actors.len(), 1);
        assert_eq!(snap.actors[0].actor_entity_ptr, ptr_val);
        assert_eq!(snap.actors[0].vertex_buffer_hash, 0);
        assert_eq!(snap.prev_actors.len(), 1);
        assert_eq!(snap.prev_primitives.len(), 1);

        let mut cache = backlot_native::NativeGBufferDeformCache::new();
        let cand = backlot_native::SkinningBufferCandidate {
            actor_entity_ptr: ptr_val,
            vertex_buffer_hash: vb_hash,
            vertex_count: 16_000,
            region_mask_filter: 0xFFFF_FFFF,
        };
        assert!(matches!(
            cache.evaluate_draw(
                backlot_native::RageRenderPassKind::ShadowCascade,
                &cand,
                &snap
            ),
            backlot_native::GBufferDeformDecision::SkipBackgroundPed
        ));
        assert!(matches!(
            cache.evaluate_draw(
                backlot_native::RageRenderPassKind::GBufferOpaque,
                &cand,
                &snap
            ),
            backlot_native::GBufferDeformDecision::SkipBackgroundPed
        ));
    }

    #[test]
    fn vs3_fidevice_lazy_xml_patching_garment_layering_and_npc_modular_grafting() {
        let tmp = std::env::temp_dir().join(format!("backlot_vs3_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        std::fs::create_dir_all(&game_root).unwrap();
        std::fs::write(game_root.join("RDR2.exe"), b"MZ").unwrap();
        let paths = BacklotPaths::resolve(&game_root, Some(data_root));
        paths.ensure_dirs().unwrap();

        let pack_dir = paths.packs_dir.join("vs3_pack");
        std::fs::create_dir_all(pack_dir.join("vfs/bodies")).unwrap();
        let mut rsc7 = vec![0u8; 32];
        rsc7[0..4].copy_from_slice(&backlot_vfs::RSC7_MAGIC.to_le_bytes());
        rsc7[4..8].copy_from_slice(&7u32.to_le_bytes());
        rsc7[8..12].copy_from_slice(&1u32.to_le_bytes());
        rsc7[12..16].copy_from_slice(&1u32.to_le_bytes());
        rsc7[16..].copy_from_slice(b"GRAFT_PELVIS_YDD");
        std::fs::write(pack_dir.join("vfs/bodies/graft_pelvis.ydd"), &rsc7).unwrap();

        std::fs::write(
            pack_dir.join("manifest.toml"),
            r#"
schema_version = 1

[pack]
id = "acme.vs3-graft"
name = "VS3 FiDevice & Graft Pack"
version = "0.1.0"
authors = ["Backlot Tests"]
min_framework_version = "0.1.0"

[[vfs_mounts]]
virtual_path = "platform:/models/cdimages/graft_pelvis.ydd"
source_path = "vfs/bodies/graft_pelvis.ydd"
priority = 10

[[meta_patches]]
id = "metaped_slot_patch"
domain = "metapeds"
target_virtual_path = "common:/data/metapeds.ymt"
record_key = "a_f_m_valtownfolk_01"
ops = [{ op = "set_field", field = "BareBodyHash", value = 998877 }]
"#,
        )
        .unwrap();

        let bridge = MockBridge::new(1.0 / 60.0);
        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_from_paths(&paths, 1).expect("load_from_paths");

        let old_generation = host.manifests.current().generation;
        let old_snapshot = Arc::clone(&host.vfs_snapshot);
        std::fs::remove_file(pack_dir.join("vfs/bodies/graft_pelvis.ydd")).unwrap();
        assert!(host.reload_packs_from_paths_with_skip(&paths, &BTreeSet::new(), 2).is_err());
        assert_eq!(old_generation, host.manifests.current().generation);
        assert!(Arc::ptr_eq(&old_snapshot, &host.vfs_snapshot));
        assert_eq!(
            host.vfs_snapshot.read_virtual("platform:/models/cdimages/graft_pelvis.ydd").unwrap(),
            Some(rsc7)
        );

        // Guardrail #2: unmounted base file is NOT shadowed by an empty MetaDocument in vfs_snapshot.
        assert_eq!(
            host.vfs_snapshot
                .read_virtual("common:/data/metapeds.ymt")
                .unwrap(),
            None
        );
        assert!(host
            .fi_device
            .has_override_or_patch("common:/data/metapeds.ymt"));
        assert!(host
            .fi_device
            .has_override_or_patch("platform:/models/cdimages/graft_pelvis.ydd"));

        // Opening mounted RSC7 graft YDD streams via zero-alloc ReadBulk.
        let h_ydd = host
            .fi_device
            .open_preloaded("platform:/models/cdimages/graft_pelvis.ydd")
            .unwrap()
            .expect("mounted ydd handle");
        assert_eq!(host.fi_device.rsc7_info(h_ydd).unwrap().version, 7);
        let mut buf = [0u8; 16];
        assert_eq!(host.fi_device.read_bulk(h_ydd, 16, &mut buf), 16);
        assert_eq!(&buf, b"GRAFT_PELVIS_YDD");
        assert!(host.fi_device.close(h_ydd));

        // Opening unmounted metapeds.ymt with RAGE's native XML bytes lazily applies the patch
        // while preserving nested <Item> sub-elements and opening attributes.
        let vanilla_ymt = r#"<CPedModelInfo__InitDataList><Item type="CPedModelInfo__InitData"><Name>a_f_m_valtownfolk_01</Name><Sub><Item><Tag>keep</Tag></Item></Sub></Item></CPedModelInfo__InitDataList>"#;
        let h_ymt = host
            .fi_device
            .open_with_base("common:/data/metapeds.ymt", || {
                Some(vanilla_ymt.as_bytes().to_vec())
            })
            .unwrap()
            .expect("lazy ymt handle");
        let ymt_len = host.fi_device.file_size(h_ymt).unwrap();
        let mut ymt_bytes = vec![0u8; ymt_len];
        assert_eq!(host.fi_device.read_bulk(h_ymt, 0, &mut ymt_bytes), ymt_len);
        let patched = String::from_utf8(ymt_bytes).unwrap();
        assert!(patched.contains("<Item type=\"CPedModelInfo__InitData\">"));
        assert!(patched.contains("<Tag>keep</Tag>"));
        assert!(patched.contains("<BareBodyHash value=\"998877\" />"));
        assert!(host.fi_device.close(h_ymt));

        // Guardrail #4: dynamic NPC inspection + skin-matched graft vs GTA VI zero-graft.
        let sample = backlot_stage::StagedBodyMeshSample {
            pelvis_local_vertices: vec![[-0.16, -0.09, -0.05], [0.16, 0.11, -0.085]],
            sub1_mouth_landmarks_head_local: vec![[0.0, -0.08, -0.036]],
            native_corridor_vertex_count: 0,
            skeleton_height_scale: 1.0,
        };
        let decision = backlot_stage::plan_npc_modular_graft(
            EntityHandle::new(9, 1),
            &sample,
            backlot_stage::PedNativeSkinShaderBinding {
                palette_hash: 0x1234,
                tint0: 2,
                ..Default::default()
            },
            false,
            &[backlot_stage::ModularGraftComponentSpec {
                target: backlot_stage::ModularGraftAttachTarget::PelvisLower,
                vfs_virtual_path: "platform:/models/cdimages/graft_pelvis.ydd".into(),
                attach_bone_name: "SKEL_Pelvis".into(),
                metaped_drawable_hash: 0x5678,
                perimeter_snap_radius_m: 0.04,
            }],
        );
        assert!(matches!(
            decision,
            backlot_stage::ModularGraftDecision::AttachSkinMatchedGraft(_)
        ));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn m3_prompt_owner_routing_l2_visibility_pagination_and_world_reputation_e2e() {
        let tmp = std::env::temp_dir().join(format!("backlot_m3_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let paths = BacklotPaths::resolve(&tmp, Some(tmp.join("data")));
        std::fs::create_dir_all(&paths.packs_dir).unwrap();
        std::fs::create_dir_all(&paths.plugins_dir).unwrap();
        std::fs::create_dir_all(&paths.user_dir).unwrap();

        // Plugin 1: registers a greedy global on_prompt_selected listener first (lower priority order if same,
        // or earlier load order), plus registers prompt `p1` + conditional prompt `p5`.
        let p_greedy = paths.plugins_dir.join("mod_greedy");
        std::fs::create_dir_all(&p_greedy).unwrap();
        std::fs::write(
            p_greedy.join("plugin.toml"),
            r#"id = "community.greedy"
name = "Greedy"
version = "1.0.0"
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            p_greedy.join("main.lua"),
            r#"host.register_prompt("p1", "", "Prompt 1", "INPUT_CONTEXT", 40)
host.register_native_prompt("p5", "Focus Conditional", { input_hint = "INPUT_CONTEXT", priority = 5, visible = false, enabled = true })

function on_l2_prompt(ev)
  host.set_prompt_state("p5", ev.actor_handle ~= 0, true)
end

function on_prompt_selected(ev)
  -- Greedy handler returns "handled" for EVERYTHING; owner-first routing should still let mod_owner handle p2!
  if ev.param_hash == host.intern("p2") then
    host.set_save_data("hijacked_p2", "yes")
  end
  return "handled"
end
"#,
        )
        .unwrap();

        // Plugin 2: owns `p2`, `p3`, `p4`, and adjusts world reputation on selection of `p2`.
        let p_owner = paths.plugins_dir.join("mod_owner");
        std::fs::create_dir_all(&p_owner).unwrap();
        std::fs::write(
            p_owner.join("plugin.toml"),
            r#"id = "community.owner"
name = "Owner"
version = "1.0.0"
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            p_owner.join("main.lua"),
            r#"host.register_prompt("p2", "", "Prompt 2", "INPUT_CONTEXT_X", 30)
host.register_prompt("p3", "", "Prompt 3", "INPUT_CONTEXT_Y", 20)
host.register_prompt("p4", "", "Prompt 4", "INPUT_CONTEXT_B", 10)

function on_prompt_selected(ev)
  if ev.param_hash == host.intern("p2") then
    local rep = host.get_world_reputation()
    host.set_save_data("seen_rep_before", tostring(rep))
    host.adjust_world_reputation(25)
    host.set_save_data("owner_handled_p2", "yes")
    return "handled"
  end
end
"#,
        )
        .unwrap();

        let mut bridge = MockBridge::default();
        bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let target = bridge
            .spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        bridge.set_world_reputation(40);
        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_from_paths(&paths, 0).unwrap();

        // Tick 1: both mods registered prompts (`p1..p4` visible, `p5` hidden) -> 4 visible > MAX (3),
        // so native prompts show page 0 (`p1`, `p2`, `p3` + `More...` = 4 native slots).
        assert!(host.guarded_tick(1));
        assert_eq!(host.bridge.active_native_prompt_count(), 4);
        assert!(host.bridge.native_prompt_state(hash_canonical_str("p1")).is_some());
        assert!(host.bridge.native_prompt_state(hash_canonical_str("p2")).is_some());
        assert!(host.bridge.native_prompt_state(hash_canonical_str("p3")).is_some());
        assert!(
            host.bridge
                .native_prompt_state(backlot_sdk::PROMPT_MORE_PAGE_ID_HASH)
                .is_some()
        );
        assert!(host.bridge.native_prompt_state(hash_canonical_str("p5")).is_none());

        // Trigger "More..." -> advances to page 1 (`p4` + `More...` = 2 native slots).
        host.bridge
            .trigger_prompt_completed(backlot_sdk::PROMPT_MORE_PAGE_ID_HASH);
        assert!(host.guarded_tick(2));
        assert_eq!(host.bridge.active_native_prompt_count(), 2);
        assert!(host.bridge.native_prompt_state(hash_canonical_str("p4")).is_some());
        assert!(host.bridge.native_prompt_state(hash_canonical_str("p1")).is_none());

        // Trigger `p2` -> owner-first routing gives `community.owner` priority before `community.greedy`,
        // sees initial world_reputation = 40, adjusts by +25 -> 65.
        host.bridge
            .trigger_prompt_completed(hash_canonical_str("p2"));
        assert!(host.guarded_tick(3));
        assert_eq!(host.bridge.world_reputation(), 65);
        host.flush_cast_worker();
        assert!(host.guarded_tick(4));
        let owner_data = host
            .cached_cast_view
            .plugin_data()
            .get("community.owner")
            .unwrap();
        assert_eq!(
            owner_data.get("seen_rep_before").map(String::as_str),
            Some("40")
        );
        assert_eq!(
            owner_data.get("owner_handled_p2").map(String::as_str),
            Some("yes")
        );
        let hijacked = host
            .cached_cast_view
            .plugin_data()
            .get("community.greedy")
            .and_then(|m| m.get("hijacked_p2"));
        assert!(hijacked.is_none());

        // Lock onto `target` -> dispatches OnL2Prompt, resets page to 0, makes `p5` visible.
        host.bridge.set_lock_on_target(Some(target));
        assert!(host.guarded_tick(5));
        assert!(host.bridge.native_prompt_state(hash_canonical_str("p1")).is_some());
        assert!(host.bridge.native_prompt_state(hash_canonical_str("p2")).is_some());
        assert!(
            host.ui_registry
                .prompts()
                .into_iter()
                .find(|p| p.id_hash == hash_canonical_str("p5"))
                .unwrap()
                .visible
        );

        // Clear lock-on -> dispatches OnL2Prompt(0), hides `p5`.
        host.bridge.set_lock_on_target(None);
        assert!(host.guarded_tick(6));
        assert!(
            !host
                .ui_registry
                .prompts()
                .into_iter()
                .find(|p| p.id_hash == hash_canonical_str("p5"))
                .unwrap()
                .visible
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(feature = "menu")]
    #[test]
    fn m3_live_inspector_log_console_and_menu_ui_polish_e2e() {
        let tmp = std::env::temp_dir().join(format!("backlot_m3_inspector_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let paths = BacklotPaths::resolve(&tmp, Some(tmp.join("data")));
        std::fs::create_dir_all(&paths.packs_dir).unwrap();
        std::fs::create_dir_all(&paths.plugins_dir).unwrap();
        std::fs::create_dir_all(&paths.user_dir).unwrap();
        std::fs::create_dir_all(&paths.logs_dir).unwrap();

        // Two plugins claiming F5 (0x74) -> populates hotkey conflicts & `[CONFLICT]` badge.
        for (dir_name, id, hk_id) in [
            ("mod_k1", "insp.mod_k1", "insp.k1"),
            ("mod_k2", "insp.mod_k2", "insp.k2"),
        ] {
            let d = paths.plugins_dir.join(dir_name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("plugin.toml"),
                format!("id = \"{id}\"\nname = \"{dir_name}\"\nversion = \"1.0.0\"\nentry = \"main.lua\"\nkind = \"lua\"\n"),
            )
            .unwrap();
            let err_hook = if dir_name == "mod_k2" {
                "\nfunction on_l2_prompt(ev)\n  error(\"sample_lua_inspector_err\")\nend\n"
            } else {
                ""
            };
            std::fs::write(
                d.join("main.lua"),
                format!("host.register_hotkey(\"{hk_id}\", \"{dir_name} Key\", 0x74)\n{err_hook}"),
            )
            .unwrap();
        }

        let mut bridge = MockBridge::default();
        bridge.spawn_actor(
            1,
            TransformPod {
                position: [1.0, 2.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            true,
        );
        let target = bridge.spawn_actor(
            2,
            TransformPod {
                position: [4.0, 2.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        bridge.set_player_cash_cents(4250);
        bridge.set_world_reputation(120);
        bridge.set_lock_on_target(Some(target));

        let mut host = RuntimeHost::new(bridge, &[]);
        let logger = Arc::new(StructuredFileLogger::new(&paths.logs_dir, 65_536).unwrap());
        let _ = logger.log("INFO", "runtime", "inspector session started");
        let _ = logger.log("ERROR", "lua", "sample_lua_inspector_err");
        host.set_logger(logger);
        host.load_from_paths(&paths, 0).unwrap();

        // Advance so `OnL2Prompt` captures target focus & error counter increments.
        assert!(host.guarded_tick(1));
        host.menu_host.set_open(true);
        host.sync_builtin_system_tabs();

        // Verify 4 built-in tabs including "Inspector & Logs".
        let insp_tab = hash_canonical_str("backlot.sys.inspector");
        assert!(host
            .menu_host
            .tabs()
            .iter()
            .any(|t| t.id_hash == insp_tab && t.title == "Inspector & Logs"));

        // Verify live action value labels & keybind conflict badge.
        assert_eq!(
            host.menu_host
                .item_value_label(hash_canonical_str("backlot.sys.action.resolve_conflicts")),
            Some("1 conflict(s)")
        );
        let k1_val = host
            .menu_host
            .items_for_tab(hash_canonical_str("backlot.sys.keybinds"))
            .into_iter()
            .find(|i| i.label.starts_with("Bind:"))
            .map(|i| match &i.value {
                MenuValue::ReadOnly(s) => s.clone(),
                _ => String::new(),
            })
            .unwrap();
        assert!(k1_val.contains("[CONFLICT]"), "expected [CONFLICT] badge in {k1_val}");

        // Verify Inspector items report Player cash/Honor, Focus dist=3.00m, Lua error & log feed.
        let insp_items = host.menu_host.items_for_tab(insp_tab);
        let find_ro = |id: &str| -> String {
            insp_items
                .iter()
                .find(|i| i.id_hash == hash_canonical_str(id))
                .and_then(|i| match &i.value {
                    MenuValue::ReadOnly(s) => Some(s.clone()),
                    _ => None,
                })
                .unwrap()
        };
        let p_str = find_ro("backlot.sys.insp.player");
        assert!(p_str.contains("$42.50") && p_str.contains("Honor=120"), "player={p_str}");
        let f_str = find_ro("backlot.sys.insp.focus");
        assert!(f_str.contains("dist=3.00m"), "focus={f_str}");
        let err_str = find_ro("backlot.sys.insp.lua_err");
        assert!(err_str.contains("sample_lua_inspector_err"), "lua_err={err_str}");
        let log0 = find_ro("backlot.sys.insp.log.0");
        assert!(log0.contains("sample_lua_inspector_err"), "log0={log0}");
        assert!(
            insp_items.iter().any(|i| matches!(
                &i.value,
                MenuValue::ReadOnly(s) if s.contains("[ERROR] lua: sample_lua_inspector_err")
            )),
            "expected [ERROR] lua log line in Inspector & Logs feed"
        );

        // Verify F4 overlay draw list renders `[RUN | ...]` action label + scrollbar, and F9 renders
        // the `LIVE INSPECTOR & LOGS` strip beneath Creator Overlay.
        let keys_tab_idx = host
            .menu_host
            .tabs()
            .iter()
            .position(|t| t.id_hash == hash_canonical_str("backlot.sys.keybinds"))
            .unwrap();
        host.ui_ctrl.drawer.selected_tab = keys_tab_idx;
        host.ui_ctrl.creator.visible = true;
        let dl = host.build_overlay_draw_list(15, None, 1920, 1080);
        let texts: Vec<&str> = dl
            .commands
            .iter()
            .filter_map(|c| match c {
                backlot_native::OverlayCommand::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t.contains("[RUN | 1 conflict(s)]")),
            "expected action live value badge in draw list"
        );
        assert!(
            texts.contains(&"LIVE INSPECTOR & LOGS"),
            "expected F9 Live Inspector header in draw list"
        );

        // Clean up inspector refresh action toast + verify refresh action works.
        host.handle_builtin_system_action(hash_canonical_str("backlot.sys.action.refresh_inspector"));
        assert!(!host.toasts.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unsupported_op_is_reported_once_per_session_not_every_tick() {
        use backlot_bridge::{BridgeOp, Capability, OpReport};

        let tmp = std::env::temp_dir().join(format!(
            "backlot_op_report_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let logger = Arc::new(StructuredFileLogger::new(&tmp, 65_536).unwrap());
        let bridge_lines = |needle: &str| {
            logger
                .recent_entries(0, None, 0)
                .0
                .iter()
                .filter(|e| e.target == "bridge" && e.msg.contains(needle))
                .count()
        };

        let mut bridge = MockBridge::default();
        let actor = bridge.spawn_actor(
            42,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        bridge.set_capability(Capability::GarmentState, false);

        let mut host = RuntimeHost::new(bridge, &[]);
        host.set_logger(Arc::clone(&logger));

        // The runtime reports what the bridge reports, from before the first tick.
        assert!(!host.live_capabilities().contains(Capability::GarmentState));
        assert!(host.live_capabilities().contains(Capability::SkeletonPose));
        assert_eq!(
            host.cached_hook_query_state.live_capabilities,
            Some(host.live_capabilities())
        );

        let garment = |state: u8| SceneCommand::SetGarmentState {
            actor,
            slot: 3,
            state,
            drawable: 0,
            texture: 0,
            thickness_mm: 1.0,
        };

        // A tick that asks for nothing unsupported reports nothing.
        assert!(host.guarded_tick(1));
        assert_eq!(host.op_report_lines_logged(), 0);
        assert!(host.reported_ops().is_empty());

        // The same unsupported op on every one of a hundred ticks: one line, on the first.
        for tick in 2..=101 {
            host.pending_init_cmds.push(garment((tick % 3) as u8));
            assert!(host.guarded_tick(tick));
            assert_eq!(host.op_report_lines_logged(), 1, "tick {tick}");
        }
        assert!(host.reported_ops().is_unsupported(BridgeOp::GarmentState));
        assert_eq!(bridge_lines("'garment_state'"), 1);
        assert_eq!(host.bridge.actor_garment_state(actor, 3), None);
        assert!(!host.garment_states.contains_key(&(actor, 3)));

        // A second op the backend cannot do gets its own single line; the first stays at one.
        host.bridge.set_capability(Capability::SkeletonPose, false);
        for tick in 102..=120 {
            host.pending_init_cmds.push(SceneCommand::SetPelvisOffset {
                actor,
                delta_world: [0.0, 0.0, -0.05],
                weight: 1.0,
            });
            host.pending_init_cmds.push(garment(1));
            assert!(host.guarded_tick(tick));
        }
        assert_eq!(host.op_report_lines_logged(), 2);
        assert_eq!(bridge_lines("'pelvis_offset'"), 1);
        assert_eq!(bridge_lines("'garment_state'"), 1);

        // Ops a host function refused at call time go through the same once-only report.
        host.note_op_report(OpReport::unsupported(BridgeOp::GarmentState));
        host.note_op_report(OpReport::unsupported(BridgeOp::BonePoseOverrides));
        host.note_op_report(OpReport::unsupported(BridgeOp::BonePoseOverrides));
        assert_eq!(host.op_report_lines_logged(), 3);
        assert_eq!(bridge_lines("'bone_pose_overrides'"), 1);

        let mut wardrobe = OpReport::unsupported(BridgeOp::OutfitCaptureUnavailable);
        wardrobe.record(BridgeOp::OutfitRestore, backlot_bridge::OpOutcome::Failed);
        host.note_op_report(wardrobe);
        host.note_op_report(wardrobe);
        assert_eq!(bridge_lines("exact outfit recovery is unavailable"), 1);
        assert_eq!(bridge_lines("Outfit restore failed"), 1);
        assert_eq!(bridge_lines("garment_uncategorized_slot"), 0);

        // What plugins are told follows the bridge on the next dispatch.
        host.refresh_full_hook_query_state(121, 0.0);
        assert_eq!(
            host.cached_hook_query_state.live_capabilities,
            Some(host.live_capabilities())
        );
        assert!(!host.cached_hook_query_state.supports(Capability::SkeletonPose));
        assert!(host.cached_hook_query_state.supports(Capability::WorldProbe));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn wave4_companion_body_surface_and_two_phase_micro_hooks_end_to_end() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let toml = r#"
schema_version = 1
[pack]
id = "acme.wave4-body-hook"
name = "Wave 4 Body Hook"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvis_corridor]
parent_bone = "SKEL_Pelvis"
proxy_part = "pelvis"
kind = "corridor"
offset_local = [0.0, -0.05, 0.0]
entry_radius_m = 0.025
max_depth_m = 0.14

[[scenes]]
id = "micro_hook_scene"
display_name = "Micro Hook Scene"
entry_node = "foreplay"
allowed_anchors = ["open_ground"]
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "receiver"

[[scenes.nodes]]
id = "foreplay"
duration_sec = 2.0
looping = true
posture_in = "supine"
posture_out = "supine"
foreplay_only = true
override_procedural_micro = true
clips = []
[[scenes.nodes.contact_anchors]]
kind = "corridor_align"
source_role = "initiator"
source_bone = "SKEL_Pelvis"
target_role = "receiver"
target_bone = "pelvis_corridor"
"#;
        let pack = backlot_stage::parse_manifest_toml(toml).expect("valid wave4 pack");
        let mut bridge = MockBridge::new(1.0 / 30.0);
        bridge.enable_trace_recording();
        let skel = SkeletonMetrics::preset_average();
        let actor_a = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
        let actor_b = bridge.spawn_actor(
            2,
            TransformPod {
                position: [0.0, -0.04, 0.0],
                rotation: [0.0, 0.0, 1.0, 0.0],
            },
            skel,
            false,
        );
        let mut host = RuntimeHost::new(bridge, &[pack]);
        // Warm safety gate into Confirmed (30 clean probes).
        for t in 1..=32u64 {
            assert!(host.guarded_tick(t));
        }

        // 1. Companion plugin registers C-ABI v0.12 micro-solve hooks.
        let intent_calls = Arc::new(AtomicU32::new(0));
        let intent_flags_seen = Arc::new(AtomicU32::new(0));
        let pre_ik_calls = Arc::new(AtomicU32::new(0));
        let post_ik_calls = Arc::new(AtomicU32::new(0));

        let ic = Arc::clone(&intent_calls);
        let ifs = Arc::clone(&intent_flags_seen);
        let prec = Arc::clone(&pre_ik_calls);
        let postc = Arc::clone(&post_ik_calls);

        host.hooks.register_micro_solve_hooks(
            "acme.companion-body",
            hash_canonical_str("acme.companion-body"),
            100,
            Some(Box::new(move |ctx: &backlot_sdk::MicroSolveContext| {
                ic.fetch_add(1, Ordering::Relaxed);
                ifs.store(ctx.interaction_flags, Ordering::Relaxed);
            })),
            Some(Box::new(
                move |_ctx: &backlot_sdk::MicroSolveContext,
                      out: &mut backlot_sdk::PreIkAlignmentHint| {
                    prec.fetch_add(1, Ordering::Relaxed);
                    out.has_pelvis_delta = 1;
                    // Intentionally exceed +/-40mm limit to verify strict Backlot clamping!
                    out.pelvis_delta_mm = [95.0, -80.0, 60.0];
                    out.pelvis_pitch_delta_rad = 0.50;
                },
            )),
            Some(Box::new(move |_ctx: &backlot_sdk::MicroSolveContext| {
                postc.fetch_add(1, Ordering::Relaxed);
            })),
        );

        // 2. Push AppearanceSurfaceDesc via deferred action & verify BodyProfileRegistry ingestion.
        let desc = backlot_sdk::AppearanceSurfaceDesc {
            struct_size: std::mem::size_of::<backlot_sdk::AppearanceSurfaceDesc>() as u32,
            flags: 0,
            actor_handle: pack_opaque_handle(actor_b.raw, actor_b.gen),
            chest_anterior_mm: 165.0,
            chest_posterior_mm: 120.0,
            chest_width_mm: 330.0,
            belly_anterior_mm: 118.0,
            belly_posterior_mm: 112.0,
            waist_width_mm: 280.0,
            pelvis_anterior_mm: 108.0,
            pelvis_posterior_mm: 155.0,
            hip_width_mm: 395.0,
            age_norm: 0.35,
            muscle_mass: 0.45,
            body_fat: 0.40,
            breast_volume: 0.75,
            garment_support: 0.0,
            socket_count: 0,
            _pad0: 0,
            sockets: [backlot_sdk::SocketPoseDesc::default(); 8],
        };
        host.apply_deferred_actions_into(
            vec![DeferredPluginAction::UpsertAppearanceSurface {
                actor_handle: desc.actor_handle,
                desc: Box::new(desc),
            }],
            32,
            false,
        );
        let snap_b = host
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == actor_b)
            .expect("actor_b in snapshot");
        let key_b = snap_b.anatomy_key;
        let prof_b = host
            .runner
            .body_profiles_mut()
            .resolve_for_actor(actor_b, key_b, skel, &[]);
        assert_eq!(prof_b.directional_mm.chest_anterior_mm, 165);
        assert_eq!(prof_b.directional_mm.pelvis_posterior_mm, 155);
        assert_eq!(prof_b.directional_mm.hip_width_mm, 395);

        // 3. Start scene and tick -> verify on_scene_intent, clamped on_pre_ik, on_post_ik,
        //    and foreplay_only blocking corridor penetration.
        let mut roles = BTreeMap::new();
        roles.insert("initiator".to_string(), actor_a);
        roles.insert("receiver".to_string(), actor_b);
        let sid = host
            .start_scene(
                hash_canonical_str("acme.wave4-body-hook:micro_hook_scene"),
                roles,
                None,
            )
            .expect("scene starts");
        for t in 33..=36u64 {
            assert!(host.guarded_tick(t));
        }

        assert_eq!(
            intent_calls.load(Ordering::Relaxed),
            1,
            "on_scene_intent must fire once on stage enter"
        );
        let flags = intent_flags_seen.load(Ordering::Relaxed);
        assert_ne!(
            flags & backlot_sdk::INTERACT_FLAG_FOREPLAY_ONLY,
            0,
            "foreplay_only node must broadcast INTERACT_FLAG_FOREPLAY_ONLY"
        );
        assert_ne!(
            flags & backlot_sdk::INTERACT_FLAG_OVERRIDE_MICRO,
            0,
            "override_procedural_micro node must broadcast INTERACT_FLAG_OVERRIDE_MICRO"
        );
        assert!(
            pre_ik_calls.load(Ordering::Relaxed) >= 2 && post_ik_calls.load(Ordering::Relaxed) >= 2,
            "on_pre_ik and on_post_ik must fire every active Playing tick"
        );
        // Verify Backlot strictly clamped the companion's +/-95mm pelvis request to <= 40mm!
        let pel_off = host
            .bridge
            .trace_recorder()
            .expect("trace recorder active")
            .frames()
            .iter()
            .rev()
            .flat_map(|f| f.commands.iter().rev())
            .find_map(|stamped| match &stamped.command {
                SceneCommand::SetPelvisOffset {
                    actor, delta_world, ..
                } if *actor == actor_a => Some(*delta_world),
                _ => None,
            })
            .expect("clamped pre-IK pelvis offset emitted");
        assert!(
            pel_off[0].abs() <= 0.0401 && pel_off[1].abs() <= 0.0401 && pel_off[2].abs() <= 0.0401,
            "on_pre_ik pelvis delta must be clamped to +/-40mm per axis, got {:?}",
            pel_off
        );
        assert!(
            (pel_off[0] - 0.040).abs() < 1e-3 && (pel_off[1] + 0.040).abs() < 1e-3,
            "on_pre_ik 95mm/-80mm request should saturate cleanly at +40mm/-40mm, got {:?}",
            pel_off
        );
        let cor_tel = host
            .runner
            .corridor_telemetry_for_pair(sid, actor_a, actor_b, "pelvis_corridor")
            .expect("corridor telemetry present");
        assert!(
            !cor_tel.entry_contact,
            "foreplay_only node must block corridor penetration"
        );

        // 4. Clearing surface override restores baseline directional metrics cleanly.
        host.apply_deferred_actions_into(
            vec![DeferredPluginAction::ClearAppearanceSurface {
                actor_handle: desc.actor_handle,
            }],
            37,
            false,
        );
        let prof_cleared = host
            .runner
            .body_profiles_mut()
            .resolve_for_actor(actor_b, key_b, skel, &[]);
        assert_ne!(prof_cleared.directional_mm.chest_anterior_mm, 165);
    }

    #[test]
    fn unlocked_scene_camera_auto_engages_orbits_zooms_switches_mode_and_restores() {
        let pack = parse_manifest_toml(SAMPLE_PACK).unwrap();
        let mut bridge = MockBridge::default();
        bridge.enable_trace_recording();
        let a = bridge.spawn_actor(
            101,
            TransformPod {
                position: [10.0, 20.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            true,
        );
        let b = bridge.spawn_actor(
            202,
            TransformPod {
                position: [10.0, 20.8, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );

        let mut host = RuntimeHost::new(bridge, std::slice::from_ref(&pack));
        assert!(host.scene_camera_auto_unlock());
        assert!(!host.is_live_camera_unlocked());

        // Seed listener transform 3.0m behind the two actors' midpoint ([10.0, 20.4, 0.95]).
        host.main_snapshot.delta_sec = 1.0 / 60.0;
        host.main_snapshot.listener_transform = Some(TransformPod {
            position: [10.0, 17.4, 1.55],
            rotation: [0.0, 0.0, 0.0, 1.0],
        });
        host.main_snapshot.camera_fov_deg = 52.0;

        // Tick once before any scene starts: camera stays locked.
        assert!(host.guarded_tick(1));
        host.step_live_freecam();
        assert!(!host.is_live_camera_unlocked());

        // Start a 2-actor scene: camera auto-unlocks on the exact same tick inside guarded_tick
        // into Orbit mode around the actors' midpoint.
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), a);
        roles.insert("target".into(), b);
        let scene_hash = hash_canonical_str("acme.grappling-core:cqc_wall_pin");
        let sid = host.start_scene(scene_hash, roles, None).unwrap();
        assert!(host.guarded_tick(2));
        assert!(host.is_live_camera_unlocked());
        assert_eq!(host.live_camera_mode(), LiveCameraMode::Orbit);
        let initial_radius = host.live_camera_orbit_radius();
        assert!(
            (0.6..=18.0).contains(&initial_radius),
            "orbit radius must be in valid range, got {initial_radius}"
        );
        let initial_yaw = host.live_camera_rot_deg()[2];

        // Orbit around the actors with mouse/gamepad look_xy.
        host.main_snapshot.delta_sec = 0.05;
        host.main_snapshot.camera_look_xy = [1.0, 0.0];
        host.step_live_freecam();
        let orbited_yaw = host.live_camera_rot_deg()[2];
        assert_ne!(
            orbited_yaw, initial_yaw,
            "look_xy must orbit yaw around actors"
        );
        host.main_snapshot.camera_look_xy = [0.0, 0.0];

        // Zoom in with mouse wheel (2 detents = 240).
        host.push_live_camera_wheel_delta(240);
        host.step_live_freecam();
        let zoomed_radius = host.live_camera_orbit_radius();
        assert!(
            zoomed_radius < initial_radius - 0.3,
            "positive wheel delta must zoom closer: initial={initial_radius}, zoomed={zoomed_radius}"
        );

        // Reset orbit restores default radius (2.6m) and zeroes pan.
        host.reset_live_camera_orbit();
        assert!((host.live_camera_orbit_radius() - 2.6).abs() < 1e-4);

        // Toggle to Free-Fly mode and verify WASD moves the camera freely.
        host.toggle_live_camera_mode();
        assert_eq!(host.live_camera_mode(), LiveCameraMode::FreeFly);
        let pos_before_fly = host.live_camera_pos();
        host.live_freecam_held_keys.insert(0x57); // 'W'
        host.step_live_freecam();
        host.live_freecam_held_keys.remove(&0x57);
        let pos_after_fly = host.live_camera_pos();
        let moved_sq = (0..3)
            .map(|i| {
                let d = pos_after_fly[i] - pos_before_fly[i];
                d * d
            })
            .sum::<f32>();
        assert!(
            moved_sq > 0.01,
            "Free-Fly mode must translate camera on W press"
        );

        // Toggle back to Orbit mode seamlessly.
        host.toggle_live_camera_mode();
        assert_eq!(host.live_camera_mode(), LiveCameraMode::Orbit);

        // Simulate pre-tick step_live_freecam queuing UpdateFreeCamPose + SuppressGameControls,
        // then aborting the scene on the same tick: guarded_tick must strip those stale commands
        // and immediately flush EnableFreeCam(false) to restore the gameplay camera.
        host.step_live_freecam();
        assert!(host.abort_scene(sid));
        assert!(host.guarded_tick(3));
        assert!(
            !host.is_live_camera_unlocked(),
            "auto-owned scene camera must disengage on the exact tick the scene ends"
        );
        let last_frame = host
            .bridge
            .trace_recorder()
            .expect("trace recorder active")
            .frames()
            .last()
            .expect("abort tick recorded");
        assert!(
            last_frame.commands.iter().any(|c| matches!(
                c.command,
                SceneCommand::CameraInput(CameraInputCommand::EnableFreeCam { enabled: false, .. })
            )),
            "disengaging scene camera must flush EnableFreeCam(false) on the same tick"
        );
        assert!(
            !last_frame.commands.iter().any(|c| matches!(
                c.command,
                SceneCommand::CameraInput(CameraInputCommand::UpdateFreeCamPose { .. })
                    | SceneCommand::SuppressGameControls { all: true, .. }
            )),
            "teardown tick must strip pre-tick UpdateFreeCamPose and SuppressGameControls(all=true)"
        );
    }

    #[test]
    fn unlocked_scene_camera_respects_auto_unlock_toggle_and_manual_suppression() {
        let pack = parse_manifest_toml(SAMPLE_PACK).unwrap();
        let mut bridge = MockBridge::default();
        let a = bridge.spawn_actor(101, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = bridge.spawn_actor(
            202,
            TransformPod {
                position: [0.0, 0.6, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut host = RuntimeHost::new(bridge, std::slice::from_ref(&pack));
        host.set_scene_camera_auto_unlock(false);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), a);
        roles.insert("target".into(), b);
        let scene_hash = hash_canonical_str("acme.grappling-core:cqc_wall_pin");
        let sid1 = host.start_scene(scene_hash, roles.clone(), None).unwrap();
        assert!(host.guarded_tick(1));
        host.step_live_freecam();
        assert!(
            !host.is_live_camera_unlocked(),
            "camera must remain locked when auto_unlock is disabled"
        );

        // Re-enabling auto_unlock while a scene is active unlocks immediately on next step.
        host.set_scene_camera_auto_unlock(true);
        host.step_live_freecam();
        assert!(host.is_live_camera_unlocked());

        // Manually locking via topic_freecam="off" suppresses re-unlock for this scene.
        host.apply_deferred_actions_into(
            vec![DeferredPluginAction::EmitCustomEvent {
                sender_hash: 0,
                topic_hash: hash_canonical_str("poc:freecam_state"),
                actor_handle: 0,
                payload_hash: hash_canonical_str("off"),
            }],
            2,
            false,
        );
        assert!(!host.is_live_camera_unlocked());
        host.step_live_freecam();
        assert!(
            !host.is_live_camera_unlocked(),
            "manual lock must stay suppressed for the remainder of the current scene"
        );

        // Ending scene 1 clears suppression so scene 2 auto-unlocks again.
        assert!(host.abort_scene(sid1));
        assert!(host.guarded_tick(3));
        host.step_live_freecam();

        let _sid2 = host.start_scene(scene_hash, roles, None).unwrap();
        assert!(host.guarded_tick(4));
        host.step_live_freecam();
        assert!(
            host.is_live_camera_unlocked(),
            "new scene must auto-unlock after previous scene ended"
        );
    }

    #[test]
    fn shutdown_tears_down_active_scenes_and_respects_safety_gate() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_shutdown_guard_test_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        let packs_dir = tmp.join("Backlot").join("packs").join("sample-pack");
        std::fs::create_dir_all(&packs_dir).unwrap();
        std::fs::write(packs_dir.join("manifest.toml"), SAMPLE_PACK).unwrap();

        // 1. Confirmed session: calling `shutdown()` directly with an active scene must abort the
        //    scene, release `SetKinematicSceneShell`, and unlock `SetAmbientAiLock`.
        let mut bridge = MockBridge::default();
        let a = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = bridge.spawn_actor(
            2,
            TransformPod {
                position: [0.0, -0.55, 0.0],
                rotation: [0.0, 0.0, 1.0, 0.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        // A private data root: with `None` this test boots against the developer's real
        // `%LOCALAPPDATA%\Backlot`, where every run counts as an unclean boot and eventually
        // auto-triggers Safe Mode for the installed game.
        let data_root = tmp.join("data");
        let mut session = LiveBootstrapSession::start(
            bridge,
            tmp.clone(),
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        session.step_once();
        assert!(session.gate.get().is_confirmed());

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), a);
        roles.insert("target".into(), b);
        let scene_hash = hash_canonical_str("acme.grappling-core:cqc_wall_pin");
        let _sid = session.host.start_scene(scene_hash, roles.clone(), None).unwrap();
        session.step_once();
        assert_eq!(session.host.runner.active_count(), 1);
        assert_eq!(session.host.bridge.ai_locked_count(), 2);

        let report = session.finish_shutdown("runtime", true);
        assert_eq!(report.restore.scenes, Outcome::Restored);
        assert!(report.restore.success());
        assert_eq!(session.host.runner.active_count(), 0);
        assert_eq!(session.host.runner.active_fading_release_count(), 0);
        assert_eq!(session.host.bridge.ai_locked_count(), 0);
        assert!(!session.host.bridge.is_kinematic_shell_active(a));
        assert!(!session.host.bridge.is_kinematic_shell_active(b));

        // 2. Tripped SafetyGate: `shutdown()` must issue ZERO native commands (fail-closed).
        let mut bridge2 = MockBridge::default();
        let a2 = bridge2.spawn_actor(11, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b2 = bridge2.spawn_actor(
            12,
            TransformPod {
                position: [0.0, -0.55, 0.0],
                rotation: [0.0, 0.0, 1.0, 0.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut session2 =
            LiveBootstrapSession::start(bridge2, tmp.clone(), "RDR2.exe", 0, Some(data_root));
        session2.step_once();
        let mut roles2 = BTreeMap::new();
        roles2.insert("initiator".into(), a2);
        roles2.insert("target".into(), b2);
        let _sid2 = session2.host.start_scene(scene_hash, roles2, None).unwrap();
        session2.step_once();
        assert_eq!(session2.host.bridge.ai_locked_count(), 2);

        session2.gate.get().trip();
        // The latch alone must protect shutdown even before the next tick.
        let cmds_before = session2.host.bridge.executed_command_total;
        assert!(!session2.restore_game_state());
        let healthy_before = session2.healthy_boot_marked;
        let report = session2.finish_shutdown("runtime", true);
        assert_eq!(
            report.restore,
            RestoreReport::all(Outcome::SkippedGateTripped)
        );
        assert_eq!(session2.healthy_boot_marked, healthy_before);
        assert_eq!(
            session2.host.bridge.executed_command_total,
            cmds_before,
            "tripped safety gate must execute zero native commands during shutdown"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn shutdown_stub_before_first_probe_needs_no_restore_and_marks_boot_healthy() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_shutdown_stub_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        let mut session = LiveBootstrapSession::start_with_audio(
            MockBridge::default(),
            tmp.clone(),
            "RDR2.exe",
            0,
            Some(tmp.join("data")),
            AudioEngine::new(DEFAULT_OUTPUT_SAMPLE_RATE),
        );
        assert_eq!(
            session.safety_gate().state(),
            backlot_bridge::GateState::Unknown
        );
        assert!(load_safe_mode_state(&session.safe_mode_path).boot_in_progress);
        let before = session.host.bridge.executed_command_total;
        session.shutdown_stub();
        assert_eq!(
            session.last_restore,
            Some(RestoreReport::all(Outcome::NotNeeded))
        );
        assert_eq!(session.host.bridge.executed_command_total, before);
        let saved = load_safe_mode_state(&session.safe_mode_path);
        assert!(!saved.boot_in_progress);
        assert!(saved.last_clean_shutdown_ms > 0);
        let log = std::fs::read_to_string(session.paths.logs_dir.join("backlot.log")).unwrap();
        assert!(log.contains("shutdown path=StubFallback success=true"));
        drop(session);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn shutdown_after_fiber_timeout_never_retries_native_restore() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_restore_timeout_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        let mut session = LiveBootstrapSession::start_with_audio(
            MockBridge::default(),
            tmp.clone(),
            "RDR2.exe",
            0,
            Some(tmp.join("data")),
            AudioEngine::new(DEFAULT_OUTPUT_SAMPLE_RATE),
        );
        session.step_once();
        assert!(session.gate.get().is_confirmed());
        session.host.bridge.pending_scene_releases = true;
        let before = session.host.bridge.executed_command_total;
        session.shutdown_after_fiber(
            "ScriptHookFiber",
            SkeletonClose::PlanDropped,
            backlot_bridge::core_abi::preparation::TIMED_OUT,
        );
        let report = session.last_restore.unwrap();
        assert_eq!(report.scenes, Outcome::TimedOut);
        assert_eq!(session.host.bridge.executed_command_total, before);
        assert!(!report.success());
        let saved = load_safe_mode_state(&session.safe_mode_path);
        assert!(!saved.boot_in_progress);
        assert!(saved.last_clean_shutdown_ms > 0);
        let log = std::fs::read_to_string(session.paths.logs_dir.join("backlot.log")).unwrap();
        assert!(log.contains("skeleton_hook: PlanDropped"));
        assert!(log.contains("scenes: TimedOut"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn restore_game_state_waits_for_deferred_scene_releases() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_restore_deferred_test_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        let mut session = LiveBootstrapSession::start_with_audio(
            MockBridge::default(),
            tmp.clone(),
            "RDR2.exe",
            0,
            Some(tmp.join("data")),
            AudioEngine::new(DEFAULT_OUTPUT_SAMPLE_RATE),
        );
        session.step_once();
        assert!(session.gate.get().is_confirmed());
        assert!(session.restore_game_state());
        // Ownership can change directly through the host, without an intervening tick.
        session.host.bridge.pending_scene_releases = true;
        assert!(!session.restore_game_state());
        assert!(matches!(
            session.last_restore.unwrap().scenes,
            Outcome::Failed(_)
        ));
        assert!(!session.restore_game_state());
        session.host.bridge.pending_scene_releases = false;
        assert!(session.restore_game_state());
        session.host.bridge.pending_scene_releases = true;
        assert!(!session.restore_game_state());
        // The supervisor must preserve the fiber's failure even if a retry would now succeed.
        session.host.bridge.pending_scene_releases = false;
        let report = session.finish_shutdown("DirectRage", false);
        assert_eq!(report.restore.scenes, Outcome::Failed("release pending"));
        assert!(!report.restore.success());
        assert!(session.healthy_boot_marked);
        assert!(!load_safe_mode_state(&session.safe_mode_path).boot_in_progress);
        let log = std::fs::read_to_string(session.paths.logs_dir.join("backlot.log")).unwrap();
        assert!(log.contains("shutdown path=DirectRage success=false"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn restore_game_state_off_the_script_fiber_is_not_reported_as_restored() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_restore_off_fiber_test_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        let mut bridge =
            backlot_native::Rage9Bridge::new_strict(backlot_native::StubNativeOps::default());
        bridge.bind_current_thread_as_script_fiber();
        let packs = tmp.join("Backlot/packs/sample-pack");
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::write(packs.join("manifest.toml"), SAMPLE_PACK).unwrap();
        let a = bridge.ops_mut().spawn_actor(
            1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true,
        );
        let b = bridge.ops_mut().spawn_actor(
            2,
            TransformPod {
                position: [0.0, -0.55, 0.0],
                rotation: [0.0, 0.0, 1.0, 0.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let mut session = LiveBootstrapSession::start_with_audio(
            bridge,
            tmp.clone(),
            "RDR2.exe",
            0,
            Some(tmp.join("data")),
            AudioEngine::new(DEFAULT_OUTPUT_SAMPLE_RATE),
        );
        session.step_once();
        assert!(session.gate.get().is_confirmed());

        let roles = BTreeMap::from([("initiator".into(), a), ("target".into(), b)]);
        let scene = hash_canonical_str("acme.grappling-core:cqc_wall_pin");
        session.host.start_scene(scene, roles, None).unwrap();
        session.step_once();
        let before = session.host.bridge.ops().recorded_calls().len();

        // Refuse teardown before even attempting a command batch.
        let restored = std::thread::scope(|s| {
            s.spawn(|| session.restore_game_state())
                .join()
                .expect("restore thread")
        });
        assert!(!restored, "a rejected restore must not report success");
        assert_eq!(session.host.runner.active_count(), 1);
        assert_eq!(session.host.bridge.ops().recorded_calls().len(), before);
        assert_eq!(session.host.bridge.fiber_violations(), 0);
        assert!(
            !session.last_restore.unwrap().success(),
            "the restore stays pending"
        );
        assert_eq!(
            session.last_restore.unwrap().scenes,
            Outcome::Failed("off script fiber")
        );

        // A local shutdown on the owning fiber retries the previously rejected restore.
        session.shutdown();
        assert_eq!(session.last_restore.unwrap().scenes, Outcome::Restored);
        assert!(session.last_restore.unwrap().success());
        assert_eq!(session.host.runner.active_count(), 0);
        let calls = session.host.bridge.ops().recorded_calls();
        for owner in [a, b] {
            assert_eq!(calls[before..].iter().filter(|call| matches!(
                call, backlot_native::RecordedNativeCall::SetAmbientAiLock { actor, locked: false }
                    if *actor == owner
            )).count(), 1);
        }
        let after = calls.len();
        assert!(session.restore_game_state());
        assert_eq!(session.host.bridge.ops().recorded_calls().len(), after);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
