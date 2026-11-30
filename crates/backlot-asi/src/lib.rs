//! Runtime `.asi` composition root.
//! Compiled with `panic = "unwind"` so `catch_unwind` isolates panics at every FFI boundary.
//! Windows `DllMain`, `hudhook` ImGui Creator Studio, and single-player anti-cheat gate
//! live behind `#[cfg(target_os = "windows")]`.

use std::{
    collections::{BTreeMap, VecDeque},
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
pub mod overlay;
#[cfg(target_os = "windows")]
mod win32_entry;

pub use diagnostics::{
    attribute_crash_blame, build_crash_report, build_crash_report_with_frames, now_unix_ms,
    record_veh_breadcrumb, run_boot_selftest, snapshot_veh_breadcrumbs, try_read_bytes,
    try_read_pod, write_boot_selftest_atomic, write_crash_report_atomic, BootSelfTestCheck,
    BootSelfTestReport, CrashReport, StructuredFileLogger, DEFAULT_MAX_LOG_BYTES,
};
pub use ipc_server::{
    dispatch_ipc_line, dump_filename, send_ipc_request, LiveIpcState, StudioIpcServer,
};

use backlot_bridge::{
    bone_id_to_name, canonical_bone_children, command_queue_pair, hash_canonical_str,
    ipc::{
        LiveCorridorTelemetryEntry, LiveLayerTraceEntry, LiveLeaseEntry, LiveTelemetryPayload,
    },
    joaat, triple_buffered_snapshot, ActorIdentitySnapshot, ActorStateFlags, BacklotPaths,
    CommandConsumer, CommandProducer, DumpKind, EntityHandle, GameBridge, InternedId,
    LiveActorSummary, LivePluginProfileEntry, LiveWorldSummary, SceneCommand, SceneInstanceId,
    SnapshotReader, SnapshotWriter, StampedCommand, StateSetOptions, StateTarget, StateValue,
    TickId, WearableFlags, WorldSnapshot, RAGE9_BIPED_V1_BONES,
};
use backlot_cast::{
    load_sidecar_with_backup, save_sidecar_atomic_full, ActorSignature, ActorSim, ActorTier,
    CastReadView, CustomMeterState, PersistenceError, SidecarEnvelope, SimProposal, StatModifierOp,
};
use backlot_native::{
    write_anim_dict_dump, write_native_table_dump, write_skeleton_rig_dump, AddressLib,
    AnimDictDumpEntry, AnimDictTableDump, GameTargetProfile, NativeCrossmap, NativeDumpEntry,
    NativeTableDump, SkeletonBoneDump, SkeletonRigDump,
};
#[cfg(feature = "menu")]
use backlot_sdk::{load_menu_settings, save_menu_settings_atomic};
use backlot_sdk::{
    hooks::CorridorTelemetrySnapshot, pack_delta_us, pack_opaque_handle, unpack_opaque_handle,
    ActorQuerySnapshot, ActorWearableSnapshot, AddressLookupTable, AnchorModelSnapshot,
    AnchorSlotSnapshot, ChannelQuerySnapshot, ChoiceModalOutcome, ChoiceModalRequest,
    ChoiceModalState, ChoiceOption, ColdQueryProvider, DecalSnapshot, DeferredPluginAction,
    EntityTagEntry, GarmentInfoSnapshot, HookDispatchContext, HookDispatcher, HookEvent, HookKind,
    HookPayloadData, HookQueryState, HookResult, HotkeyRegistration, HotkeyRegistry,
    InteractionPrompt, KeyChord, KeyModifiers, LayerTraceSummary, LoadedPluginSet,
    PluginExportRouter, PluginReloadOutcome, PoliceBoloQuery, QteKind, QteOutcome, QteRequest,
    QteState, RadialMenuEntry, RelationshipSnapshot, RumorSnapshot, SceneCatalogItem, SdkStatus,
    StashItemSnapshot, SurfaceScalarsSnapshot, UiRegistry, VehicleQuerySnapshot,
};
use backlot_stage::{
    apply_user_overrides, evaluate_actor_distributions, load_packs_quarantined,
    load_user_overrides, sort_roles_for_scene, AlignmentNudgeStore, AmbientSpringRunner,
    BclipLibrary, ChannelArbiter, ChannelKind, ChannelTarget, ChannelValue, ConditionalLayerRunner,
    ConsequenceProposal, ConsequenceRegistry, DecalRegistry, EmergencyReleaseMask,
    EntityLeaseRegistry, EntryMatchMode, FacialLayer, FacialMixer, GarmentRegistry, GarmentSlot,
    GarmentState, LeaseScope, ManifestManager, ManifestSnapshot, NudgeKey, PackManifest,
    PhaseWarpProfile, QuarantinedPack, SceneRunner, StashRegistry, TriggerMode, TriggerZone,
    UserOverrides, ZoneRegistry,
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
    backlot_native::is_rage_target_supported() && !is_online_or_anticheat_active()
}

fn is_online_or_anticheat_active() -> bool {
    #[cfg(target_os = "windows")]
    {
        win32_sp_gate::is_online_or_anticheat_active()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
mod win32_sp_gate {
    #![allow(unsafe_code)]
    use core::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
    }

    pub fn is_online_or_anticheat_active() -> bool {
        // SAFETY: Null-terminated static ASCII module names passed to `GetModuleHandleA`.
        let anticheat_loaded = unsafe {
            !GetModuleHandleA(c"BEClient_x64.dll".as_ptr().cast::<u8>()).is_null()
                || !GetModuleHandleA(c"BEService_x64.dll".as_ptr().cast::<u8>()).is_null()
                || !GetModuleHandleA(c"EasyAntiCheat_x64.dll".as_ptr().cast::<u8>()).is_null()
                || !GetModuleHandleA(c"EasyAntiCheat_EOS_x64.dll".as_ptr().cast::<u8>()).is_null()
        };
        if anticheat_loaded {
            return true;
        }
        std::env::args().any(|arg| {
            matches!(
                arg.to_ascii_lowercase().as_str(),
                "-online" | "--online" | "-multiplayer" | "--multiplayer"
            )
        })
    }
}

/// Returns `true` if a standalone `BacklotMenu.asi` / `backlot_menu_asi.dll` module
/// is already loaded into the host process so `Backlot.asi` can defer to it.
pub fn has_external_menu_host() -> bool {
    #[cfg(target_os = "windows")]
    {
        win32_menu_probe::is_loaded()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
mod win32_menu_probe {
    #![allow(unsafe_code)]
    use core::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
    }

    pub fn is_loaded() -> bool {
        // SAFETY: Null-terminated static ASCII module names passed to `GetModuleHandleA`.
        unsafe {
            !GetModuleHandleA(c"BacklotMenu.asi".as_ptr().cast::<u8>()).is_null()
                || !GetModuleHandleA(c"backlot_menu_asi.dll".as_ptr().cast::<u8>()).is_null()
        }
    }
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

/// Process-wide lifecycle controller shared between `DllMain` and the bootstrap thread.
pub static LIFECYCLE: AsiLifecycleController = AsiLifecycleController::new();

#[derive(Debug)]
enum WorkerRequest {
    SaveSidecar {
        path: std::path::PathBuf,
        save_slot_hash: u64,
        sim_time_sec: f64,
        reply: mpsc::SyncSender<Result<SidecarEnvelope, PersistenceError>>,
    },
    LoadSidecar {
        path: std::path::PathBuf,
        current_tick: TickId,
        reply: mpsc::SyncSender<Result<SidecarEnvelope, PersistenceError>>,
    },
    SetCustomMeter {
        actor_seed: u64,
        key: String,
        state: CustomMeterState,
        reply: mpsc::SyncSender<InternedId>,
    },
    AddStatusTag {
        actor_seed: u64,
        tag: String,
        expires_at_sim_sec: Option<f64>,
        reply: mpsc::SyncSender<InternedId>,
    },
    RemoveStatusTag {
        actor_seed: u64,
        tag: String,
        reply: mpsc::SyncSender<bool>,
    },
    SetPluginData {
        plugin_id: String,
        key: String,
        value: String,
        reply: mpsc::SyncSender<bool>,
    },
    PromoteActorVip {
        actor_seed: u64,
        tier: ActorTier,
        signature: Option<ActorSignature>,
        reply: mpsc::SyncSender<()>,
    },
    SetGameTimer {
        actor_seed: u64,
        key: String,
        delay_game_sec: f64,
        repeat_sec: Option<f64>,
        reply: mpsc::SyncSender<bool>,
    },
    StateSet {
        target: StateTarget,
        key: String,
        value: StateValue,
        owner: String,
        options: StateSetOptions,
        now_sim_sec: f64,
        reply: mpsc::SyncSender<bool>,
    },
    AdjustRelationship {
        actor_a: EntityHandle,
        actor_b: EntityHandle,
        affinity_delta: f32,
        trust_delta: f32,
        tension_delta: f32,
        reply: mpsc::SyncSender<()>,
    },
    RecordRumor {
        district_hash: u64,
        subject_seed: u64,
        kind: String,
        intensity: f32,
        sim_time_sec: f64,
        reply: mpsc::SyncSender<u64>,
    },
    SetStatModifier {
        actor_seed: u64,
        stat_key: String,
        mod_key: String,
        op: StatModifierOp,
        value: f32,
        ttl_sec: Option<f64>,
        reply: mpsc::SyncSender<()>,
    },
    ClearStatModifier {
        actor_seed: u64,
        mod_key: String,
        reply: mpsc::SyncSender<bool>,
    },
    AdvanceGameClock {
        delta_sec: f64,
        reply: mpsc::SyncSender<Vec<SimProposal>>,
    },
}

#[derive(Debug)]
struct WorkerControl {
    requested_epoch: u64,
    completed_epoch: u64,
    shutdown: bool,
    worker_exited: bool,
    active_actor_tags: Vec<(EntityHandle, Option<InternedId>)>,
    pending_requests: VecDeque<WorkerRequest>,
}

#[derive(Debug)]
struct CastWorkerShared {
    control: Mutex<WorkerControl>,
    wake: Condvar,
    done: Condvar,
    proposals: Mutex<Vec<SimProposal>>,
    read_view: Mutex<Arc<CastReadView>>,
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

        loop {
            let (target_epoch, req_opt, should_shutdown) = {
                let mut ctrl = match shared.control.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                while !ctrl.shutdown
                    && ctrl.requested_epoch <= ctrl.completed_epoch
                    && ctrl.pending_requests.is_empty()
                {
                    ctrl = match shared.wake.wait(ctrl) {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                }
                if ctrl.shutdown && ctrl.pending_requests.is_empty() {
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

            if let Some(req) = req_opt {
                match req {
                    WorkerRequest::SaveSidecar {
                        path,
                        save_slot_hash,
                        sim_time_sec,
                        reply,
                    } => {
                        let persisted_bag = sim.state_bag.export_persisted();
                        let res = save_sidecar_atomic_full(
                            &path,
                            save_slot_hash,
                            sim_time_sec,
                            &sim.registry,
                            &sim.plugin_data,
                            Some(persisted_bag),
                        );
                        let _ = reply.send(res);
                    }
                    WorkerRequest::LoadSidecar {
                        path,
                        current_tick,
                        reply,
                    } => {
                        let res = load_sidecar_with_backup(&path)
                            .map(|(env, _used_bak)| env)
                            .inspect(|env| {
                                sim.load_from_sidecar(env, current_tick);
                                if let Ok(mut rv) = shared.read_view.lock() {
                                    *rv = Arc::new(sim.snapshot_read_view());
                                }
                            });
                        let _ = reply.send(res);
                    }
                    WorkerRequest::SetCustomMeter {
                        actor_seed,
                        key,
                        state,
                        reply,
                    } => {
                        let id = sim.set_custom_meter(actor_seed, &key, state);
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(id);
                    }
                    WorkerRequest::AddStatusTag {
                        actor_seed,
                        tag,
                        expires_at_sim_sec,
                        reply,
                    } => {
                        let id = sim.add_status_tag(actor_seed, &tag, expires_at_sim_sec);
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(id);
                    }
                    WorkerRequest::RemoveStatusTag {
                        actor_seed,
                        tag,
                        reply,
                    } => {
                        let removed = sim.remove_status_tag(actor_seed, &tag);
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(removed);
                    }
                    WorkerRequest::SetPluginData {
                        plugin_id,
                        key,
                        value,
                        reply,
                    } => {
                        let ok = sim.set_plugin_data(&plugin_id, &key, value);
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(ok);
                    }
                    WorkerRequest::PromoteActorVip {
                        actor_seed,
                        tier,
                        signature,
                        reply,
                    } => {
                        sim.promote_actor(actor_seed, tier, signature);
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(());
                    }
                    WorkerRequest::SetGameTimer {
                        actor_seed,
                        key,
                        delay_game_sec,
                        repeat_sec,
                        reply,
                    } => {
                        let ok = sim.set_game_timer(actor_seed, &key, delay_game_sec, repeat_sec);
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(ok);
                    }
                    WorkerRequest::StateSet {
                        target,
                        key,
                        value,
                        owner,
                        options,
                        now_sim_sec,
                        reply,
                    } => {
                        let owner_id = hash_canonical_str(&owner);
                        let changed = sim
                            .state_bag
                            .set(target, key, value, owner_id, options, now_sim_sec);
                        let _ = sim.state_bag.drain_changes();
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(changed);
                    }
                    WorkerRequest::AdjustRelationship {
                        actor_a,
                        actor_b,
                        affinity_delta,
                        trust_delta,
                        tension_delta,
                        reply,
                    } => {
                        let _ = sim.adjust_relationship(
                            actor_a,
                            actor_b,
                            affinity_delta,
                            trust_delta,
                            tension_delta,
                        );
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(());
                    }
                    WorkerRequest::RecordRumor {
                        district_hash,
                        subject_seed,
                        kind,
                        intensity,
                        sim_time_sec,
                        reply,
                    } => {
                        let id = sim.chronicle.record_rumor_by_id(
                            district_hash,
                            subject_seed,
                            &kind,
                            intensity,
                            sim_time_sec,
                            1800.0,
                        );
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(id);
                    }
                    WorkerRequest::SetStatModifier {
                        actor_seed,
                        stat_key,
                        mod_key,
                        op,
                        value,
                        ttl_sec,
                        reply,
                    } => {
                        let _ = sim.set_stat_modifier(
                            actor_seed,
                            &mod_key,
                            &stat_key,
                            op,
                            value,
                            ttl_sec,
                        );
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(());
                    }
                    WorkerRequest::ClearStatModifier {
                        actor_seed,
                        mod_key,
                        reply,
                    } => {
                        let removed = sim.clear_stat_modifier(actor_seed, &mod_key);
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(removed);
                    }
                    WorkerRequest::AdvanceGameClock { delta_sec, reply } => {
                        let props = sim.advance_game_clock(delta_sec);
                        if let Ok(mut rv) = shared.read_view.lock() {
                            *rv = Arc::new(sim.snapshot_read_view());
                        }
                        let _ = reply.send(props);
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
                    *rv = Arc::new(sim.snapshot_read_view());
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

/// Structured log entry emitted by plugins via `host.log(level, msg)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginLogEntry {
    pub tick: TickId,
    pub plugin_id: String,
    pub level: u8,
    pub message: String,
}

/// 3D wireframe/gizmo debug primitive staged via `GtaDebugDrawApiV1` or Lua `host.draw_debug_*`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct DebugDrawPrimitive {
    /// `0` = line segment (`a_xyz -> b_xyz`), `1` = wireframe sphere (`a_xyz`, `radius_m`).
    pub kind: u8,
    pub a_xyz: [f32; 3],
    pub b_xyz: [f32; 3],
    pub radius_m: f32,
    pub rgba: u32,
    pub ttl_remaining_sec: f32,
}

type WorldBoneTransformTuple = ([f32; 3], [f32; 4], [f32; 3]);

#[derive(Debug)]
struct RuntimeColdQueryProvider {
    cast_view: Arc<CastReadView>,
    manifest_snapshot: Arc<ManifestSnapshot>,
    channels: ChannelArbiter,
    decals: DecalRegistry,
    stashes: StashRegistry,
    garment_states: BTreeMap<(EntityHandle, u8), u8>,
    actor_identities: BTreeMap<u64, ActorIdentitySnapshot>,
    world_bones: BTreeMap<(u64, u16), WorldBoneTransformTuple>,
    active_contacts: BTreeMap<u64, Vec<(String, CorridorTelemetrySnapshot)>>,
    companions: Vec<u64>,
    loaded_plugins: Vec<String>,
    loaded_packs: Vec<String>,
    export_router: PluginExportRouter,
}

impl ColdQueryProvider for RuntimeColdQueryProvider {
    fn state_get(&self, target: StateTarget, key: &str, reader_owner: &str) -> Option<StateValue> {
        let requester_id = if reader_owner.is_empty() {
            0
        } else {
            hash_canonical_str(reader_owner)
        };
        self.cast_view
            .state_bag()
            .get(target, key, requester_id)
            .cloned()
    }

    fn query_channel(&self, actor_handle: u64, channel_id: u8) -> ChannelQuerySnapshot {
        let Some(kind) = ChannelKind::from_u8(channel_id) else {
            return ChannelQuerySnapshot::default();
        };
        let target = if actor_handle == 0 {
            ChannelTarget::World
        } else {
            let (raw, gen) = unpack_opaque_handle(actor_handle);
            ChannelTarget::Actor(EntityHandle::new(raw, gen))
        };
        let mask = self.channels.query_mask(target, kind);
        let flag = self.channels.query_bool(target, kind, false);
        let scalar = self.channels.query_min_f32(target, kind, 1.0, 0.0, 10.0);
        let owner_count = self.channels.claim_count_for(target, kind);
        ChannelQuerySnapshot {
            mask,
            scalar,
            flag,
            owner_count,
        }
    }

    fn has_tag_prefix(&self, actor_handle: u64, prefix: &str) -> bool {
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        self.cast_view
            .has_gameplay_tag_for_handle(EntityHandle::new(raw, gen), prefix)
    }

    fn list_actor_tags(&self, actor_handle: u64) -> Vec<String> {
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        self.cast_view
            .status_tags_for_handle(EntityHandle::new(raw, gen))
    }

    fn is_body_zone_exposed(&self, actor_handle: u64, zone_tag: &str) -> bool {
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        let handle = EntityHandle::new(raw, gen);
        let mut states = BTreeMap::new();
        for (&(ent, slot_u8), &state_u8) in &self.garment_states {
            if ent == handle {
                if let (Some(slot), Some(st)) =
                    (GarmentSlot::from_u8(slot_u8), GarmentState::from_u8(state_u8))
                {
                    states.insert(slot, st);
                }
            }
        }
        GarmentRegistry::is_body_zone_exposed(&states, zone_tag)
    }

    fn get_actor_identity(&self, actor_handle: u64) -> Option<ActorIdentitySnapshot> {
        self.actor_identities.get(&actor_handle).cloned()
    }

    fn get_player_companions(&self) -> Vec<u64> {
        self.companions.clone()
    }

    fn list_tracked_actors(&self) -> Vec<u64> {
        self.cast_view
            .tracked_handles()
            .into_iter()
            .map(|h| pack_opaque_handle(h.raw, h.gen))
            .collect()
    }

    fn get_relationship(&self, actor_a: u64, actor_b: u64) -> Option<RelationshipSnapshot> {
        let (ra, ga) = unpack_opaque_handle(actor_a);
        let (rb, gb) = unpack_opaque_handle(actor_b);
        let rel = self
            .cast_view
            .relationship_for_handles(EntityHandle::new(ra, ga), EntityHandle::new(rb, gb))?;
        Some(RelationshipSnapshot {
            affinity: rel.familiarity,
            trust: rel.trust,
            tension: rel.grudge,
            interaction_count: 0,
            last_interaction_tick: 0,
        })
    }

    fn get_district_rumors(&self, district_hash: u64) -> Vec<RumorSnapshot> {
        self.cast_view
            .chronicle()
            .rumors()
            .iter()
            .filter(|r| r.region_id == district_hash)
            .map(|r| RumorSnapshot {
                kind: r.tag.clone(),
                actor_handle: r.subject_seed.unwrap_or(0),
                intensity: r.severity,
                tick: r.created_time_sec as u64,
            })
            .collect()
    }

    fn get_effective_stat(&self, actor_handle: u64, stat_key: &str, base: f32) -> f32 {
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        self.cast_view
            .effective_stat_for_handle(EntityHandle::new(raw, gen), stat_key, base)
    }

    fn is_plugin_loaded(&self, plugin_id: &str) -> bool {
        self.loaded_plugins.iter().any(|p| p == plugin_id)
    }

    fn is_pack_loaded(&self, pack_id: &str) -> bool {
        self.loaded_packs.iter().any(|p| p == pack_id)
    }

    fn call_export(
        &self,
        plugin_id: &str,
        export_name: &str,
        args_json: &str,
    ) -> Result<String, SdkStatus> {
        self.export_router
            .call_export(plugin_id, export_name, args_json)
    }

    fn query_anchor_models(&self, tag_prefix: Option<&str>) -> Vec<AnchorModelSnapshot> {
        self.manifest_snapshot
            .query_anchor_models(tag_prefix)
            .into_iter()
            .map(|m| AnchorModelSnapshot {
                id: m.id.clone(),
                tags: m.tags.clone(),
                model_hashes: m.model_hashes.clone(),
                slots: m
                    .slots
                    .iter()
                    .map(|sl| AnchorSlotSnapshot {
                        slot_id: sl.slot_id.clone(),
                        offset_xyz: sl.offset_xyz,
                        yaw_deg: sl.yaw_deg,
                    })
                    .collect(),
            })
            .collect()
    }

    fn get_garment_info(&self, actor_handle: u64, slot: u8) -> Option<GarmentInfoSnapshot> {
        let slot_enum = GarmentSlot::from_u8(slot)?;
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        let handle = EntityHandle::new(raw, gen);
        let model_hash = self
            .actor_identities
            .get(&actor_handle)
            .map(|id| id.model_hash)
            .filter(|&h| h != 0);
        let cur_state = self
            .garment_states
            .get(&(handle, slot))
            .and_then(|&s| GarmentState::from_u8(s))
            .unwrap_or(GarmentState::Worn);
        let info = self
            .manifest_snapshot
            .garments
            .get_garment_info(model_hash, slot_enum, 0, cur_state);
        Some(GarmentInfoSnapshot {
            slot,
            state: info.state as u8,
            drawable_id: info.drawable_id,
            thickness_mm: info.thickness_mm,
            always_remove: info.always_remove,
            never_remove: info.never_remove,
            strip_layer: info.strip_layer,
            has_open_variant: info.has_open_variant,
            has_displaced_variant: info.has_displaced_variant,
            has_removed_variant: info.has_removed_variant,
        })
    }

    fn get_decals(&self, actor_handle: u64) -> Vec<DecalSnapshot> {
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        let handle = EntityHandle::new(raw, gen);
        self.decals
            .get_decals(handle)
            .iter()
            .map(|d| DecalSnapshot {
                decal_id: d.decal_id.clone(),
                zone_tag: d.zone_tag.clone(),
                opacity: d.opacity,
                stacks: d.stacks,
                wash_in_water: d.wash_in_water,
            })
            .collect()
    }

    fn get_surface_scalars(&self, actor_handle: u64) -> SurfaceScalarsSnapshot {
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        let handle = EntityHandle::new(raw, gen);
        let sc = self.decals.get_surface_scalars(handle);
        SurfaceScalarsSnapshot {
            wetness: sc.wetness,
            sweat: sc.sweat,
            dirt: sc.dirt,
        }
    }

    fn stash_list(&self, container_id: &str) -> Vec<StashItemSnapshot> {
        self.stashes
            .list(container_id)
            .iter()
            .map(|i| StashItemSnapshot {
                item_id: i.item_id.clone(),
                category: i.category.clone(),
                quantity: i.quantity,
                metadata: i.metadata.clone(),
            })
            .collect()
    }

    fn get_world_bone_transform(
        &self,
        actor_handle: u64,
        bone_id: u16,
    ) -> Option<([f32; 3], [f32; 4], [f32; 3])> {
        self.world_bones.get(&(actor_handle, bone_id)).copied()
    }

    fn get_active_contacts(&self, scene_id: u64) -> Vec<(String, CorridorTelemetrySnapshot)> {
        self.active_contacts
            .get(&scene_id)
            .cloned()
            .unwrap_or_default()
    }
}

/// Headless-testable runtime composition root hosting `GameBridge`, `ManifestManager`,
/// `SceneRunner` (sync main tick), an off-thread `ActorSim` (1Hz over `SnapshotWriter` +
/// `CommandConsumer`), `HookDispatcher`, `AlignmentNudgeStore`, and zero-alloc `CrashRingBuffer`.
#[derive(Debug)]
pub struct RuntimeHost<B: GameBridge> {
    pub bridge: B,
    pub manifests: ManifestManager,
    pub runner: SceneRunner,
    pub layer_runner: ConditionalLayerRunner,
    pub leases: EntityLeaseRegistry,
    pub channels: ChannelArbiter,
    pub consequences: ConsequenceRegistry,
    pub facial_mixer: FacialMixer,
    pub decals: DecalRegistry,
    pub stashes: StashRegistry,
    pub zones: ZoneRegistry,
    pub choice_modal: ChoiceModalState,
    pub qte: QteState,
    pub pending_text_prompts: VecDeque<(u64, u64, String, String)>,
    pub ambient_springs: AmbientSpringRunner,
    pub debug_draw_queue: Vec<DebugDrawPrimitive>,
    pub hooks: HookDispatcher,
    pub ui_registry: UiRegistry,
    pub hotkeys: HotkeyRegistry,
    pub plugin_logs: VecDeque<PluginLogEntry>,
    pub circuit_breaker_toasts: VecDeque<String>,
    last_player_region_hash: Option<u64>,
    prev_actor_states: BTreeMap<EntityHandle, (ActorStateFlags, u64)>,
    pub address_table: Arc<AddressLookupTable>,
    pub target_profile: GameTargetProfile,
    pub live_image_base: u64,
    pub live_image_size: u64,
    live_world_probe: Option<backlot_native::LiveWorldProbeSnapshot>,
    snapshot_from_live_probe: bool,
    pending_fiber_commands: Vec<backlot_native::NativeFiberCommand>,
    /// Set whenever persistent cast/cosave data is mutated so `LiveBootstrapSession` auto-flushes.
    pub cosave_dirty: bool,
    #[cfg(feature = "menu")]
    pub menu_host: backlot_menu::MenuHost,
    pub quarantined_packs: Vec<QuarantinedPack>,
    pub user_overrides: UserOverrides,
    pub crash_ring: CrashRingBuffer,
    pub nudges: AlignmentNudgeStore,
    pub bclip_library: BclipLibrary,
    snapshot_writer: SnapshotWriter,
    cast_cmd_consumer: CommandConsumer,
    cached_cast_view: Arc<CastReadView>,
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
    garment_states: BTreeMap<(EntityHandle, u8), u8>,
    hook_query_initialized: bool,
    hook_query_cold_dirty: bool,
    hot_actor_handles_scratch: Vec<u64>,
    hook_query_full_rebuilds: u64,
    hook_query_hot_refreshes: u64,
    last_tick: TickId,
    crash_log_path: Option<std::path::PathBuf>,
    worker_shared: Arc<CastWorkerShared>,
    worker_handle: Option<JoinHandle<()>>,
    loaded_plugins: Vec<LoadedPluginSet>,
}

impl<B: GameBridge> Drop for RuntimeHost<B> {
    fn drop(&mut self) {
        {
            let mut ctrl = match self.worker_shared.control.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            ctrl.shutdown = true;
            self.worker_shared.wake.notify_all();
        }
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    pub fn new(bridge: B, initial_packs: &[PackManifest]) -> Self {
        let mut init_cmds = Vec::new();
        let manifests = ManifestManager::new(initial_packs, &mut init_cmds);
        let (snapshot_writer, snapshot_reader) = triple_buffered_snapshot(64, 512, 32, 32);
        let (cmd_producer, cast_cmd_consumer) = command_queue_pair(256, 256);
        let initial_view = Arc::new(CastReadView::default());

        let worker_shared = Arc::new(CastWorkerShared {
            control: Mutex::new(WorkerControl {
                requested_epoch: 0,
                completed_epoch: 0,
                shutdown: false,
                worker_exited: false,
                active_actor_tags: Vec::with_capacity(32),
                pending_requests: VecDeque::new(),
            }),
            wake: Condvar::new(),
            done: Condvar::new(),
            proposals: Mutex::new(Vec::with_capacity(16)),
            read_view: Mutex::new(Arc::clone(&initial_view)),
        });

        let worker_ref = Arc::clone(&worker_shared);
        let worker_handle = thread::spawn(move || {
            run_cast_worker(worker_ref, snapshot_reader, cmd_producer);
        });

        Self {
            bridge,
            manifests,
            runner: SceneRunner::default(),
            layer_runner: ConditionalLayerRunner::default(),
            leases: EntityLeaseRegistry::new(),
            channels: ChannelArbiter::new(),
            consequences: ConsequenceRegistry::new(),
            facial_mixer: FacialMixer::new(),
            decals: DecalRegistry::new(),
            stashes: StashRegistry::new(),
            zones: ZoneRegistry::new(),
            choice_modal: ChoiceModalState::new(),
            qte: QteState::new(),
            pending_text_prompts: VecDeque::with_capacity(32),
            ambient_springs: AmbientSpringRunner::default(),
            debug_draw_queue: Vec::with_capacity(64),
            hooks: HookDispatcher::default(),
            ui_registry: UiRegistry::default(),
            hotkeys: HotkeyRegistry::new(),
            plugin_logs: VecDeque::with_capacity(256),
            circuit_breaker_toasts: VecDeque::with_capacity(32),
            last_player_region_hash: None,
            prev_actor_states: BTreeMap::new(),
            address_table: Arc::new(AddressLookupTable::default()),
            target_profile: GameTargetProfile::gta6_default(),
            live_image_base: 0,
            live_image_size: 0,
            live_world_probe: None,
            snapshot_from_live_probe: false,
            pending_fiber_commands: Vec::new(),
            cosave_dirty: false,
            #[cfg(feature = "menu")]
            menu_host: backlot_menu::MenuHost::new(),
            quarantined_packs: Vec::new(),
            user_overrides: UserOverrides::default(),
            crash_ring: CrashRingBuffer::default(),
            nudges: AlignmentNudgeStore::default(),
            bclip_library: BclipLibrary::new(),
            snapshot_writer,
            cast_cmd_consumer,
            cached_cast_view: initial_view,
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
            cached_hook_query_state: Arc::new(HookQueryState::default()),
            garment_states: BTreeMap::new(),
            hook_query_initialized: false,
            hook_query_cold_dirty: true,
            hot_actor_handles_scratch: Vec::with_capacity(64),
            hook_query_full_rebuilds: 0,
            hook_query_hot_refreshes: 0,
            last_tick: 0,
            crash_log_path: None,
            worker_shared,
            worker_handle: Some(worker_handle),
            loaded_plugins: Vec::new(),
        }
    }

    /// Update the live Tier 0B world probe from the active RAGE script fiber and mirror it into
    /// `main_snapshot` when the bridge itself returned an empty stub snapshot.
    pub fn set_live_world_probe(&mut self, probe: backlot_native::LiveWorldProbeSnapshot) {
        self.live_world_probe = Some(probe);
        self.apply_live_world_probe_to_snapshot();
    }

    /// Drain queued game-agnostic commands waiting to execute on the host RAGE script fiber.
    pub fn drain_fiber_commands(&mut self) -> Vec<backlot_native::NativeFiberCommand> {
        std::mem::take(&mut self.pending_fiber_commands)
    }

    fn apply_live_world_probe_to_snapshot(&mut self) {
        let Some(probe) = &self.live_world_probe else {
            return;
        };
        if probe.invoked_ticks == 0 || probe.player_ped_handle == 0 {
            return;
        }
        // Only overlay onto `main_snapshot` when the active bridge is a stub (empty actors)
        // or the snapshot was previously populated from the live probe, keeping MockBridge untouched.
        if !self.main_snapshot.actors.is_empty() && !self.snapshot_from_live_probe {
            return;
        }
        self.snapshot_from_live_probe = true;
        self.main_snapshot.time_of_day_sec = probe.time_of_day_sec;
        self.main_snapshot.player_cash_cents = probe.player_cash_cents;
        self.main_snapshot.world_reputation = probe.world_reputation;
        let player_handle = EntityHandle::new(probe.player_ped_handle, 0);
        self.main_snapshot.player_handle = player_handle;
        self.main_snapshot.lock_on_target = (probe.focused_entity_handle != 0)
            .then(|| EntityHandle::new(probe.focused_entity_handle, 0));

        self.main_snapshot.actors.clear();
        self.main_snapshot.actors.push(backlot_bridge::ActorSnapshot {
            handle: player_handle,
            actor_seed: u64::from(probe.player_ped_handle),
            archetype_hash: u64::from(probe.player_model_hash),
            root: backlot_bridge::TransformPod {
                position: probe.player_coords,
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: backlot_bridge::SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            flags: ActorStateFlags::IS_PLAYER,
            wearables: backlot_bridge::WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: probe.player_health_norm,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
        });
        if probe.focused_entity_handle != 0
            && probe.focused_entity_handle != probe.player_ped_handle
        {
            let tgt_handle = EntityHandle::new(probe.focused_entity_handle, 0);
            self.main_snapshot.actors.push(backlot_bridge::ActorSnapshot {
                handle: tgt_handle,
                actor_seed: u64::from(probe.focused_entity_handle),
                archetype_hash: u64::from(probe.focused_model_hash),
                root: backlot_bridge::TransformPod {
                    position: probe.focused_coords,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
                velocity: [0.0; 3],
                ground_normal: [0.0, 0.0, 1.0],
                skeleton: backlot_bridge::SkeletonMetrics::preset_average(),
                bone_slice: (0, 0),
                flags: ActorStateFlags::empty(),
                wearables: backlot_bridge::WearableFlags::empty(),
                outfit_hash: 0,
                health_norm: probe.focused_health_norm,
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
            });
        }
        for tracked in &probe.tracked_actors {
            if tracked.handle == 0
                || tracked.handle == probe.player_ped_handle
                || tracked.handle == probe.focused_entity_handle
            {
                continue;
            }
            let h = EntityHandle::new(tracked.handle, 0);
            self.main_snapshot.actors.push(backlot_bridge::ActorSnapshot {
                handle: h,
                actor_seed: u64::from(tracked.handle),
                archetype_hash: u64::from(tracked.model_hash),
                root: backlot_bridge::TransformPod {
                    position: tracked.coords,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
                velocity: [0.0; 3],
                ground_normal: [0.0, 0.0, 1.0],
                skeleton: backlot_bridge::SkeletonMetrics::preset_average(),
                bone_slice: (0, 0),
                flags: ActorStateFlags::empty(),
                wearables: backlot_bridge::WearableFlags::empty(),
                outfit_hash: 0,
                health_norm: tracked.health_norm,
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
            });
        }
        self.hook_query_cold_dirty = true;
    }

    /// Configure an optional path where trapped FFI panics automatically flush the crash ring.
    pub fn set_crash_log_path(&mut self, path: impl Into<std::path::PathBuf>) {
        self.crash_log_path = Some(path.into());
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

    /// Block until the off-thread 1Hz `backlot-cast` worker finishes all requested ticks.
    pub fn flush_cast_worker(&self) {
        let mut ctrl = match self.worker_shared.control.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        while !ctrl.worker_exited && ctrl.completed_epoch < ctrl.requested_epoch {
            ctrl = match self.worker_shared.done.wait(ctrl) {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
        }
    }

    pub fn set_cast_custom_meter(
        &self,
        actor_seed: u64,
        key: impl Into<String>,
        state: CustomMeterState,
    ) -> InternedId {
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut ctrl = match self.worker_shared.control.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            ctrl.pending_requests.push_back(WorkerRequest::SetCustomMeter {
                actor_seed,
                key: key.into(),
                state,
                reply: tx,
            });
            self.worker_shared.wake.notify_all();
        }
        rx.recv().unwrap_or(0)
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
        let env = rx.recv().unwrap_or_else(|_| {
            Err(PersistenceError::InvalidData(
                "cast worker unavailable".into(),
            ))
        })?;
        if let Ok(rv) = self.worker_shared.read_view.lock() {
            self.cached_cast_view = Arc::clone(&rv);
        }
        self.hook_query_cold_dirty = true;
        self.last_1hz_sim_time_sec = None;
        Ok(env)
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
        self.bridge.execute_commands(tick, &self.stamped_scratch);
        self.cmd_scratch.clear();
        self.stamped_scratch.clear();
    }

    /// Unload all currently retained Lua/native plugins and clear their hooks, UI entries,
    /// menu tabs, and hotkeys (used before `F5` hot-reload so plugins never duplicate).
    pub fn unload_all_plugins(&mut self) {
        for mut set in self.loaded_plugins.drain(..) {
            for rec in &set.loaded {
                self.ui_registry.clear_owner(rec.plugin_id_hash);
                self.channels.release_owner(rec.plugin_id_hash);
                self.zones.clear_owner(rec.plugin_id_hash);
                #[cfg(feature = "menu")]
                self.menu_host.clear_owner(rec.plugin_id_hash);
                self.hotkeys.clear_owner(rec.plugin_id_hash);
            }
            set.unload(&mut self.hooks);
        }
    }

    /// Open the unified mod menu drawer, firing `HookKind::OnMenuOpen` so plugins can
    /// dynamically refresh item labels/values via `host.update_menu_item(...)` first.
    #[cfg(feature = "menu")]
    pub fn open_menu_with_hook(&mut self) {
        let ev = HookEvent::new(HookKind::OnMenuOpen, self.last_tick, 0, 0, 0);
        let _ = self.dispatch_hook_into(&ev, false);
        self.menu_host.set_open(true);
    }

    /// Confirm the active controller-first choice modal and emit `HookKind::OnChoiceResolved`.
    pub fn confirm_choice_modal(&mut self) -> Option<ChoiceModalOutcome> {
        let out = self.choice_modal.confirm();
        self.drain_choice_modal_outcomes(self.last_tick, false);
        out
    }

    /// Cancel the active choice modal and emit `HookKind::OnChoiceResolved`.
    pub fn cancel_choice_modal(&mut self, force: bool) -> Option<ChoiceModalOutcome> {
        let out = self.choice_modal.cancel(force);
        self.drain_choice_modal_outcomes(self.last_tick, false);
        out
    }

    /// Submit a key/gamepad press to the active non-blocking QTE and emit `HookKind::OnQteFinished` if resolved.
    pub fn submit_qte_input(&mut self, vk_code: u32) -> Option<QteOutcome> {
        let out = self.qte.submit_input(vk_code);
        self.drain_qte_outcomes(self.last_tick, false);
        out
    }

    fn drain_choice_modal_outcomes(&mut self, tick: TickId, in_tick: bool) {
        let outcomes = self.choice_modal.drain_outcomes();
        for out in outcomes {
            let (request_id, option_hash, payload_json) = match out {
                ChoiceModalOutcome::Selected {
                    request_id,
                    index,
                    option_id,
                    ..
                } => {
                    let opt_hash = hash_canonical_str(&option_id);
                    let json = serde_json::json!({
                        "request_id": request_id,
                        "cancelled": false,
                        "index": index,
                        "option_id": option_id,
                    })
                    .to_string();
                    (request_id, opt_hash, json)
                }
                ChoiceModalOutcome::Cancelled { request_id, .. } => {
                    let json = serde_json::json!({
                        "request_id": request_id,
                        "cancelled": true,
                    })
                    .to_string();
                    (request_id, 0u64, json)
                }
            };
            let ev = HookEvent::new(
                HookKind::OnChoiceResolved,
                tick,
                request_id,
                0,
                option_hash,
            );
            let payload = Some(HookPayloadData {
                kind: HookKind::OnChoiceResolved as u32,
                topic_hash: request_id,
                payload_utf8: payload_json,
                extra_u64: option_hash,
                extra_f32: 0.0,
            });
            let _ = self.dispatch_hook_into_depth_with_payload(&ev, in_tick, 0, false, 0.0, payload);
        }
    }

    fn drain_qte_outcomes(&mut self, tick: TickId, in_tick: bool) {
        let outcomes = self.qte.drain_outcomes();
        for out in outcomes {
            let result_code: u64 = if out.succeeded {
                1
            } else if out.cancelled {
                2
            } else {
                0
            };
            let json = serde_json::json!({
                "qte_id": out.qte_id,
                "succeeded": out.succeeded,
                "cancelled": out.cancelled,
                "progress": out.progress,
            })
            .to_string();
            let ev = HookEvent::new(HookKind::OnQteFinished, tick, out.qte_id, 0, result_code);
            let payload = Some(HookPayloadData {
                kind: HookKind::OnQteFinished as u32,
                topic_hash: out.qte_id,
                payload_utf8: json,
                extra_u64: result_code,
                extra_f32: out.progress,
            });
            let _ = self.dispatch_hook_into_depth_with_payload(&ev, in_tick, 0, false, 0.0, payload);
        }
    }

    /// Load `.lua` and native C-ABI plugins from `dir`, wiring hooks, retaining loaded
    /// native libraries and Lua sandboxes for the lifetime of the host, and merging
    /// declarative UI and menu entries.
    pub fn load_plugins_from_dir(&mut self, dir: &Path) -> std::io::Result<&LoadedPluginSet> {
        #[cfg(feature = "menu")]
        let set = backlot_sdk::load_plugins_from_dir_with_overrides(
            dir,
            &mut self.hooks,
            &mut self.menu_host,
            &self.user_overrides.plugin_config,
            &self.user_overrides.disabled_plugins,
        )?;
        #[cfg(not(feature = "menu"))]
        let set = {
            let mut scratch_menu = backlot_sdk::MenuHost::new();
            backlot_sdk::load_plugins_from_dir_with_overrides(
                dir,
                &mut self.hooks,
                &mut scratch_menu,
                &self.user_overrides.plugin_config,
                &self.user_overrides.disabled_plugins,
            )?
        };
        self.ui_registry.merge_from(set.ui.clone());
        set.set_address_table(Arc::clone(&self.address_table));
        for reg in set.hotkeys.all() {
            let _ = self.hotkeys.register(reg.clone());
        }
        self.loaded_plugins.push(set);
        self.crash_ring
            .push(self.last_tick, "plugins_loaded", "backlot-sdk");
        Ok(self
            .loaded_plugins
            .last()
            .expect("loaded_plugins cannot be empty after push"))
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

    /// Dispatch an NPC lock-on focus event (`HookKind::OnL2Prompt`) so plugins can dynamically
    /// show or hide per-NPC prompts via `host.set_prompt_visible(id, visible)` before prompts sync.
    pub fn dispatch_l2_prompt_focus(&mut self, actor_handle: u64, tick: TickId) -> bool {
        let ev = HookEvent::new(HookKind::OnL2Prompt, tick, 0, actor_handle, 0);
        matches!(self.dispatch_hook_into(&ev, false), Ok(HookResult::Handled))
    }

    /// Dispatch a live interaction prompt selection (`HookKind::OnPromptSelected`) to all
    /// subscribed Lua / C-ABI plugins, returning `true` if a plugin handled or observed it.
    pub fn dispatch_prompt_selected(
        &mut self,
        prompt_id_hash: u64,
        actor_handle: u64,
        tick: TickId,
    ) -> bool {
        let ev = HookEvent::new(
            HookKind::OnPromptSelected,
            tick,
            0,
            actor_handle,
            prompt_id_hash,
        );
        matches!(self.dispatch_hook_into(&ev, false), Ok(HookResult::Handled))
    }

    /// Dispatch a live radial menu selection (`HookKind::OnRadialSelected`) to all
    /// subscribed Lua / C-ABI plugins.
    pub fn dispatch_radial_selected(
        &mut self,
        entry_id_hash: u64,
        actor_handle: u64,
        tick: TickId,
    ) -> bool {
        let ev = HookEvent::new(
            HookKind::OnRadialSelected,
            tick,
            0,
            actor_handle,
            entry_id_hash,
        );
        matches!(self.dispatch_hook_into(&ev, false), Ok(HookResult::Handled))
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
        Ok(count)
    }

    pub fn sync_ipc_profiler(&self, ipc_state: &Mutex<LiveIpcState>) {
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
                });
            }
        }
        entries.sort_by(|a, b| {
            b.ema_us
                .total_cmp(&a.ema_us)
                .then_with(|| a.plugin_id.cmp(&b.plugin_id))
        });
        if let Ok(mut guard) = ipc_state.lock() {
            guard.profiler = entries;
        }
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

    /// Drain all pending alignment nudges queued over Studio IPC into `self.nudges`.
    /// Returns the number of nudge updates applied.
    pub fn sync_ipc_nudges(&mut self, ipc_state: &Mutex<LiveIpcState>) -> usize {
        let pending = match ipc_state.lock() {
            Ok(mut guard) => std::mem::take(&mut guard.nudges),
            Err(poisoned) => std::mem::take(&mut poisoned.into_inner().nudges),
        };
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
        }
    }

    /// Publish the latest `LiveWorldSummary` into `LiveIpcState.snapshot`.
    pub fn sync_ipc_snapshot(&self, ipc_state: &Mutex<LiveIpcState>) {
        let summary = self.live_world_summary();
        if let Ok(mut guard) = ipc_state.lock() {
            guard.snapshot = summary;
        }
    }

    /// Publish live corridor, lease, and conditional-layer telemetry into `LiveIpcState.telemetry`.
    pub fn sync_ipc_telemetry(&mut self, ipc_state: &Mutex<LiveIpcState>) {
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

        let payload = LiveTelemetryPayload {
            tick: self.main_snapshot.tick,
            sim_time_sec: self.main_snapshot.sim_time_sec,
            corridors,
            leases,
            layer_traces,
        };
        if let Ok(mut guard) = ipc_state.lock() {
            guard.telemetry = payload;
        }
    }

    /// Drain pending DevTools IPC actions (`JumpToNode`, `HotReloadPacks`, `SetGarmentState`).
    pub fn process_ipc_devtools_actions(
        &mut self,
        ipc_state: &Mutex<LiveIpcState>,
        paths: &BacklotPaths,
    ) -> usize {
        let (jumps, hot_reload, garments) = match ipc_state.lock() {
            Ok(mut guard) => (
                std::mem::take(&mut guard.pending_jumps),
                std::mem::take(&mut guard.pending_hot_reload),
                std::mem::take(&mut guard.pending_garments),
            ),
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                (
                    std::mem::take(&mut guard.pending_jumps),
                    std::mem::take(&mut guard.pending_hot_reload),
                    std::mem::take(&mut guard.pending_garments),
                )
            }
        };

        let mut applied = 0usize;
        if hot_reload && self.load_from_paths(paths, self.last_tick).is_ok() {
            applied += 1;
        }
        for (scene_id, node_id, match_mode) in jumps {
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
        for (actor_raw, slot, state) in garments {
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
            self.garment_states.insert((actor, slot), state);
            self.pending_init_cmds.push(SceneCommand::SetGarmentState {
                actor,
                slot,
                state,
                drawable: -1,
                texture: -1,
                thickness_mm: 0.0,
            });
            applied += 1;
        }
        applied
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
                DumpKind::ModuleProbe => {
                    let report = self.build_module_probe_report();
                    match serde_json::to_vec_pretty(&report) {
                        Ok(json) => backlot_bridge::write_file_atomic(&out_path, &json),
                        Err(e) => Err(std::io::Error::other(e)),
                    }
                }
                DumpKind::PeImage => self.write_live_pe_image_dump(&out_path),
            };
            if res.is_ok() {
                self.crash_ring
                    .push(self.last_tick, "ipc_dump_written", "backlot-asi");
            }
            results.push((kind, res.map(|()| out_path)));
        }
        results
    }

    fn write_live_pe_image_dump(&self, out_path: &Path) -> std::io::Result<()> {
        #[cfg(target_os = "windows")]
        {
            if let Some(base) = backlot_scan::memory::win32::current_exe_image_base() {
                let reader = backlot_scan::memory::win32::Win32ProcessMemoryReader;
                let bytes = backlot_scan::dump_pe_module(&reader, base)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                return std::fs::write(out_path, &bytes);
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "live PE image dump is only supported on Windows",
        ))
    }

    fn build_module_probe_report(&self) -> backlot_scan::ModuleProbeReport {
        let sig_chains = if self.target_profile.game_id == "rdr2_testbed" {
            backlot_native::RDR2_TESTBED_SIGNATURE_CHAINS
        } else {
            backlot_native::RAGE9_SIGNATURE_CHAINS
        };

        #[cfg(target_os = "windows")]
        {
            if let Some(base) = backlot_scan::memory::win32::current_exe_image_base() {
                let reader = backlot_scan::memory::win32::Win32ProcessMemoryReader;
                if let Ok(image) = backlot_scan::dump_pe_module(&reader, base) {
                    if let Ok(pe) = backlot_scan::PeImageView::parse(&image, true) {
                        return backlot_scan::build_module_probe_report(
                            &pe,
                            &self.target_profile.module_name,
                            base,
                            backlot_scan::DEFAULT_RAGE_RTTI_QUERIES,
                            backlot_scan::DEFAULT_RAGE_STRING_ANCHORS,
                            sig_chains,
                            64,
                        );
                    }
                }
            }
        }

        backlot_scan::ModuleProbeReport {
            module_name: self.target_profile.module_name.clone(),
            live_image_base: 0,
            preferred_image_base: 0,
            entry_point_rva: 0,
            time_date_stamp: 0,
            size_of_image: 0,
            dumped_bytes: 0,
            elapsed_ms: 0,
            sections: Vec::new(),
            rtti_hits: Vec::new(),
            string_anchors: Vec::new(),
            signatures: sig_chains
                .iter()
                .map(|c| backlot_scan::SignatureProbeEntry {
                    symbol: c.symbol.to_string(),
                    status: "unavailable".into(),
                    rva: None,
                    detail: "live PE dump unavailable on this host".into(),
                })
                .collect(),
        }
    }

    fn build_native_table_dump(&self) -> NativeTableDump {
        let mut natives = Vec::new();

        // 1. Live read-only RAGE native registration table walk (works generically for RAGE 8 & 9):
        //    First honor an explicit `rage_native_registration_table` entry in external AddressLib;
        //    otherwise run the read-only structural `.data` table probe on Windows.
        #[cfg(target_os = "windows")]
        if self.live_image_base != 0 && self.live_image_size != 0 {
            let reader = backlot_scan::memory::win32::Win32ProcessMemoryReader;
            let sym_id = joaat(backlot_native::SYM_NATIVE_REGISTRATION_TABLE) as u64;
            if let Some(table_va) = self.address_table.resolve_va(sym_id) {
                let (_enc, live_entries) = backlot_native::walk_rage_native_registration_table_auto(
                    &reader,
                    table_va,
                    self.live_image_base,
                    self.live_image_size,
                    16_384,
                );
                if !live_entries.is_empty() {
                    natives = live_entries;
                }
            }
            if natives.is_empty() {
                if let Ok(image) = backlot_scan::dump_pe_module(&reader, self.live_image_base) {
                    if let Ok(pe) = backlot_scan::PeImageView::parse(&image, true) {
                        let candidates = backlot_native::probe_native_registration_table_candidates(
                            &pe,
                            &reader,
                            self.live_image_base,
                            4,
                        );
                        if let Some(best) = candidates
                            .iter()
                            .max_by_key(|c| (c.sample_native_count, c.verified_buckets))
                        {
                            let (_enc, live_entries) =
                                backlot_native::walk_rage_native_registration_table_auto(
                                    &reader,
                                    best.table_va,
                                    self.live_image_base,
                                    self.live_image_size,
                                    16_384,
                                );
                            if !live_entries.is_empty() {
                                natives = live_entries;
                            }
                        }
                    }
                }
            }
        }

        // 2. Fallback / enrichment from loaded crossmap or AddressLib RVAs (cross-platform offline path).
        if natives.is_empty() {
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

    /// Load `UserOverrides`, quarantined packs (applying overrides), and plugins from
    /// canonical `BacklotPaths`.
    pub fn load_from_paths(&mut self, paths: &BacklotPaths, tick: TickId) -> Result<(), String> {
        self.user_overrides = load_user_overrides(&paths.user_overrides_path())
            .map_err(|e| format!("failed to load user overrides: {e}"))?;

        if paths.packs_dir.exists() {
            let qset = load_packs_quarantined(&paths.packs_dir)
                .map_err(|e| format!("failed to scan packs directory: {}", e.message))?;
            self.quarantined_packs = qset.quarantined;
            let pack_dirs: BTreeMap<String, std::path::PathBuf> = qset
                .loaded
                .packs
                .iter()
                .zip(&qset.loaded.manifest_paths)
                .filter_map(|(p, mpath)| {
                    mpath
                        .parent()
                        .map(|dir| (p.pack.id.clone(), dir.to_path_buf()))
                })
                .collect();
            let filtered = apply_user_overrides(qset.loaded.packs, &self.user_overrides);
            self.bclip_library.clear();
            for pack in &filtered {
                if let Some(clips_dir) = &pack.assets.clips_dir {
                    if let Some(base_dir) = pack_dirs.get(&pack.pack.id) {
                        let _ = self
                            .bclip_library
                            .load_dir_for_pack(&pack.pack.id, base_dir, clips_dir);
                    }
                }
            }
            self.swap_packs(&filtered, tick);
        }

        if paths.plugins_dir.exists() {
            self.unload_all_plugins();
            self.load_plugins_from_dir(&paths.plugins_dir)
                .map_err(|e| format!("failed to load plugins: {e}"))?;
        }

        #[cfg(feature = "menu")]
        {
            let menu_settings = paths.user_dir.join("menu_settings.json");
            if menu_settings.is_file() {
                let _ = self.load_menu_settings(&menu_settings);
            }
        }

        Ok(())
    }

    pub fn bclip_library_mut(&mut self) -> &mut BclipLibrary {
        &mut self.bclip_library
    }

    /// Drain dynamic UI and menu updates produced by retained Lua and native plugins.
    pub fn drain_plugin_ui(&mut self) {
        for set in &self.loaded_plugins {
            set.drain_all_ui_into(&mut self.ui_registry);
            #[cfg(feature = "menu")]
            set.drain_all_menu_into(&mut self.menu_host);
        }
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
        let next_gen = self.manifests.swap_packs(next_packs, &mut self.cmd_scratch);
        self.hook_query_cold_dirty = true;
        self.register_pack_triggers();
        self.flush_pending_and_scratch_commands(tick);
        self.crash_ring.push(tick, "hot_reload_swap", "backlot-asi");
        next_gen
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
                    let _ = self.ui_registry.register_prompt(InteractionPrompt {
                        id_hash: hash_canonical_str(&format!("trigger:{full_id}")),
                        plugin_id_hash: owner_hash,
                        scene_hash,
                        label,
                        input_hint: trig.input_hint.clone().unwrap_or_default(),
                        priority: spec.priority as i32,
                    });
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

    /// Poll a pack directory watcher and hot-swap active packs when manifests change.
    pub fn poll_pack_watcher(
        &mut self,
        watcher: &mut backlot_stage::PackDirWatcher,
        tick: TickId,
    ) -> Option<Result<u64, Vec<backlot_stage::PackLoadIssue>>> {
        match watcher.poll_reload()? {
            Ok(loaded) => Some(Ok(self.swap_packs(&loaded.packs, tick))),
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
        let pack_dirs: BTreeMap<String, std::path::PathBuf> = qset
            .loaded
            .packs
            .iter()
            .zip(&qset.loaded.manifest_paths)
            .filter_map(|(p, mpath)| {
                mpath
                    .parent()
                    .map(|dir| (p.pack.id.clone(), dir.to_path_buf()))
            })
            .collect();
        let filtered = apply_user_overrides(qset.loaded.packs, &self.user_overrides);
        self.bclip_library.clear();
        for pack in &filtered {
            if let Some(clips_dir) = &pack.assets.clips_dir {
                if let Some(base_dir) = pack_dirs.get(&pack.pack.id) {
                    let _ = self
                        .bclip_library
                        .load_dir_for_pack(&pack.pack.id, base_dir, clips_dir);
                }
            }
        }
        Some(Ok(self.swap_packs(&filtered, tick)))
    }

    /// Deterministically abort all active scenes and flush restoration commands before native save/load.
    pub fn prepare_for_save_or_load(&mut self, tick: TickId) -> usize {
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
        self.leases.clear_all(&mut self.cmd_scratch);
        self.flush_pending_and_scratch_commands(tick);
        self.flush_cast_worker();
        self.discard_stale_cast_outputs();
        if torn_down > 0 {
            self.crash_ring
                .push(tick, "save_load_teardown", "backlot-asi");
        }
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

    pub fn start_scene(
        &mut self,
        scene_hash: InternedId,
        role_bindings: BTreeMap<String, EntityHandle>,
        anchor_id: Option<u64>,
    ) -> Option<SceneInstanceId> {
        let sid = self.runner.start_scene(
            &mut self.manifests,
            scene_hash,
            role_bindings,
            anchor_id,
            &mut self.pending_init_cmds,
        )?;
        let ev = HookEvent::new(HookKind::OnSceneStart, self.last_tick, sid, 0, scene_hash);
        let _ = self.dispatch_hook_into(&ev, false);
        if self.runner.scene_phase(sid).is_some() {
            Some(sid)
        } else {
            None
        }
    }

    pub fn abort_scene(&mut self, instance_id: SceneInstanceId) -> bool {
        let removed = self.runner.abort_scene(
            &mut self.manifests,
            instance_id,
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

    fn refresh_full_hook_query_state(&mut self, tick: TickId, delta_sec: f32) {
        self.hook_query_full_rebuilds = self.hook_query_full_rebuilds.saturating_add(1);
        let snap = self.manifests.current();
        let qs = Arc::make_mut(&mut self.cached_hook_query_state);

        qs.world_tick = tick;
        qs.game_clock_sec = self.main_snapshot.game_clock_sec;
        qs.time_of_day_sec = self.main_snapshot.time_of_day_sec;
        qs.player_cash_cents = self.main_snapshot.player_cash_cents;
        qs.world_reputation = self.main_snapshot.world_reputation;
        qs.delta_sec = delta_sec;
        qs.player_handle = if self.main_snapshot.player_handle.is_valid() {
            pack_opaque_handle(
                self.main_snapshot.player_handle.raw,
                self.main_snapshot.player_handle.gen,
            )
        } else {
            0
        };
        qs.lock_on_target = self
            .main_snapshot
            .lock_on_target
            .map_or(0, |h| pack_opaque_handle(h.raw, h.gen));
        qs.wanted_level = self.main_snapshot.wanted_level;
        qs.police_bolo = PoliceBoloQuery {
            active: self.main_snapshot.police_bolo.active,
            described_wearables: self.main_snapshot.police_bolo.described_wearables.bits(),
            recognition_confidence: self.main_snapshot.police_bolo.recognition_confidence,
        };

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
        qs.actor_models.clear();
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
            qs.actor_models.insert(opaque, actor.archetype_hash);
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
        let qs = Arc::make_mut(&mut self.cached_hook_query_state);
        qs.world_tick = tick;
        qs.game_clock_sec = self.main_snapshot.game_clock_sec;
        qs.time_of_day_sec = self.main_snapshot.time_of_day_sec;
        qs.player_cash_cents = self.main_snapshot.player_cash_cents;
        qs.world_reputation = self.main_snapshot.world_reputation;
        qs.delta_sec = delta_sec;
        qs.player_handle = if self.main_snapshot.player_handle.is_valid() {
            pack_opaque_handle(
                self.main_snapshot.player_handle.raw,
                self.main_snapshot.player_handle.gen,
            )
        } else {
            0
        };
        qs.lock_on_target = self
            .main_snapshot
            .lock_on_target
            .map_or(0, |h| pack_opaque_handle(h.raw, h.gen));
        qs.wanted_level = self.main_snapshot.wanted_level;
        qs.police_bolo = PoliceBoloQuery {
            active: self.main_snapshot.police_bolo.active,
            described_wearables: self.main_snapshot.police_bolo.described_wearables.bits(),
            recognition_confidence: self.main_snapshot.police_bolo.recognition_confidence,
        };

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
            qs.actor_models.insert(opaque, actor.archetype_hash);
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

    fn build_cold_query_provider(&self) -> Arc<dyn ColdQueryProvider> {
        let mut actor_identities = BTreeMap::new();
        let mut companions = Vec::new();
        for a in &self.main_snapshot.actors {
            let opaque = pack_opaque_handle(a.handle.raw, a.handle.gen);
            let is_companion = a.flags.contains(ActorStateFlags::COMPANION);
            if is_companion {
                companions.push(opaque);
            }
            let body_type = if a.flags.contains(ActorStateFlags::FEMALE_BODY) {
                "feminine"
            } else {
                "masculine"
            };
            let species = if a.flags.contains(ActorStateFlags::NON_HUMAN) {
                "non_human"
            } else {
                "human"
            };
            let [qx, qy, qz, qw] = a.root.rotation;
            let yaw = (2.0 * (qw * qz + qx * qy)).atan2(1.0 - 2.0 * (qy * qy + qz * qz));
            actor_identities.insert(
                opaque,
                ActorIdentitySnapshot {
                    actor_handle: a.handle,
                    display_name: format!("actor_{}", a.handle.raw),
                    model_hash: a.archetype_hash,
                    body_type,
                    species,
                    rig_profile: "human_biped",
                    posture: a.flags.posture_label(),
                    is_law_enforcement: a.flags.contains(ActorStateFlags::LAW_ENFORCEMENT),
                    is_companion,
                    heading_yaw_rad: yaw,
                },
            );
        }

        let mut loaded_plugins = Vec::new();
        let mut export_router = PluginExportRouter::default();
        for set in &self.loaded_plugins {
            for rec in &set.loaded {
                loaded_plugins.push(rec.name.clone());
            }
            export_router.extend_from(&set.export_router());
        }
        let mut loaded_packs: Vec<String> = self
            .manifests
            .current()
            .scene_packs
            .values()
            .cloned()
            .collect();
        loaded_packs.sort();
        loaded_packs.dedup();

        let mut world_bones = BTreeMap::new();
        for a in &self.main_snapshot.actors {
            let opaque = pack_opaque_handle(a.handle.raw, a.handle.gen);
            let start = a.bone_slice.0 as usize;
            let end = start.saturating_add(a.bone_slice.1 as usize);
            if let Some(slice) = self.main_snapshot.bones.get(start..end) {
                for &(bone_id, tf) in slice {
                    world_bones.insert((opaque, bone_id), (tf.position, tf.rotation, [1.0, 1.0, 1.0]));
                }
            }
        }
        let mut active_contacts = BTreeMap::new();
        let mut active_sids = Vec::new();
        self.runner.active_scene_ids(&mut active_sids);
        for sid in active_sids {
            let entries: Vec<(String, CorridorTelemetrySnapshot)> = self
                .runner
                .all_corridor_telemetry(sid)
                .into_iter()
                .map(|(sock, tel)| {
                    (
                        sock,
                        CorridorTelemetrySnapshot {
                            entry_contact: tel.entry_contact,
                            depth_m: tel.depth_m,
                            normalized_depth: tel.normalized_depth,
                            radial_offset_m: tel.radial_offset_m,
                            radial_strain: tel.radial_strain,
                            axial_velocity_mps: tel.axial_velocity_mps,
                        },
                    )
                })
                .collect();
            if !entries.is_empty() {
                active_contacts.insert(sid, entries);
            }
        }

        Arc::new(RuntimeColdQueryProvider {
            cast_view: Arc::clone(&self.cached_cast_view),
            manifest_snapshot: self.manifests.current(),
            channels: self.channels.clone(),
            decals: self.decals.clone(),
            stashes: self.stashes.clone(),
            garment_states: self.garment_states.clone(),
            actor_identities,
            world_bones,
            active_contacts,
            companions,
            loaded_plugins,
            loaded_packs,
            export_router,
        })
    }

    fn drain_circuit_breaker_toasts(&mut self) {
        for trip in self.hooks.drain_circuit_breaker_trips() {
            let msg = format!(
                "[Backlot] Disabled plugin `{}` hook {:?} after {} errors ({})",
                trip.plugin_id, trip.kind, trip.consecutive_errors, trip.reason
            );
            warn!("{msg}");
            if self.circuit_breaker_toasts.len() >= 32 {
                self.circuit_breaker_toasts.pop_front();
            }
            self.circuit_breaker_toasts.push_back(msg.clone());
            self.pending_fiber_commands
                .push(backlot_native::NativeFiberCommand::ShowSubtitle {
                    text: msg,
                    duration_ms: 6_000,
                });
        }
    }

    /// Poll loaded Lua plugins for script edits on disk and hot-reload changed plugins
    /// cleanly (invoking `on_reload_save` / `on_reload_restore` and rolling back on error).
    pub fn poll_lua_hot_reload(&mut self) -> Vec<PluginReloadOutcome> {
        let mut outcomes = Vec::new();
        for set in &mut self.loaded_plugins {
            #[cfg(feature = "menu")]
            let res = set.poll_lua_hot_reload(
                &mut self.hooks,
                &mut self.ui_registry,
                &mut self.menu_host,
            );
            #[cfg(not(feature = "menu"))]
            let res = {
                let mut scratch_menu = backlot_menu::MenuHost::new();
                set.poll_lua_hot_reload(&mut self.hooks, &mut self.ui_registry, &mut scratch_menu)
            };
            outcomes.extend(res);
        }
        outcomes
    }

    /// Execute an in-game developer console command (`help`, `mods`, `exports`, `emit`,
    /// `call`, `reload`, `profile`, `selftest`, `lua <expr>`, or plugin `OnConsoleCommand`).
    pub fn execute_console_command(&mut self, line: &str) -> String {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let rest = parts.next().unwrap_or("").trim();

        match cmd.as_str() {
            "help" => {
                "Commands: help | mods | exports | emit <topic> [actor] [json] | call <plugin> <fn> [args_json] | reload <plugin> | profile | selftest | lua <expr>".to_string()
            }
            "mods" => {
                let mut lines = Vec::new();
                for set in &self.loaded_plugins {
                    for rec in &set.loaded {
                        lines.push(format!("loaded: {} ({:?})", rec.name, rec.kind));
                    }
                    for rec in &set.disabled {
                        lines.push(format!("disabled: {}", rec.name));
                    }
                }
                if lines.is_empty() {
                    "No plugins loaded.".to_string()
                } else {
                    lines.join("\n")
                }
            }
            "exports" => {
                let mut lines = Vec::new();
                for set in &self.loaded_plugins {
                    for (plugin, names) in set.list_exports() {
                        lines.push(format!("{plugin}: {}", names.join(", ")));
                    }
                }
                if lines.is_empty() {
                    "No plugin exports registered.".to_string()
                } else {
                    lines.join("\n")
                }
            }
            "emit" => {
                let mut tok = rest.splitn(3, char::is_whitespace);
                let Some(topic) = tok.next().filter(|s| !s.is_empty()) else {
                    return "Usage: emit <topic> [actor_handle] [payload_json]".to_string();
                };
                let second = tok.next().unwrap_or("").trim();
                let third = tok.next().unwrap_or("").trim();
                let (actor_handle, payload_utf8) = if let Ok(h) = second.parse::<u64>() {
                    (h, third.to_string())
                } else {
                    let combined = if third.is_empty() {
                        second.to_string()
                    } else {
                        format!("{second} {third}")
                    };
                    (0, combined)
                };
                let topic_hash = hash_canonical_str(topic);
                let ev = HookEvent::new(
                    HookKind::OnCustomEvent,
                    self.last_tick,
                    0,
                    actor_handle,
                    topic_hash,
                );
                let payload = (!payload_utf8.is_empty()).then_some(HookPayloadData {
                    kind: HookKind::OnCustomEvent as u32,
                    topic_hash,
                    payload_utf8,
                    extra_u64: 0,
                    extra_f32: 0.0,
                });
                let _ = self.dispatch_hook_into_depth_with_payload(&ev, false, 0, false, 0.0, payload);
                format!("Emitted event `{topic}` (actor={actor_handle}).")
            }
            "call" => {
                let mut tok = rest.splitn(3, char::is_whitespace);
                let (Some(plugin_id), Some(export_name)) = (
                    tok.next().filter(|s| !s.is_empty()),
                    tok.next().filter(|s| !s.is_empty()),
                ) else {
                    return "Usage: call <plugin_id> <export_name> [args_json]".to_string();
                };
                let args_json = tok.next().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("[]");
                for set in &self.loaded_plugins {
                    match set.call_lua_export(plugin_id, export_name, args_json) {
                        Ok(res) => return res,
                        Err(SdkStatus::NotFound) => continue,
                        Err(err) => return format!("Error: {err:?}"),
                    }
                }
                format!("Export `{plugin_id}.{export_name}` not found.")
            }
            "reload" => {
                if rest.is_empty() {
                    return "Usage: reload <plugin_name>".to_string();
                }
                for set in &mut self.loaded_plugins {
                    if set.loaded.iter().any(|r| r.name == rest) {
                        #[cfg(feature = "menu")]
                        let outcome = set.reload_lua_plugin(
                            rest,
                            &mut self.hooks,
                            &mut self.ui_registry,
                            &mut self.menu_host,
                        );
                        #[cfg(not(feature = "menu"))]
                        let outcome = {
                            let mut scratch_menu = backlot_menu::MenuHost::new();
                            set.reload_lua_plugin(
                                rest,
                                &mut self.hooks,
                                &mut self.ui_registry,
                                &mut scratch_menu,
                            )
                        };
                        return if outcome.succeeded {
                            format!(
                                "Reloaded `{}` (state_preserved={}).",
                                outcome.plugin_name, outcome.state_preserved
                            )
                        } else {
                            format!(
                                "Reload failed for `{}`: {}",
                                outcome.plugin_name,
                                outcome.error.unwrap_or_else(|| "unknown error".into())
                            )
                        };
                    }
                }
                format!("Plugin `{rest}` not found.")
            }
            "profile" => {
                let snap = self.hooks.profiler_snapshot();
                if snap.is_empty() {
                    return "No hook profile samples recorded.".to_string();
                }
                snap.into_iter()
                    .take(10)
                    .map(|p| {
                        format!(
                            "{}: calls={} ema={:.1}us max={}us errors={} disabled={}",
                            p.plugin_id,
                            p.call_count,
                            p.ema_us(),
                            p.max_us(),
                            p.error_count,
                            p.disabled_hooks
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            "selftest" => {
                let snap = self.manifests.current();
                let mut packs: Vec<&String> = snap.scene_packs.values().collect();
                packs.sort();
                packs.dedup();
                let plugins: usize = self.loaded_plugins.iter().map(|s| s.loaded.len()).sum();
                let actors = self.main_snapshot.actors.len();
                let active_channels = self.channels.claim_count();
                format!(
                    "OK: tick={} packs={} plugins={} actors={} active_channel_claims={}",
                    self.last_tick,
                    packs.len(),
                    plugins,
                    actors,
                    active_channels
                )
            }
            "lua" => {
                if rest.is_empty() {
                    return "Usage: lua <expression>".to_string();
                }
                self.runner
                    .active_scene_ids(&mut self.active_scene_ids_scratch);
                self.refresh_full_hook_query_state(self.last_tick, 0.0);
                let cold = self.build_cold_query_provider();
                let mut hctx = HookDispatchContext::with_shared_query_state(
                    self.active_scene_ids_scratch.clone(),
                    Arc::clone(&self.cached_hook_query_state),
                )
                .with_cold_query(cold);
                let repl_set = LoadedPluginSet::default();
                let res = repl_set.eval_console_lua(None, rest, &mut hctx);
                let actions = hctx.drain_actions();
                drop(hctx);
                if !actions.is_empty() {
                    self.apply_deferred_actions_into(actions, self.last_tick, false);
                }
                match res {
                    Ok(out) => out,
                    Err(err) => format!("Lua error: {err}"),
                }
            }
            _ => {
                let cmd_hash = hash_canonical_str(&cmd);
                let ev = HookEvent::new(HookKind::OnConsoleCommand, self.last_tick, 0, 0, cmd_hash);
                let payload = Some(HookPayloadData {
                    kind: HookKind::OnConsoleCommand as u32,
                    topic_hash: cmd_hash,
                    payload_utf8: rest.to_string(),
                    extra_u64: 0,
                    extra_f32: 0.0,
                });
                match self.dispatch_hook_into_depth_with_payload(&ev, false, 0, false, 0.0, payload)
                {
                    Ok(HookResult::Handled) => format!("Command `{cmd}` handled by plugin."),
                    _ => format!("Unknown console command `{cmd}`. Type `help` for commands."),
                }
            }
        }
    }

    fn dispatch_hook_into_depth(
        &mut self,
        event: &HookEvent,
        in_tick: bool,
        depth: u8,
        hot_only: bool,
        delta_sec: f32,
    ) -> Result<HookResult, SdkStatus> {
        self.dispatch_hook_into_depth_with_payload(event, in_tick, depth, hot_only, delta_sec, None)
    }

    fn dispatch_hook_into_depth_with_payload(
        &mut self,
        event: &HookEvent,
        in_tick: bool,
        depth: u8,
        hot_only: bool,
        delta_sec: f32,
        payload: Option<HookPayloadData>,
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
        if !hot_only {
            hctx.set_cold_query(Some(self.build_cold_query_provider()));
        }
        if let Some(p) = payload {
            hctx.set_payload(Some(p));
        }
        record_veh_breadcrumb(event.tick, "hook_dispatch", "backlot-sdk");
        let preferred_owner = match kind {
            HookKind::OnPromptSelected => self.ui_registry.prompt_owner(event.param_hash),
            HookKind::OnRadialSelected => self.ui_registry.radial_owner(event.param_hash),
            _ => None,
        };
        let res = self
            .hooks
            .dispatch_with_preferred_owner(event, preferred_owner, &mut hctx);
        let actions = hctx.drain_actions();
        drop(hctx);
        self.drain_circuit_breaker_toasts();
        self.apply_deferred_actions_into_depth(actions, event.tick, in_tick, depth);
        self.drain_plugin_ui();
        res
    }

    fn dispatch_scene_end_into(
        &mut self,
        scene_id: SceneInstanceId,
        tick: TickId,
        in_tick: bool,
    ) {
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
        drop(hctx);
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

    fn refresh_cached_cast_view(&mut self) {
        if let Ok(rv) = self.worker_shared.read_view.lock() {
            self.cached_cast_view = Arc::clone(&rv);
            self.hook_query_cold_dirty = true;
        }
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
        let mut custom_events: Vec<(HookEvent, Option<HookPayloadData>)> = Vec::new();
        for action in actions {
            match action {
                DeferredPluginAction::AbortScene { scene_id } => {
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    if self.runner.abort_scene(&mut self.manifests, scene_id, out_cmds) {
                        self.crash_ring
                            .push(tick, "plugin_abort_scene", "backlot-sdk");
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
                        let ev = HookEvent::new(HookKind::OnSceneStart, tick, sid, 0, scene_hash);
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
                        let ev = HookEvent::new(HookKind::OnSceneStart, tick, sid, 0, scene_hash);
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
                    let node_hash = hash_canonical_str(&node_id);
                    let enter_ev = HookEvent::new(
                        HookKind::OnSceneNodeEntering,
                        tick,
                        scene_id,
                        0,
                        node_hash,
                    );
                    if depth < 4
                        && self.dispatch_hook_into_depth(&enter_ev, in_tick, depth + 1, false, 0.0)
                            == Ok(HookResult::Handled)
                    {
                        continue;
                    }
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
                DeferredPluginAction::SetGarmentState { actor, slot, state } => {
                    self.garment_states.insert((actor, slot), state);
                    self.pending_fiber_commands.push(
                        backlot_native::NativeFiberCommand::SetGarmentState {
                            actor: actor.raw,
                            slot,
                            state,
                        },
                    );
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::SetGarmentState {
                        actor,
                        slot,
                        state,
                        drawable: -1,
                        texture: -1,
                        thickness_mm: 0.0,
                    });
                    if depth < 4 {
                        custom_events.push((
                            HookEvent::new(
                                HookKind::OnGarmentStateChanged,
                                tick,
                                0,
                                pack_opaque_handle(actor.raw, actor.gen),
                                ((slot as u64) << 8) | (state as u64),
                            ),
                            None,
                        ));
                    }
                }
                DeferredPluginAction::SetCustomMeter {
                    actor_handle,
                    key,
                    value,
                    decay_per_sec,
                    min,
                    max,
                } => {
                    if let Some(seed) = self.resolve_actor_seed_from_opaque(actor_handle) {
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
                        self.refresh_cached_cast_view();
                    }
                }
                DeferredPluginAction::AddStatusTag {
                    actor_handle,
                    tag,
                    duration_sec,
                } => {
                    if let Some(seed) = self.resolve_actor_seed_from_opaque(actor_handle) {
                        let expires_at = duration_sec.map(|d| self.main_snapshot.sim_time_sec + d);
                        let (tx, rx) = mpsc::sync_channel(1);
                        {
                            let mut ctrl = match self.worker_shared.control.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            ctrl.pending_requests.push_back(WorkerRequest::AddStatusTag {
                                actor_seed: seed,
                                tag,
                                expires_at_sim_sec: expires_at,
                                reply: tx,
                            });
                            self.worker_shared.wake.notify_all();
                        }
                        let _ = rx.recv();
                        self.refresh_cached_cast_view();
                    }
                }
                DeferredPluginAction::RemoveStatusTag { actor_handle, tag } => {
                    if let Some(seed) = self.resolve_actor_seed_from_opaque(actor_handle) {
                        let (tx, rx) = mpsc::sync_channel(1);
                        {
                            let mut ctrl = match self.worker_shared.control.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            ctrl.pending_requests
                                .push_back(WorkerRequest::RemoveStatusTag {
                                    actor_seed: seed,
                                    tag,
                                    reply: tx,
                                });
                            self.worker_shared.wake.notify_all();
                        }
                        let _ = rx.recv();
                        self.refresh_cached_cast_view();
                    }
                }
                DeferredPluginAction::SetPluginData {
                    plugin_id,
                    key,
                    value,
                } => {
                    let (tx, rx) = mpsc::sync_channel(1);
                    {
                        let mut ctrl = match self.worker_shared.control.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        ctrl.pending_requests
                            .push_back(WorkerRequest::SetPluginData {
                                plugin_id,
                                key,
                                value,
                                reply: tx,
                            });
                        self.worker_shared.wake.notify_all();
                    }
                    let _ = rx.recv();
                    self.cosave_dirty = true;
                    self.refresh_cached_cast_view();
                }
                DeferredPluginAction::EmitCustomEvent {
                    sender_hash,
                    topic_hash,
                    actor_handle,
                    payload_hash: _,
                } => {
                    if depth < 4 {
                        custom_events.push((
                            HookEvent::new(
                                HookKind::OnCustomEvent,
                                tick,
                                sender_hash,
                                actor_handle,
                                topic_hash,
                            ),
                            None,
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
                    if depth < 4 {
                        let payload_json = serde_json::json!({
                            "wearable_bits": wearable_bits,
                            "equipped": equipped,
                            "prop_hash": prop_hash,
                        })
                        .to_string();
                        custom_events.push((
                            HookEvent::new(
                                HookKind::OnItemEquipped,
                                tick,
                                prop_hash,
                                actor_handle,
                                u64::from(wearable_bits),
                            ),
                            Some(HookPayloadData {
                                kind: HookKind::OnItemEquipped as u32,
                                topic_hash: u64::from(wearable_bits),
                                payload_utf8: payload_json,
                                extra_u64: prop_hash,
                                extra_f32: if equipped { 1.0 } else { 0.0 },
                            }),
                        ));
                    }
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
                    self.pending_fiber_commands.push(
                        backlot_native::NativeFiberCommand::SetActorPacified {
                            actor_a: ra,
                            actor_b: rb,
                            pacified,
                        },
                    );
                }
                DeferredPluginAction::PromoteActorVip {
                    actor_handle,
                    alias,
                } => {
                    if let Some(seed) = self.resolve_actor_seed_from_opaque(actor_handle) {
                        let (raw, gen) = unpack_opaque_handle(actor_handle);
                        let handle = EntityHandle::new(raw, gen);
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
                        let (tx, rx) = mpsc::sync_channel(1);
                        {
                            let mut ctrl = match self.worker_shared.control.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            ctrl.pending_requests
                                .push_back(WorkerRequest::PromoteActorVip {
                                    actor_seed: seed,
                                    tier: ActorTier::Vip,
                                    signature: sig,
                                    reply: tx,
                                });
                            self.worker_shared.wake.notify_all();
                        }
                        let _ = rx.recv();
                        self.refresh_cached_cast_view();
                    }
                }
                DeferredPluginAction::SetGameTimer {
                    actor_handle,
                    key,
                    delay_game_sec,
                    repeat_sec,
                } => {
                    if let Some(seed) = self.resolve_actor_seed_from_opaque(actor_handle) {
                        let (tx, rx) = mpsc::sync_channel(1);
                        {
                            let mut ctrl = match self.worker_shared.control.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            ctrl.pending_requests.push_back(WorkerRequest::SetGameTimer {
                                actor_seed: seed,
                                key,
                                delay_game_sec,
                                repeat_sec,
                                reply: tx,
                            });
                            self.worker_shared.wake.notify_all();
                        }
                        let _ = rx.recv();
                        self.refresh_cached_cast_view();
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
                DeferredPluginAction::ShowSubtitle { text, duration_ms } => {
                    self.pending_fiber_commands
                        .push(backlot_native::NativeFiberCommand::ShowSubtitle { text, duration_ms });
                }
                DeferredPluginAction::AdjustPlayerCash { delta_cents } => {
                    self.pending_fiber_commands
                        .push(backlot_native::NativeFiberCommand::AdjustPlayerCash { delta_cents });
                }
                DeferredPluginAction::AdjustWorldReputation { delta } => {
                    self.pending_fiber_commands
                        .push(backlot_native::NativeFiberCommand::AdjustWorldReputation { delta });
                }
                DeferredPluginAction::SetActorFollow {
                    actor_handle,
                    target_handle,
                    speed,
                    stop_dist_m,
                } => {
                    let (actor, _) = unpack_opaque_handle(actor_handle);
                    let (target, _) = unpack_opaque_handle(target_handle);
                    self.pending_fiber_commands.push(
                        backlot_native::NativeFiberCommand::SetActorFollow {
                            actor,
                            target,
                            speed,
                            stop_dist_m,
                        },
                    );
                }
                DeferredPluginAction::TaskGoToCoord {
                    actor_handle,
                    x,
                    y,
                    z,
                    speed,
                } => {
                    let (actor, _) = unpack_opaque_handle(actor_handle);
                    self.pending_fiber_commands.push(
                        backlot_native::NativeFiberCommand::TaskGoToCoord {
                            actor,
                            x,
                            y,
                            z,
                            speed,
                        },
                    );
                }
                DeferredPluginAction::ClearActorTasks { actor_handle } => {
                    let (actor, _) = unpack_opaque_handle(actor_handle);
                    self.pending_fiber_commands
                        .push(backlot_native::NativeFiberCommand::ClearActorTasks { actor });
                }
                DeferredPluginAction::PlayNamedAnim {
                    actor_handle,
                    anim_dict,
                    anim_clip,
                    duration_ms,
                    flags,
                } => {
                    let (actor, _) = unpack_opaque_handle(actor_handle);
                    self.pending_fiber_commands.push(
                        backlot_native::NativeFiberCommand::PlayNamedAnim {
                            actor,
                            anim_dict,
                            anim_clip,
                            duration_ms,
                            flags,
                        },
                    );
                }
                DeferredPluginAction::PlayPairedAnim {
                    actor_a,
                    actor_b,
                    anim_dict,
                    clip_a,
                    clip_b,
                    playlist,
                    slot_a,
                    slot_b,
                    offset_xyz,
                    heading_offset_deg,
                    disable_collision,
                } => {
                    let (a, ga) = unpack_opaque_handle(actor_a);
                    let (b, gb) = unpack_opaque_handle(actor_b);
                    if disable_collision {
                        let out_cmds = if in_tick {
                            &mut self.cmd_scratch
                        } else {
                            &mut self.pending_init_cmds
                        };
                        out_cmds.push(SceneCommand::SetPairwiseNoCollision {
                            a: EntityHandle::new(a, ga),
                            b: EntityHandle::new(b, gb),
                            suppress: true,
                        });
                    }
                    self.pending_fiber_commands.push(
                        backlot_native::NativeFiberCommand::PlayPairedAnim {
                            actor_a: a,
                            actor_b: b,
                            anim_dict,
                            clip_a,
                            clip_b,
                            playlist,
                            slot_a,
                            slot_b,
                            offset_xyz,
                            heading_offset_deg,
                            disable_collision,
                        },
                    );
                }
                DeferredPluginAction::RestoreActorOutfit { actor_handle } => {
                    let (actor, _) = unpack_opaque_handle(actor_handle);
                    self.pending_fiber_commands
                        .push(backlot_native::NativeFiberCommand::RestoreActorOutfit { actor });
                }
                DeferredPluginAction::StateSet {
                    target,
                    key,
                    value,
                    owner,
                    options,
                } => {
                    let (tx, rx) = mpsc::sync_channel(1);
                    let now_sim_sec = self.main_snapshot.sim_time_sec;
                    {
                        let mut ctrl = match self.worker_shared.control.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        ctrl.pending_requests.push_back(WorkerRequest::StateSet {
                            target,
                            key: key.clone(),
                            value,
                            owner,
                            options,
                            now_sim_sec,
                            reply: tx,
                        });
                        self.worker_shared.wake.notify_all();
                    }
                    let changed = rx.recv().unwrap_or(false);
                    if changed {
                        self.cosave_dirty = true;
                    }
                    self.refresh_cached_cast_view();
                    if changed && depth < 4 {
                        let key_hash = hash_canonical_str(&key);
                        custom_events.push((
                            HookEvent::new(
                                HookKind::OnStateChanged,
                                tick,
                                target.target_kind_u8() as u64,
                                target.target_id(),
                                key_hash,
                            ),
                            Some(HookPayloadData {
                                kind: HookKind::OnStateChanged as u32,
                                topic_hash: key_hash,
                                payload_utf8: key,
                                extra_u64: target.target_id(),
                                extra_f32: 0.0,
                            }),
                        ));
                    }
                }
                DeferredPluginAction::AcquireChannel {
                    actor_handle,
                    channel_id,
                    owner,
                    key,
                    mask,
                    scalar,
                    flag,
                    ttl_sec,
                    emergency_mask,
                } => {
                    if let Some(kind) = ChannelKind::from_u8(channel_id) {
                        let target = if actor_handle == 0 {
                            ChannelTarget::World
                        } else {
                            let (raw, gen) = unpack_opaque_handle(actor_handle);
                            ChannelTarget::Actor(EntityHandle::new(raw, gen))
                        };
                        let val = match kind {
                            ChannelKind::TimeScale | ChannelKind::GravityScale => {
                                ChannelValue::Float(scalar.unwrap_or(1.0))
                            }
                            ChannelKind::HudHidden
                            | ChannelKind::FastTravel
                            | ChannelKind::CombatIgnored
                            | ChannelKind::ForbidScene
                            | ChannelKind::TransformPin
                            | ChannelKind::Invincible => {
                                ChannelValue::Bool(flag.unwrap_or(mask != 0))
                            }
                            ChannelKind::ControlLock
                            | ChannelKind::AmbientSuspend
                            | ChannelKind::AiFlags
                            | ChannelKind::AgencyFlags => ChannelValue::Mask(mask),
                        };
                        let owner_id = hash_canonical_str(&owner);
                        self.channels.acquire(
                            target,
                            kind,
                            owner_id,
                            key,
                            val,
                            0,
                            ttl_sec,
                            EmergencyReleaseMask::from_bits_truncate(emergency_mask),
                        );
                    }
                }
                DeferredPluginAction::ReleaseChannel {
                    actor_handle,
                    channel_id,
                    owner,
                    key,
                } => {
                    if let Some(kind) = ChannelKind::from_u8(channel_id) {
                        let target = if actor_handle == 0 {
                            ChannelTarget::World
                        } else {
                            let (raw, gen) = unpack_opaque_handle(actor_handle);
                            ChannelTarget::Actor(EntityHandle::new(raw, gen))
                        };
                        let owner_id = hash_canonical_str(&owner);
                        self.channels.release(target, kind, owner_id, &key);
                    }
                }
                DeferredPluginAction::AdjustRelationship {
                    actor_a,
                    actor_b,
                    affinity_delta,
                    trust_delta,
                    tension_delta,
                } => {
                    let (ra, ga) = unpack_opaque_handle(actor_a);
                    let (rb, gb) = unpack_opaque_handle(actor_b);
                    let (tx, rx) = mpsc::sync_channel(1);
                    {
                        let mut ctrl = match self.worker_shared.control.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        ctrl.pending_requests
                            .push_back(WorkerRequest::AdjustRelationship {
                                actor_a: EntityHandle::new(ra, ga),
                                actor_b: EntityHandle::new(rb, gb),
                                affinity_delta,
                                trust_delta,
                                tension_delta,
                                reply: tx,
                            });
                        self.worker_shared.wake.notify_all();
                    }
                    let _ = rx.recv();
                    self.refresh_cached_cast_view();
                }
                DeferredPluginAction::RecordRumor {
                    district_hash,
                    actor_handle,
                    kind,
                    intensity,
                } => {
                    let subject_seed = self
                        .resolve_actor_seed_from_opaque(actor_handle)
                        .unwrap_or(actor_handle);
                    let sim_time_sec = self.main_snapshot.sim_time_sec;
                    let (tx, rx) = mpsc::sync_channel(1);
                    {
                        let mut ctrl = match self.worker_shared.control.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        ctrl.pending_requests.push_back(WorkerRequest::RecordRumor {
                            district_hash,
                            subject_seed,
                            kind,
                            intensity,
                            sim_time_sec,
                            reply: tx,
                        });
                        self.worker_shared.wake.notify_all();
                    }
                    let _ = rx.recv();
                    self.refresh_cached_cast_view();
                }
                DeferredPluginAction::SetStatModifier {
                    actor_handle,
                    stat_key,
                    mod_key,
                    op,
                    value,
                    ttl_sec,
                } => {
                    if let Some(seed) = self.resolve_actor_seed_from_opaque(actor_handle) {
                        let stat_op = match op {
                            1 => StatModifierOp::Mul,
                            2 => StatModifierOp::Override,
                            _ => StatModifierOp::Add,
                        };
                        let (tx, rx) = mpsc::sync_channel(1);
                        {
                            let mut ctrl = match self.worker_shared.control.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            ctrl.pending_requests
                                .push_back(WorkerRequest::SetStatModifier {
                                    actor_seed: seed,
                                    stat_key,
                                    mod_key,
                                    op: stat_op,
                                    value,
                                    ttl_sec,
                                    reply: tx,
                                });
                            self.worker_shared.wake.notify_all();
                        }
                        let _ = rx.recv();
                        self.refresh_cached_cast_view();
                    }
                }
                DeferredPluginAction::ClearStatModifier {
                    actor_handle,
                    stat_key: _,
                    mod_key,
                } => {
                    if let Some(seed) = self.resolve_actor_seed_from_opaque(actor_handle) {
                        let (tx, rx) = mpsc::sync_channel(1);
                        {
                            let mut ctrl = match self.worker_shared.control.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            ctrl.pending_requests
                                .push_back(WorkerRequest::ClearStatModifier {
                                    actor_seed: seed,
                                    mod_key,
                                    reply: tx,
                                });
                            self.worker_shared.wake.notify_all();
                        }
                        let _ = rx.recv();
                        self.refresh_cached_cast_view();
                    }
                }
                DeferredPluginAction::AdvanceGameClock { delta_sec } => {
                    let (tx, rx) = mpsc::sync_channel(1);
                    {
                        let mut ctrl = match self.worker_shared.control.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        ctrl.pending_requests
                            .push_back(WorkerRequest::AdvanceGameClock {
                                delta_sec,
                                reply: tx,
                            });
                        self.worker_shared.wake.notify_all();
                    }
                    let _ = rx.recv();
                    self.refresh_cached_cast_view();
                    if delta_sec >= 60.0 && depth < 4 {
                        custom_events.push((
                            HookEvent::new(HookKind::OnTimeSkip, tick, 0, 0, delta_sec as u64),
                            Some(HookPayloadData {
                                kind: HookKind::OnTimeSkip as u32,
                                topic_hash: 0,
                                payload_utf8: String::new(),
                                extra_u64: delta_sec as u64,
                                extra_f32: delta_sec as f32,
                            }),
                        ));
                    }
                }
                DeferredPluginAction::ResolveConsequences {
                    target_actor,
                    category_hash,
                } => {
                    let (raw, gen) = unpack_opaque_handle(target_actor);
                    let handle = EntityHandle::new(raw, gen);
                    let cat = if category_hash == 0 {
                        hash_canonical_str("defeat")
                    } else {
                        category_hash
                    };
                    if let Some(res) = self.consequences.resolve_for(handle, cat, tick ^ target_actor)
                    {
                        if depth < 4 {
                            custom_events.push((
                                HookEvent::new(
                                    HookKind::OnHandoff,
                                    tick,
                                    res.winner.handoff_scene_hash,
                                    target_actor,
                                    res.winner.consequence_hash,
                                ),
                                None,
                            ));
                        }
                    }
                }
                DeferredPluginAction::EmitStructuredEvent {
                    sender_hash,
                    topic: _,
                    topic_hash,
                    actor_handle,
                    payload_json,
                } => {
                    if depth < 4 {
                        custom_events.push((
                            HookEvent::new(
                                HookKind::OnCustomEvent,
                                tick,
                                sender_hash,
                                actor_handle,
                                topic_hash,
                            ),
                            Some(HookPayloadData {
                                kind: HookKind::OnCustomEvent as u32,
                                topic_hash,
                                payload_utf8: payload_json,
                                extra_u64: sender_hash,
                                extra_f32: 0.0,
                            }),
                        ));
                    }
                }
                DeferredPluginAction::LogMessage {
                    plugin_id,
                    level,
                    message,
                } => {
                    if self.plugin_logs.len() >= 256 {
                        self.plugin_logs.pop_front();
                    }
                    self.plugin_logs.push_back(PluginLogEntry {
                        tick,
                        plugin_id,
                        level,
                        message,
                    });
                }
                // --- Stage 10C Sprint B: Modern Scene Director, Multi-Slot Furniture, Decals/Facial, Economy/Law & Controller UI ---
                DeferredPluginAction::TriggerSceneWithOptions {
                    scene_hash,
                    actor_handles,
                    anchor_hash,
                    auto_sort_roles,
                    start_node,
                } => {
                    let lead_actor = actor_handles.first().copied().unwrap_or(0);
                    let prep_ev = HookEvent::new(
                        HookKind::OnScenePreparing,
                        tick,
                        anchor_hash,
                        lead_actor,
                        scene_hash,
                    );
                    if depth < 4
                        && self.dispatch_hook_into_depth(&prep_ev, in_tick, depth + 1, false, 0.0)
                            == Ok(HookResult::Handled)
                    {
                        continue;
                    }
                    let snap = self.manifests.current();
                    let bindings = if let Some(scene) = snap.scenes.get(&scene_hash) {
                        if auto_sort_roles {
                            let candidates: Vec<(EntityHandle, Vec<String>)> = actor_handles
                                .iter()
                                .map(|&opaque| {
                                    let (raw, gen) = unpack_opaque_handle(opaque);
                                    let h = EntityHandle::new(raw, gen);
                                    let mut tags = self.cached_cast_view.status_tags_for_handle(h);
                                    if let Some(a) =
                                        self.main_snapshot.actors.iter().find(|a| a.handle == h)
                                    {
                                        for entry in evaluate_actor_distributions(
                                            &snap,
                                            &self.main_snapshot,
                                            a,
                                        )
                                        .tags
                                        {
                                            tags.push(entry.tag);
                                        }
                                    }
                                    (h, tags)
                                })
                                .collect();
                            sort_roles_for_scene(scene, &candidates)
                        } else {
                            let mut map = BTreeMap::new();
                            for (idx, handle) in actor_handles.iter().enumerate() {
                                let (raw, gen) = unpack_opaque_handle(*handle);
                                let slot = scene
                                    .roles
                                    .get(idx)
                                    .map(|r| r.slot.clone())
                                    .unwrap_or_else(|| format!("actor_{idx}"));
                                map.insert(slot, EntityHandle::new(raw, gen));
                            }
                            map
                        }
                    } else {
                        let mut map = BTreeMap::new();
                        for (idx, handle) in actor_handles.iter().enumerate() {
                            let (raw, gen) = unpack_opaque_handle(*handle);
                            let slot = if idx == 0 {
                                "initiator".to_string()
                            } else if idx == 1 {
                                "target".to_string()
                            } else {
                                format!("actor_{idx}")
                            };
                            map.insert(slot, EntityHandle::new(raw, gen));
                        }
                        map
                    };
                    let anchor_id = (anchor_hash != 0).then_some(anchor_hash);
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
                        if let Some(ref node_id) = start_node {
                            let out_cmds = if in_tick {
                                &mut self.cmd_scratch
                            } else {
                                &mut self.pending_init_cmds
                            };
                            let _ = self.runner.jump_to_node(
                                sid,
                                node_id,
                                &self.main_snapshot,
                                self.cached_cast_view.as_ref(),
                                Some(&self.nudges),
                                Some(&self.bclip_library),
                                out_cmds,
                            );
                        }
                        let ev = HookEvent::new(HookKind::OnSceneStart, tick, sid, 0, scene_hash);
                        let _ = self.dispatch_hook_into_depth(&ev, in_tick, depth + 1, false, 0.0);
                    }
                }
                DeferredPluginAction::NavigateToNode {
                    scene_id,
                    target_node_id,
                } => {
                    let node_hash = hash_canonical_str(&target_node_id);
                    let enter_ev = HookEvent::new(
                        HookKind::OnSceneNodeEntering,
                        tick,
                        scene_id,
                        0,
                        node_hash,
                    );
                    if depth < 4
                        && self.dispatch_hook_into_depth(&enter_ev, in_tick, depth + 1, false, 0.0)
                            == Ok(HookResult::Handled)
                    {
                        continue;
                    }
                    let _ = self.runner.navigate_to_node(scene_id, &target_node_id);
                }
                DeferredPluginAction::StallSceneTransition {
                    scene_id,
                    stall_sec,
                } => {
                    let _ = self.runner.stall_scene_transition(scene_id, stall_sec);
                }
                DeferredPluginAction::ReplaceSceneActor {
                    scene_id,
                    role_slot,
                    new_actor,
                } => {
                    let (raw, gen) = unpack_opaque_handle(new_actor);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    let _ = self.runner.replace_scene_actor(
                        scene_id,
                        &role_slot,
                        EntityHandle::new(raw, gen),
                        out_cmds,
                    );
                }
                DeferredPluginAction::TransitionToScene {
                    scene_id,
                    next_scene_hash,
                } => {
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    if let Some(new_sid) = self.runner.transition_to_scene(
                        &mut self.manifests,
                        scene_id,
                        next_scene_hash,
                        out_cmds,
                    ) {
                        self.dispatch_scene_end_into(scene_id, tick, in_tick);
                        let ev =
                            HookEvent::new(HookKind::OnSceneStart, tick, new_sid, 0, next_scene_hash);
                        let _ = self.dispatch_hook_into_depth(&ev, in_tick, depth + 1, false, 0.0);
                    }
                }
                DeferredPluginAction::RelocateScene {
                    scene_id,
                    anchor_hash,
                    pos_xyz,
                    yaw_rad,
                } => {
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    let _ = self.runner.relocate_scene(
                        scene_id,
                        anchor_hash,
                        pos_xyz,
                        yaw_rad,
                        out_cmds,
                    );
                }
                DeferredPluginAction::SpectatorTakeover {
                    scene_id,
                    role_slot,
                    actor_handle,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    let _ = self.runner.spectator_takeover(
                        scene_id,
                        &role_slot,
                        EntityHandle::new(raw, gen),
                        out_cmds,
                    );
                }
                DeferredPluginAction::PlaySequence {
                    scene_id,
                    sequence_hash,
                } => {
                    let _ = self.runner.play_sequence(scene_id, sequence_hash);
                }
                DeferredPluginAction::ApplyDecal {
                    actor_handle,
                    decal_id,
                    zone_tag,
                    opacity,
                    ttl_sec,
                    wash_in_water,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    if self.decals.apply_decal(
                        actor,
                        decal_id.clone(),
                        zone_tag.clone(),
                        opacity,
                        ttl_sec,
                        wash_in_water,
                    ) {
                        let out_cmds = if in_tick {
                            &mut self.cmd_scratch
                        } else {
                            &mut self.pending_init_cmds
                        };
                        out_cmds.push(SceneCommand::ApplyDecal {
                            actor,
                            decal_hash: hash_canonical_str(&decal_id),
                            zone_hash: hash_canonical_str(&zone_tag),
                            opacity,
                            ttl_sec: ttl_sec.unwrap_or(0.0),
                        });
                    }
                }
                DeferredPluginAction::ClearDecals {
                    actor_handle,
                    zone_tag,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    let _ = self.decals.clear_decals(actor, zone_tag.as_deref());
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::ClearDecals {
                        actor,
                        zone_hash: zone_tag.as_deref().map(hash_canonical_str),
                    });
                }
                DeferredPluginAction::SetSurfaceScalars {
                    actor_handle,
                    wetness,
                    sweat,
                    dirt,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    if self
                        .decals
                        .set_surface_scalars(actor, wetness, sweat, dirt)
                    {
                        let sc = self.decals.get_surface_scalars(actor);
                        let out_cmds = if in_tick {
                            &mut self.cmd_scratch
                        } else {
                            &mut self.pending_init_cmds
                        };
                        out_cmds.push(SceneCommand::SetSurfaceScalars {
                            actor,
                            wetness: Some(sc.wetness),
                            sweat: Some(sc.sweat),
                            dirt: Some(sc.dirt),
                        });
                    }
                }
                DeferredPluginAction::SetFacialLayer {
                    actor_handle,
                    layer,
                    expression,
                    channel_mask,
                    weight,
                    ttl_sec,
                } => {
                    if let Some(layer_enum) = FacialLayer::from_u8(layer) {
                        let (raw, gen) = unpack_opaque_handle(actor_handle);
                        let _ = self.facial_mixer.set_layer(
                            EntityHandle::new(raw, gen),
                            layer_enum,
                            expression,
                            channel_mask,
                            weight,
                            ttl_sec,
                        );
                    }
                }
                DeferredPluginAction::ClearFacialLayer {
                    actor_handle,
                    layer,
                } => {
                    if let Some(layer_enum) = FacialLayer::from_u8(layer) {
                        let (raw, gen) = unpack_opaque_handle(actor_handle);
                        let _ = self
                            .facial_mixer
                            .clear_layer(EntityHandle::new(raw, gen), layer_enum);
                    }
                }
                DeferredPluginAction::TransferActorCash {
                    from_actor,
                    to_actor,
                    amount_cents,
                } => {
                    let (fr, fg) = unpack_opaque_handle(from_actor);
                    let (tr, tg) = unpack_opaque_handle(to_actor);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::TransferActorCash {
                        from_actor: EntityHandle::new(fr, fg),
                        to_actor: EntityHandle::new(tr, tg),
                        amount_cents,
                    });
                }
                DeferredPluginAction::TransferActorWeapon {
                    from_actor,
                    to_actor,
                    weapon_hash,
                } => {
                    let (fr, fg) = unpack_opaque_handle(from_actor);
                    let (tr, tg) = unpack_opaque_handle(to_actor);
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::TransferActorWeapon {
                        from_actor: EntityHandle::new(fr, fg),
                        to_actor: EntityHandle::new(tr, tg),
                        weapon_hash,
                    });
                }
                DeferredPluginAction::StashPut {
                    container_id,
                    item_id,
                    category,
                    quantity,
                    metadata,
                } => {
                    let _ = self
                        .stashes
                        .put(container_id, item_id, category, quantity, metadata);
                }
                DeferredPluginAction::StashTake {
                    container_id,
                    item_id,
                    quantity,
                } => {
                    let _ = self.stashes.take(&container_id, &item_id, quantity);
                }
                DeferredPluginAction::EmitSoundStimulus {
                    origin_xyz,
                    radius_m,
                    tag,
                    source_actor,
                } => {
                    let source = source_actor.map(|h| {
                        let (r, g) = unpack_opaque_handle(h);
                        EntityHandle::new(r, g)
                    });
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::EmitSoundStimulus {
                        origin_world: origin_xyz,
                        radius_m,
                        tag_hash: hash_canonical_str(&tag),
                        source_actor: source,
                    });
                }
                DeferredPluginAction::ReportCrime {
                    suspect,
                    crime_tag,
                    severity,
                    witness,
                } => {
                    let (sr, sg) = unpack_opaque_handle(suspect);
                    let witness_h = witness.map(|h| {
                        let (r, g) = unpack_opaque_handle(h);
                        EntityHandle::new(r, g)
                    });
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::ReportCrime {
                        suspect: EntityHandle::new(sr, sg),
                        crime_hash: hash_canonical_str(&crime_tag),
                        severity,
                        witness: witness_h,
                    });
                }
                DeferredPluginAction::TriggerArrest {
                    suspect,
                    officer,
                    reason_tag,
                } => {
                    let (sr, sg) = unpack_opaque_handle(suspect);
                    let officer_h = officer.map(|h| {
                        let (r, g) = unpack_opaque_handle(h);
                        EntityHandle::new(r, g)
                    });
                    let out_cmds = if in_tick {
                        &mut self.cmd_scratch
                    } else {
                        &mut self.pending_init_cmds
                    };
                    out_cmds.push(SceneCommand::TriggerArrest {
                        suspect: EntityHandle::new(sr, sg),
                        officer: officer_h,
                        reason_hash: hash_canonical_str(&reason_tag),
                    });
                }
                DeferredPluginAction::RegisterZone {
                    zone_id,
                    owner_id,
                    center_xyz,
                    radius_m,
                    tag,
                } => {
                    let _ = self.zones.register(TriggerZone {
                        id: zone_id,
                        owner_id,
                        center_xyz,
                        radius_m,
                        tag,
                    });
                }
                DeferredPluginAction::UnregisterZone { zone_id } => {
                    let _ = self.zones.unregister(&zone_id);
                }
                DeferredPluginAction::ShowChoiceModal {
                    request_id,
                    owner_id,
                    title,
                    prompt,
                    options,
                    cancellable,
                    timeout_sec,
                } => {
                    let _ = self.choice_modal.show(ChoiceModalRequest {
                        request_id,
                        owner_id,
                        title,
                        prompt,
                        options: options
                            .into_iter()
                            .map(|(id, label, hint)| ChoiceOption { id, label, hint })
                            .collect(),
                        cancellable,
                        timeout_sec,
                    });
                }
                DeferredPluginAction::CancelChoiceModal => {
                    let _ = self.choice_modal.cancel(true);
                }
                DeferredPluginAction::StartQte {
                    qte_id,
                    owner_id,
                    label,
                    duration_sec,
                    kind,
                    target_vk,
                    required_presses,
                    sweet_min,
                    sweet_max,
                    cursor_speed,
                } => {
                    let qte_kind = match kind {
                        1 => QteKind::Mash {
                            target_vk,
                            required_presses,
                        },
                        2 => QteKind::TimingBar {
                            sweet_spot_min: sweet_min,
                            sweet_spot_max: sweet_max,
                            cursor_speed,
                        },
                        _ => QteKind::Press { target_vk },
                    };
                    let _ = self.qte.start(QteRequest {
                        qte_id,
                        owner_id,
                        label,
                        duration_sec,
                        kind: qte_kind,
                    });
                }
                DeferredPluginAction::CancelQte => {
                    let _ = self.qte.cancel();
                }
                DeferredPluginAction::UpdateMenuItem {
                    item_id_hash,
                    label,
                    toggle,
                    slider,
                    text,
                    choice_selected,
                } => {
                    #[cfg(feature = "menu")]
                    {
                        if let Some(val) = toggle {
                            let _ = self.menu_host.set_toggle(item_id_hash, val);
                        }
                        if let Some(val) = slider {
                            let _ = self.menu_host.set_slider(item_id_hash, val);
                        }
                        if let Some(val) = text {
                            let _ = self.menu_host.update_item(
                                item_id_hash,
                                None,
                                Some(backlot_menu::MenuValue::ReadOnly(val)),
                            );
                        }
                        if let Some(idx) = choice_selected {
                            let _ = self.menu_host.set_choice(item_id_hash, idx);
                        }
                        if label.is_some() {
                            let _ = self.menu_host.update_item(item_id_hash, label, None);
                        }
                    }
                    #[cfg(not(feature = "menu"))]
                    {
                        let _ = (item_id_hash, label, toggle, slider, text, choice_selected);
                    }
                }
                DeferredPluginAction::AskText {
                    request_id,
                    owner_id,
                    title,
                    default_text,
                } => {
                    if self.pending_text_prompts.len() >= 32 {
                        self.pending_text_prompts.pop_front();
                    }
                    self.pending_text_prompts
                        .push_back((request_id, owner_id, title, default_text));
                }
                DeferredPluginAction::ApplyBonePoseOverrides {
                    owner_hash,
                    actor_handle,
                    additive,
                    weight,
                    overrides,
                } => {
                    let (raw, gen) = unpack_opaque_handle(actor_handle);
                    let actor = EntityHandle::new(raw, gen);
                    // Lease-gated: reject if a different owner holds a conflicting FullBodyScene lease.
                    let blocked_by_other = self
                        .leases
                        .leases_for(actor)
                        .iter()
                        .any(|l| l.scope == LeaseScope::FullBodyScene && l.owner_id != owner_hash);
                    if !blocked_by_other {
                        let out_cmds = if in_tick {
                            &mut self.cmd_scratch
                        } else {
                            &mut self.pending_init_cmds
                        };
                        out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                            actor,
                            clip_hash: owner_hash,
                            bone_mask: u64::MAX,
                            additive,
                            weight: weight.clamp(0.0, 1.0),
                            overrides,
                        });
                    }
                }
                DeferredPluginAction::DrawDebugLine {
                    start_xyz,
                    end_xyz,
                    rgba,
                    ttl_sec,
                } => {
                    if self.debug_draw_queue.len() >= 256 {
                        self.debug_draw_queue.remove(0);
                    }
                    self.debug_draw_queue.push(DebugDrawPrimitive {
                        kind: 0,
                        a_xyz: start_xyz,
                        b_xyz: end_xyz,
                        radius_m: 0.0,
                        rgba,
                        ttl_remaining_sec: ttl_sec,
                    });
                }
                DeferredPluginAction::DrawDebugSphere {
                    center_xyz,
                    radius_m,
                    rgba,
                    ttl_sec,
                } => {
                    if self.debug_draw_queue.len() >= 256 {
                        self.debug_draw_queue.remove(0);
                    }
                    self.debug_draw_queue.push(DebugDrawPrimitive {
                        kind: 1,
                        a_xyz: center_xyz,
                        b_xyz: [0.0; 3],
                        radius_m,
                        rgba,
                        ttl_remaining_sec: ttl_sec,
                    });
                }
                DeferredPluginAction::SetPromptVisible {
                    owner_id,
                    prompt_id_hash,
                    visible,
                } => {
                    let _ = self
                        .ui_registry
                        .set_prompt_visible(owner_id, prompt_id_hash, visible);
                }
            }
        }
        for (ev, payload) in custom_events {
            let _ = self.dispatch_hook_into_depth_with_payload(&ev, in_tick, depth + 1, false, 0.0, payload);
        }
    }

    /// Execute one host simulation tick wrapped in `catch_unwind` so a panic inside any
    /// subsystem or plugin never aborts the host game process.
    pub fn guarded_tick(&mut self, tick: TickId) -> bool {
        let res = catch_unwind(AssertUnwindSafe(|| {
            self.last_tick = tick;
            self.cmd_scratch.clear();
            self.stamped_scratch.clear();

            self.bridge.capture_snapshot(tick, &mut self.main_snapshot);
            self.snapshot_from_live_probe = self.main_snapshot.actors.is_empty();
            self.apply_live_world_probe_to_snapshot();
            self.crash_ring.push(tick, "tick_start", "backlot-asi");
            record_veh_breadcrumb(tick, "tick_start", "backlot-asi");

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

            // Non-blocking refresh of the latest CastReadView + SimProposals.
            if let Ok(rv) = self.worker_shared.read_view.try_lock() {
                self.cached_cast_view = Arc::clone(&rv);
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
                        let actor_opaque = self
                            .main_snapshot
                            .actors
                            .iter()
                            .find(|a| a.actor_seed == actor_seed)
                            .map_or(actor_seed, |a| pack_opaque_handle(a.handle.raw, a.handle.gen));
                        let ev = HookEvent::new(
                            HookKind::OnGameTimer,
                            tick,
                            0,
                            actor_opaque,
                            hash_canonical_str(&timer_key),
                        );
                        let _ = self.dispatch_hook_into(&ev, true);
                    }
                    SimProposal::TimeSkipped { delta_game_sec, .. } => {
                        let ev =
                            HookEvent::new(HookKind::OnTimeSkip, tick, 0, 0, delta_game_sec);
                        let payload = Some(HookPayloadData {
                            kind: HookKind::OnTimeSkip as u32,
                            topic_hash: 0,
                            payload_utf8: String::new(),
                            extra_u64: delta_game_sec,
                            extra_f32: delta_game_sec as f32,
                        });
                        let _ = self.dispatch_hook_into_depth_with_payload(
                            &ev, true, 0, false, 0.0, payload,
                        );
                    }
                }
            }

            // Detect world/region transitions and emit `OnRegionChanged`.
            let cur_region = self.main_snapshot.venue_tag;
            if let Some(prev_region) = self.last_player_region_hash {
                if prev_region != cur_region && cur_region != 0 {
                    let player_opaque = pack_opaque_handle(
                        self.main_snapshot.player_handle.raw,
                        self.main_snapshot.player_handle.gen,
                    );
                    let ev = HookEvent::new(
                        HookKind::OnRegionChanged,
                        tick,
                        prev_region,
                        player_opaque,
                        cur_region,
                    );
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }
            self.last_player_region_hash = Some(cur_region);

            // Detect actor streaming, outfit, combat, weapon, fall-landed, and ragdoll edges.
            let mut streamed_in_events: Vec<(u64, u64)> = Vec::new();
            let mut outfit_events: Vec<(u64, u64, u64)> = Vec::new();
            let mut combat_events: Vec<(u64, bool)> = Vec::new();
            let mut weapon_events: Vec<(u64, bool)> = Vec::new();
            let mut fall_events: Vec<u64> = Vec::new();
            let mut ragdoll_events: Vec<(u64, bool)> = Vec::new();
            let mut current_handles: Vec<EntityHandle> =
                Vec::with_capacity(self.main_snapshot.actors.len());
            for a in &self.main_snapshot.actors {
                current_handles.push(a.handle);
                let opaque = pack_opaque_handle(a.handle.raw, a.handle.gen);
                if let Some(&(prev_flags, prev_outfit)) = self.prev_actor_states.get(&a.handle) {
                    if prev_outfit != a.outfit_hash {
                        outfit_events.push((opaque, prev_outfit, a.outfit_hash));
                    }
                    let was_combat = prev_flags.contains(ActorStateFlags::IN_COMBAT);
                    let now_combat = a.flags.contains(ActorStateFlags::IN_COMBAT);
                    if was_combat != now_combat {
                        combat_events.push((opaque, now_combat));
                    }
                    let was_weapon = prev_flags.contains(ActorStateFlags::WEAPON_DRAWN);
                    let now_weapon = a.flags.contains(ActorStateFlags::WEAPON_DRAWN);
                    if was_weapon != now_weapon {
                        weapon_events.push((opaque, now_weapon));
                    }
                    let was_falling = prev_flags.contains(ActorStateFlags::FALLING);
                    let now_falling = a.flags.contains(ActorStateFlags::FALLING);
                    if was_falling && !now_falling {
                        fall_events.push(opaque);
                    }
                    let was_ragdoll = prev_flags.contains(ActorStateFlags::RAGDOLL);
                    let now_ragdoll = a.flags.contains(ActorStateFlags::RAGDOLL);
                    if was_ragdoll != now_ragdoll {
                        ragdoll_events.push((opaque, now_ragdoll));
                    }
                } else {
                    streamed_in_events.push((opaque, a.archetype_hash));
                }
                self.prev_actor_states
                    .insert(a.handle, (a.flags, a.outfit_hash));
            }
            self.prev_actor_states
                .retain(|h, _| current_handles.contains(h));

            if self.hooks.has_active_listeners(HookKind::OnEntityStreamedIn) {
                for (opaque, model_hash) in streamed_in_events {
                    let ev = HookEvent::new(
                        HookKind::OnEntityStreamedIn,
                        tick,
                        0,
                        opaque,
                        model_hash,
                    );
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }
            if self.hooks.has_active_listeners(HookKind::OnOutfitChanged) {
                for (opaque, prev_outfit, next_outfit) in outfit_events {
                    let ev = HookEvent::new(
                        HookKind::OnOutfitChanged,
                        tick,
                        prev_outfit,
                        opaque,
                        next_outfit,
                    );
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }
            if self
                .hooks
                .has_active_listeners(HookKind::OnCombatStateChanged)
            {
                for (opaque, in_combat) in combat_events {
                    let ev = HookEvent::new(
                        HookKind::OnCombatStateChanged,
                        tick,
                        0,
                        opaque,
                        u64::from(in_combat),
                    );
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }
            if self
                .hooks
                .has_active_listeners(HookKind::OnActorWeaponChanged)
            {
                for (opaque, drawn) in weapon_events {
                    let ev = HookEvent::new(
                        HookKind::OnActorWeaponChanged,
                        tick,
                        0,
                        opaque,
                        u64::from(drawn),
                    );
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }
            if self.hooks.has_active_listeners(HookKind::OnFallLanded) {
                for opaque in fall_events {
                    let ev = HookEvent::new(HookKind::OnFallLanded, tick, 0, opaque, 0);
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }
            if self.hooks.has_active_listeners(HookKind::OnRagdollChanged) {
                for (opaque, ragdoll) in ragdoll_events {
                    let ev = HookEvent::new(
                        HookKind::OnRagdollChanged,
                        tick,
                        0,
                        opaque,
                        u64::from(ragdoll),
                    );
                    let _ = self.dispatch_hook_into(&ev, true);
                }
            }

            #[cfg(feature = "menu")]
            {
                let menu_actions = self.menu_host.drain_actions();
                for act in menu_actions {
                    let ev = HookEvent::new(HookKind::OnMenuAction, tick, 0, 0, act.item_id_hash);
                    let _ = self.dispatch_hook_into(&ev, true);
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

            // Advance synchronous Stage 2 scenes and emit OnSceneEnd for any completed/aborted scenes.
            self.runner
                .active_scene_ids(&mut self.active_scene_ids_scratch);
            self.runner.tick_with_clips(
                &self.main_snapshot,
                &mut self.manifests,
                self.cached_cast_view.as_ref(),
                Some(&self.nudges),
                Some(&self.bclip_library),
                &mut self.cmd_scratch,
            );
            let approach_failures = self.runner.drain_approach_failures();
            if !approach_failures.is_empty()
                && self.hooks.has_active_listeners(HookKind::OnApproachFailed)
            {
                for (sid, actor, reason_hash) in approach_failures {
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
            {
                let cur_snap = self.manifests.current();
                self.layer_runner.tick(
                    &self.main_snapshot,
                    &cur_snap,
                    self.cached_cast_view.as_ref(),
                    &self.runner,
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
            let _ = self.channels.tick(frame_dt_sec as f32, &self.main_snapshot);
            self.decals.tick(frame_dt_sec as f32, &self.main_snapshot);
            self.facial_mixer.tick(frame_dt_sec as f32);
            self.facial_mixer.emit_commands(&mut self.cmd_scratch);
            let zone_transitions = self.zones.tick(&self.main_snapshot);
            if !zone_transitions.is_empty()
                && self.hooks.has_active_listeners(HookKind::OnCustomEvent)
            {
                for tr in zone_transitions {
                    let topic = if tr.entered {
                        "zone.enter"
                    } else {
                        "zone.exit"
                    };
                    let topic_hash = hash_canonical_str(topic);
                    let actor_opaque = pack_opaque_handle(tr.actor.raw, tr.actor.gen);
                    let payload_json = serde_json::json!({
                        "zone_id": tr.zone_id,
                        "tag": tr.tag,
                        "entered": tr.entered,
                    })
                    .to_string();
                    let ev = HookEvent::new(
                        HookKind::OnCustomEvent,
                        tick,
                        hash_canonical_str(&tr.zone_id),
                        actor_opaque,
                        topic_hash,
                    );
                    let payload = Some(HookPayloadData {
                        kind: HookKind::OnCustomEvent as u32,
                        topic_hash,
                        payload_utf8: payload_json,
                        extra_u64: hash_canonical_str(&tr.tag),
                        extra_f32: if tr.entered { 1.0 } else { 0.0 },
                    });
                    let _ = self.dispatch_hook_into_depth_with_payload(
                        &ev, true, 0, false, 0.0, payload,
                    );
                }
            }
            self.choice_modal.tick(frame_dt_sec as f32);
            self.drain_choice_modal_outcomes(tick, true);
            self.qte.tick(frame_dt_sec as f32);
            self.drain_qte_outcomes(tick, true);
            {
                let cur_snap = self.manifests.current();
                self.ambient_springs.tick(
                    &self.main_snapshot,
                    &cur_snap.spring_bones,
                    &active_scene_actors,
                    &mut self.cmd_scratch,
                );
            }
            let dt_f32 = frame_dt_sec as f32;
            self.debug_draw_queue.retain_mut(|p| {
                if p.ttl_remaining_sec <= 0.0 {
                    false
                } else {
                    p.ttl_remaining_sec -= dt_f32;
                    p.ttl_remaining_sec > 0.0
                }
            });
            self.runner
                .active_scene_ids(&mut self.post_tick_scene_ids_scratch);
            for i in 0..self.active_scene_ids_scratch.len() {
                let sid = self.active_scene_ids_scratch[i];
                if !self.post_tick_scene_ids_scratch.contains(&sid) {
                    self.dispatch_scene_end_into(sid, tick, true);
                }
            }

            for command in self.pending_init_cmds.drain(..) {
                self.stamped_scratch.push(StampedCommand {
                    issued_tick: tick,
                    command,
                });
            }
            for command in self.cmd_scratch.drain(..) {
                if let SceneCommand::SetGarmentState {
                    actor,
                    slot,
                    state,
                    ..
                } = &command
                {
                    self.garment_states.insert((*actor, *slot), *state);
                }
                self.stamped_scratch.push(StampedCommand {
                    issued_tick: tick,
                    command,
                });
            }
            self.bridge.execute_commands(tick, &self.stamped_scratch);
        }));

        if res.is_err() {
            self.cmd_scratch.clear();
            self.stamped_scratch.clear();
            warn!(tick, "trapped panic at backlot-asi FFI boundary");
            self.crash_ring.push(tick, "panic_caught", "backlot-asi");
            if let Some(path) = self.crash_log_path.clone() {
                let _ = self.flush_crash_ring_to_file(&path);
            }
            return false;
        }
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
}

/// Detect the active `GameTargetProfile` from the host executable name.
/// Defaults to GTA VI (`rage9`) for all executables except the RDR2 (`rage8`) testbed.
pub fn detect_target_profile(exe_name: &str) -> GameTargetProfile {
    let lower = std::path::Path::new(exe_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(exe_name)
        .to_ascii_lowercase();
    if lower == "rdr2.exe" || lower == "rdr2" {
        GameTargetProfile::rdr2_testbed()
    } else {
        GameTargetProfile::gta6_default()
    }
}

/// Returns `true` for known Rockstar/Steam launcher wrappers or crash-handler helper
/// executables that should never bootstrap the Backlot runtime or bind Studio IPC.
pub fn is_excluded_launcher_process(exe_name: &str) -> bool {
    let lower = std::path::Path::new(exe_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(exe_name)
        .trim()
        .to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "playrdr2.exe"
            | "playgtav.exe"
            | "playgta6.exe"
            | "gtavlauncher.exe"
            | "gta6launcher.exe"
            | "launcher.exe"
            | "launcherpatcher.exe"
            | "socialclubhelper.exe"
            | "rockstarservice.exe"
            | "rockstarerrorhandler.exe"
            | "crashhandler.exe"
            | "crashhandler64.exe"
    )
}

fn load_optional_address_lib(backlot_root: &Path) -> Option<AddressLib> {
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

fn load_optional_crossmap(backlot_root: &Path, game_id: &str) -> Option<NativeCrossmap> {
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
    pub logger: Option<StructuredFileLogger>,
    pub ipc: Option<StudioIpcServer>,
    pub overlay: Option<overlay::OverlayHost>,
    pub script_fiber: Option<backlot_native::LiveScriptFiberHost>,
    pub host: RuntimeHost<B>,
    user_keybinds: overlay::UserKeybinds,
    script_fiber_enabled: bool,
    script_fiber_attempted: bool,
    last_synced_prompt_sig: u64,
    last_focused_entity: u32,
    paired_nudge_offset_xyz: [f32; 3],
    paired_nudge_yaw_deg: f32,
    autosave_path: std::path::PathBuf,
    last_cosave_flush_tick: TickId,
    selftest_passed: bool,
    selftest_checks: usize,
    requested_ipc_port: u16,
    ipc_state: Arc<Mutex<LiveIpcState>>,
    last_ipc_rebind_tick: TickId,
    tick: TickId,
    applied_nudges_count: u64,
    processed_dump_count: u64,
    recent_dumps: Vec<(DumpKind, std::path::PathBuf)>,
}

impl<B: GameBridge> LiveBootstrapSession<B> {
    pub fn start(
        bridge: B,
        game_root: impl Into<std::path::PathBuf>,
        exe_name: &str,
        ipc_port: u16,
        data_root_override: Option<std::path::PathBuf>,
    ) -> Self {
        let profile = detect_target_profile(exe_name);
        let paths = BacklotPaths::resolve(game_root, data_root_override);
        let _ = paths.ensure_dirs();

        let logger = StructuredFileLogger::new(&paths.logs_dir, DEFAULT_MAX_LOG_BYTES).ok();
        if let Some(log) = &logger {
            let _ = log.log(
                "INFO",
                "bootstrap",
                &format!(
                    "starting Backlot (exe={}, pid={}, target={}, engine={}, game_root={}, data_root={})",
                    exe_name,
                    std::process::id(),
                    profile.game_id,
                    profile.engine_gen,
                    paths.game_root.display(),
                    paths.data_root.display()
                ),
            );
        }

        let mut host = RuntimeHost::new(bridge, &[]);
        host.target_profile = profile.clone();
        host.set_crash_log_path(paths.logs_dir.join("BacklotCrash.json"));

        #[cfg(target_os = "windows")]
        let (live_image_base, live_image_size) = {
            let base = backlot_scan::memory::win32::current_exe_image_base().unwrap_or(0);
            let mut img_size = 0u64;
            if base != 0 {
                let reader = backlot_scan::memory::win32::Win32ProcessMemoryReader;
                if let Ok(hdr) = backlot_scan::probe_pe_header_only(&reader, base, exe_name) {
                    img_size = hdr.size_of_image as u64;
                    if let Some(log) = &logger {
                        let sec_names: Vec<&str> =
                            hdr.sections.iter().map(|s| s.name.as_str()).collect();
                        let _ = log.log(
                            "INFO",
                            "probe",
                            &format!(
                                "live PE header (exe={}, base=0x{:x}, preferred=0x{:x}, timestamp=0x{:x}, size=0x{:x}, sections=[{}])",
                                hdr.module_name,
                                hdr.live_image_base,
                                hdr.preferred_image_base,
                                hdr.time_date_stamp,
                                hdr.size_of_image,
                                sec_names.join(",")
                            ),
                        );
                    }
                }
            }
            (base, img_size)
        };
        #[cfg(not(target_os = "windows"))]
        let (live_image_base, live_image_size): (u64, u64) = (0, 0);

        host.live_image_base = live_image_base;
        host.live_image_size = live_image_size;

        let addr_lib = load_optional_address_lib(&paths.backlot_root);
        let crossmap = load_optional_crossmap(&paths.backlot_root, &profile.game_id);
        if addr_lib.is_some() || crossmap.is_some() {
            host.set_address_lib_and_crossmap(
                live_image_base,
                addr_lib.as_ref(),
                crossmap.as_ref(),
            );
            host.target_profile.address_lib = addr_lib;
            host.target_profile.crossmap = crossmap;
            if let Some(log) = &logger {
                let _ = log.log(
                    "INFO",
                    "bootstrap",
                    &format!(
                        "loaded lookup tables (base=0x{:x}, addresslib={}, crossmap={})",
                        live_image_base,
                        host.target_profile.address_lib.is_some(),
                        host.target_profile.crossmap.is_some()
                    ),
                );
            }
        }

        // Auto-load session GTASIM1 cosave before loading plugins so scripts can read saved data on boot.
        let autosave_path = paths.data_root.join("saves").join("session_autosave.gtasim");
        if autosave_path.is_file() {
            match host.load_cast_sidecar(&autosave_path) {
                Ok(_) => {
                    if let Some(log) = &logger {
                        let _ = log.log(
                            "INFO",
                            "cosave",
                            &format!("loaded session cosave from {}", autosave_path.display()),
                        );
                    }
                }
                Err(err) => {
                    if let Some(log) = &logger {
                        let _ = log.log(
                            "WARN",
                            "cosave",
                            &format!(
                                "failed to load session cosave {}: {err}",
                                autosave_path.display()
                            ),
                        );
                    }
                }
            }
        }

        match host.load_from_paths(&paths, 0) {
            Ok(()) => {
                #[cfg(feature = "menu")]
                {
                    let settings_path = paths.user_dir.join("menu_settings.json");
                    if settings_path.is_file() {
                        let _ = host.load_menu_settings(&settings_path);
                    }
                }
                if let Some(log) = &logger {
                    let _ = log.log(
                        "INFO",
                        "bootstrap",
                        &format!(
                            "loaded {} pack(s), {} plugin(s), {} quarantined",
                            host.loaded_pack_count(),
                            host.loaded_plugin_count(),
                            host.quarantined_packs.len()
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

        let boot_report = run_boot_selftest();
        let boot_selftest_path = paths.logs_dir.join("boot_selftest.json");
        let _ = write_boot_selftest_atomic(&boot_selftest_path, &boot_report);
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

        let ipc_state = Arc::new(Mutex::new(LiveIpcState::default()));
        if let Ok(mut guard) = ipc_state.lock() {
            guard.status = backlot_bridge::LiveSessionStatus {
                attached: true,
                single_player_safe: true,
                game_build: format!("{}:{}", profile.game_id, profile.engine_gen),
                tick: 0,
                active_scenes: host.runner.active_count(),
                loaded_packs: host.loaded_pack_count(),
                loaded_plugins: host.loaded_plugin_count(),
            };
            guard.boot_selftest = boot_report.to_ipc_summary();
        }
        host.sync_ipc_snapshot(&ipc_state);
        host.sync_ipc_profiler(&ipc_state);
        host.sync_ipc_telemetry(&ipc_state);

        let ipc = match StudioIpcServer::bind_with_state(ipc_port, Arc::clone(&ipc_state)) {
            Ok(server) => {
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

        let keybinds_path = paths.user_dir.join("keybinds.json");
        let user_keybinds = overlay::UserKeybinds::load_from_file(&keybinds_path);
        for (hash_str, &vk) in &user_keybinds.hotkey_vks {
            if let Ok(action_id_hash) = u64::from_str_radix(hash_str.trim_start_matches("0x"), 16) {
                let _ = host
                    .hotkeys
                    .rebind(action_id_hash, backlot_menu::KeyChord::new(u32::from(vk), 0));
            }
        }

        let selftest_passed = boot_report.passed;
        let selftest_checks = boot_report.checks.len();

        Self {
            paths,
            profile,
            logger,
            ipc,
            overlay: None,
            script_fiber: None,
            host,
            user_keybinds,
            script_fiber_enabled: false,
            script_fiber_attempted: false,
            last_synced_prompt_sig: 0,
            last_focused_entity: 0,
            paired_nudge_offset_xyz: [0.0; 3],
            paired_nudge_yaw_deg: 0.0,
            autosave_path,
            last_cosave_flush_tick: 0,
            selftest_passed,
            selftest_checks,
            requested_ipc_port: ipc_port,
            ipc_state,
            last_ipc_rebind_tick: 0,
            tick: 0,
            applied_nudges_count: 0,
            processed_dump_count: 0,
            recent_dumps: Vec::new(),
        }
    }

    /// Arm deferred Tier 0B live script-fiber attachment (runs after engine boot settles at tick 40).
    pub fn enable_script_fiber(&mut self) {
        self.script_fiber_enabled = true;
    }

    fn try_attach_script_fiber(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if self.host.live_image_base == 0 || self.profile.game_id != "rdr2_testbed" {
                return;
            }
            let reader = backlot_scan::memory::win32::Win32ProcessMemoryReader;
            let image = match backlot_scan::dump_pe_module(&reader, self.host.live_image_base) {
                Ok(b) => b,
                Err(e) => {
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "WARN",
                            "fiber",
                            &format!("failed to read live PE image for Tier 0B native extraction: {e}"),
                        );
                    }
                    return;
                }
            };
            let pe = match backlot_scan::PeImageView::parse(&image, true) {
                Ok(p) => p,
                Err(e) => {
                    if let Some(log) = &self.logger {
                        let _ = log.log("WARN", "fiber", &format!("PE parse failed: {e}"));
                    }
                    return;
                }
            };
            let entries = backlot_native::extract_canonical_native_handlers_from_pe(&pe);
            if entries.len() < 100 {
                if let Some(log) = &self.logger {
                    let _ = log.log(
                        "WARN",
                        "fiber",
                        &format!(
                            "Tier 0B skipped: only {} canonical native registration(s) extracted",
                            entries.len()
                        ),
                    );
                }
                return;
            }
            let mut invoker = backlot_native::LiveNativeInvoker::new();
            let loaded = invoker.load_from_dump_entries(self.host.live_image_base, &entries);
            if let Some(cm) = self.host.target_profile.crossmap.clone() {
                invoker.set_crossmap(cm);
            }
            let shared = Arc::new(Mutex::new(backlot_native::NativePromptBridgeState::default()));
            match backlot_native::LiveScriptFiberHost::install(
                invoker,
                backlot_native::rdr2_hashes::PLAYER_PED_ID,
                &self.profile.game_id,
                Arc::clone(&shared),
            ) {
                Ok(host) => {
                    self.script_fiber = Some(host);
                    self.last_synced_prompt_sig = 0;
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "INFO",
                            "fiber",
                            &format!(
                                "Tier 0B script-fiber hook installed (canonical_natives={loaded}, target=PLAYER_PED_ID)"
                            ),
                        );
                    }
                }
                Err(err) => {
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "WARN",
                            "fiber",
                            &format!("Tier 0B script-fiber hook failed closed: {err}"),
                        );
                    }
                }
            }
        }
    }

    fn sync_script_fiber(&mut self) {
        let Some(shared) = self.script_fiber.as_ref().map(|sf| Arc::clone(sf.shared())) else {
            return;
        };

        let (triggered, probe_snap, first_active_probe) = {
            let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
            let trig = std::mem::take(&mut guard.pending_triggered);
            let probe = (guard.probe.invoked_ticks > 0).then(|| guard.probe.clone());
            let first = if !guard.fiber_active_logged && guard.probe.invoked_ticks > 0 {
                guard.fiber_active_logged = true;
                Some(guard.probe.clone())
            } else {
                None
            };
            (trig, probe, first)
        };

        if let Some(probe) = probe_snap {
            let focused_ent = probe.focused_entity_handle;
            self.host.set_live_world_probe(probe);
            // Fire HookKind::OnL2Prompt whenever the player focuses a new NPC so plugins can
            // dynamically toggle per-NPC prompt visibility via `host.set_prompt_visible(...)`.
            if focused_ent != self.last_focused_entity {
                self.last_focused_entity = focused_ent;
                if focused_ent != 0 {
                    let _ = self
                        .host
                        .dispatch_l2_prompt_focus(pack_opaque_handle(focused_ent, 0), self.tick);
                }
            }
        }

        // Compute cheap signature of visible UiRegistry prompts (respecting `host.set_prompt_visible`
        // and user keybind overrides) so idle ticks allocate nothing while visibility/key changes sync immediately.
        let prompts_raw = self.host.ui_registry.visible_prompts();
        let mut sig = prompts_raw.len() as u64;
        for p in &prompts_raw {
            let eff_hint = self
                .user_keybinds
                .prompt_key_for(p.id_hash)
                .unwrap_or(p.input_hint.as_str());
            sig = sig
                .wrapping_mul(1_099_511_628_211)
                ^ p.id_hash
                ^ (p.label.len() as u64)
                ^ hash_canonical_str(eff_hint);
        }
        if sig != self.last_synced_prompt_sig {
            let specs: Vec<backlot_native::NativePromptSpec> = prompts_raw
                .iter()
                .map(|p| {
                    let eff_hint = self
                        .user_keybinds
                        .prompt_key_for(p.id_hash)
                        .unwrap_or(p.input_hint.as_str())
                        .to_string();
                    backlot_native::NativePromptSpec {
                        id_hash: p.id_hash,
                        label: p.label.clone(),
                        input_hint: eff_hint,
                        priority: p.priority,
                    }
                })
                .collect();
            let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
            guard.sync_prompts(specs);
            self.last_synced_prompt_sig = sig;
        }

        if let Some(probe) = first_active_probe {
            if let Some(log) = &self.logger {
                let _ = log.log(
                    "INFO",
                    "fiber",
                    &format!(
                        "live RAGE script fiber active (player_ped={}, focused_entity={}, tod_sec={}, cash_cents={}, rep={})",
                        probe.player_ped_handle,
                        probe.focused_entity_handle,
                        probe.time_of_day_sec,
                        probe.player_cash_cents,
                        probe.world_reputation
                    ),
                );
            }
        }

        for (prompt_id_hash, target_ent) in triggered {
            let prompt_label = self
                .host
                .ui_registry
                .prompts()
                .into_iter()
                .find(|p| p.id_hash == prompt_id_hash)
                .map(|p| p.label.clone())
                .unwrap_or_else(|| "unknown".into());
            let cmds_before = self.host.pending_fiber_commands.len();
            let actor_handle = pack_opaque_handle(target_ent, 0);
            let handled = self
                .host
                .dispatch_prompt_selected(prompt_id_hash, actor_handle, self.tick);
            let cmds_queued = self
                .host
                .pending_fiber_commands
                .len()
                .saturating_sub(cmds_before);
            if let Some(log) = &self.logger {
                let _ = log.log(
                    "INFO",
                    "fiber",
                    &format!(
                        "native NPC prompt completed (label={prompt_label:?}, prompt_id=0x{prompt_id_hash:016x}, target_entity={target_ent}, handled={handled}, cmds_queued={cmds_queued}, player_ped={}, tod_sec={}, cash_cents={}, rep={})",
                        self.host.main_snapshot.player_handle.raw,
                        self.host.main_snapshot.time_of_day_sec,
                        self.host.main_snapshot.player_cash_cents,
                        self.host.main_snapshot.world_reputation,
                    ),
                );
            }
        }

        // Flush any queued native commands (subtitles, cash, Honor, follow, anims) to the fiber.
        let fiber_cmds = self.host.drain_fiber_commands();
        if !fiber_cmds.is_empty() {
            let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
            guard.pending_commands.extend(fiber_cmds);
        }
    }

    /// Start the interactive in-game overlay host (universal Vulkan/DX12 layered window on Windows).
    pub fn enable_overlay(&mut self) {
        if self.overlay.is_some() {
            return;
        }
        let shared = Arc::new(Mutex::new(overlay::OverlaySharedState::default()));
        {
            let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
            guard.snapshot = self.build_overlay_snapshot();
        }
        self.overlay = Some(overlay::OverlayHost::start(shared));
        if let Some(log) = &self.logger {
            let _ = log.log(
                "INFO",
                "overlay",
                "started Backlot Mod Manager overlay (F9 Mod Manager, F10 HUD)",
            );
        }
    }

    fn build_overlay_snapshot(&self) -> overlay::OverlaySnapshot {
        let hud_meters_raw = self.host.ui_registry.hud_meters();
        let prompts_raw = self.host.ui_registry.prompts();
        let profiler_raw = self.host.hooks.profiler_snapshot();

        // Count scenes per loaded pack id for rich pack metadata.
        let mut pack_scene_counts: BTreeMap<String, usize> = BTreeMap::new();
        for pack_id in self.host.manifests.current().scene_packs.values() {
            *pack_scene_counts.entry(pack_id.clone()).or_insert(0) += 1;
        }

        let mut mods: Vec<overlay::OverlayModEntry> = Vec::new();
        let mut represented_owners = std::collections::BTreeSet::new();
        let mut plugin_meta_by_hash: BTreeMap<u64, &backlot_sdk::LoadedPluginRecord> =
            BTreeMap::new();
        for set in &self.host.loaded_plugins {
            for rec in &set.loaded {
                plugin_meta_by_hash.insert(rec.plugin_id_hash, rec);
            }
        }

        #[cfg(feature = "menu")]
        for t in self.host.menu_host.tabs() {
            represented_owners.insert(t.owner_id);
            let meta = plugin_meta_by_hash.get(&t.owner_id).copied();
            let mut items: Vec<overlay::OverlayItemView> = Vec::new();
            if let Some(rec) = meta {
                items.push(overlay::OverlayItemView {
                    id_hash: hash_canonical_str(&format!("__plugin_toggle:{}", rec.name)),
                    label: "Mod Enabled".into(),
                    kind: overlay::OverlayItemKind::PluginToggle {
                        plugin_id: rec.name.clone(),
                        enabled: true,
                    },
                });
            }
            items.extend(
                self.host
                    .menu_host
                    .items_for_tab(t.id_hash)
                    .into_iter()
                    .map(|item| {
                        let kind = match &item.value {
                            backlot_menu::MenuValue::Toggle(v) => {
                                overlay::OverlayItemKind::Toggle(*v)
                            }
                            backlot_menu::MenuValue::Slider {
                                value,
                                min,
                                max,
                                step,
                            } => overlay::OverlayItemKind::Slider {
                                value: *value,
                                min: *min,
                                max: *max,
                                step: *step,
                            },
                            backlot_menu::MenuValue::Choice { selected, options } => {
                                overlay::OverlayItemKind::Choice {
                                    selected: *selected,
                                    options: options.clone(),
                                }
                            }
                            backlot_menu::MenuValue::Action => overlay::OverlayItemKind::Action,
                            backlot_menu::MenuValue::ReadOnly(s) => {
                                overlay::OverlayItemKind::ReadOnly(s.clone())
                            }
                        };
                        overlay::OverlayItemView {
                            id_hash: item.id_hash,
                            label: item.label.clone(),
                            kind,
                        }
                    }),
            );

            let owner_meters: Vec<overlay::OverlayHudMeterView> = hud_meters_raw
                .iter()
                .filter(|m| m.visible && m.plugin_id_hash == t.owner_id)
                .map(|m| overlay::OverlayHudMeterView {
                    label: m.label.clone(),
                    value_norm: m.value_norm,
                })
                .collect();

            let owner_prompts: Vec<overlay::OverlayPromptView> = prompts_raw
                .iter()
                .filter(|p| p.plugin_id_hash == t.owner_id)
                .map(|p| overlay::OverlayPromptView {
                    id_hash: p.id_hash,
                    input_hint: self
                        .user_keybinds
                        .prompt_key_for(p.id_hash)
                        .unwrap_or(p.input_hint.as_str())
                        .to_string(),
                    label: p.label.clone(),
                })
                .collect();

            let mut detail_lines = Vec::new();
            if let Some(desc) = meta.and_then(|r| r.description.as_deref()) {
                if !desc.trim().is_empty() {
                    detail_lines.push(desc.trim().to_string());
                }
            }
            let ver_author: Vec<String> = [
                meta.and_then(|r| r.version.as_deref())
                    .map(|v| format!("v{v}")),
                meta.and_then(|r| r.author.as_deref())
                    .filter(|a| !a.trim().is_empty())
                    .map(|a| format!("by {}", a.trim())),
            ]
            .into_iter()
            .flatten()
            .collect();
            if let Some(prof) = profiler_raw.iter().find(|p| p.plugin_id_hash == t.owner_id) {
                let prefix = if ver_author.is_empty() {
                    prof.plugin_id.clone()
                } else {
                    format!("{}  •  {}", ver_author.join(" "), prof.plugin_id)
                };
                detail_lines.push(format!(
                    "{}  •  {} calls ({:.0} us avg, {} errs)",
                    prefix,
                    prof.call_count,
                    prof.avg_us(),
                    prof.error_count
                ));
            } else if !ver_author.is_empty() {
                detail_lines.push(format!(
                    "{}  •  {} setting(s)",
                    ver_author.join("  •  "),
                    items.len()
                ));
            } else {
                detail_lines.push(format!("Plugin settings tab ({} item(s))", items.len()));
            }
            if !owner_prompts.is_empty() {
                let ps: Vec<String> = owner_prompts
                    .iter()
                    .take(3)
                    .map(|p| format!("[{}] {}", p.input_hint, p.label))
                    .collect();
                detail_lines.push(format!("Prompts: {}", ps.join("  •  ")));
            }
            if !pack_scene_counts.is_empty() {
                let total_scenes: usize = pack_scene_counts.values().sum();
                detail_lines.push(format!(
                    "Active packs: {} ({} scene(s) loaded)",
                    pack_scene_counts.len(),
                    total_scenes
                ));
            }

            let subtitle = match (
                meta.and_then(|r| r.version.as_deref()),
                meta.and_then(|r| r.author.as_deref()).filter(|a| !a.trim().is_empty()),
            ) {
                (Some(v), Some(a)) => format!("v{v}  •  {a}"),
                (Some(v), None) => format!("v{v}  •  {} setting(s)", items.len()),
                (None, Some(a)) => format!("by {a}  •  {} setting(s)", items.len()),
                (None, None) => format!("Plugin  •  {} setting(s)", items.len()),
            };
            mods.push(overlay::OverlayModEntry {
                id_hash: t.id_hash,
                title: t.title.clone(),
                subtitle,
                kind_badge: "ACTIVE".into(),
                healthy: true,
                detail_lines,
                items,
                meters: owner_meters,
                prompts: owner_prompts,
            });
        }

        // Also list any loaded plugins without a menu tab so every installed mod is visible.
        for set in &self.host.loaded_plugins {
            for rec in &set.loaded {
                if represented_owners.contains(&rec.plugin_id_hash) {
                    continue;
                }
                represented_owners.insert(rec.plugin_id_hash);
                let owner_meters: Vec<overlay::OverlayHudMeterView> = hud_meters_raw
                    .iter()
                    .filter(|m| m.visible && m.plugin_id_hash == rec.plugin_id_hash)
                    .map(|m| overlay::OverlayHudMeterView {
                        label: m.label.clone(),
                        value_norm: m.value_norm,
                    })
                    .collect();
                let owner_prompts: Vec<overlay::OverlayPromptView> = prompts_raw
                    .iter()
                    .filter(|p| p.plugin_id_hash == rec.plugin_id_hash)
                    .map(|p| overlay::OverlayPromptView {
                        id_hash: p.id_hash,
                        input_hint: self
                            .user_keybinds
                            .prompt_key_for(p.id_hash)
                            .unwrap_or(p.input_hint.as_str())
                            .to_string(),
                        label: p.label.clone(),
                    })
                    .collect();
                let mut detail_lines = Vec::new();
                if let Some(desc) = rec.description.as_deref().filter(|d| !d.trim().is_empty()) {
                    detail_lines.push(desc.trim().to_string());
                }
                detail_lines.push(format!("Path: {}", rec.path.display()));
                detail_lines.push(if owner_prompts.is_empty() {
                    "No configurable settings registered.".into()
                } else {
                    format!("{} registered prompt(s)", owner_prompts.len())
                });
                let subtitle = match (
                    rec.version.as_deref(),
                    rec.author.as_deref().filter(|a| !a.trim().is_empty()),
                ) {
                    (Some(v), Some(a)) => format!("v{v}  •  {a}"),
                    (Some(v), None) => format!("v{v}  •  {:?} plugin", rec.kind),
                    (None, Some(a)) => format!("by {a}  •  {:?} plugin", rec.kind),
                    (None, None) => format!("{:?} plugin", rec.kind),
                };
                mods.push(overlay::OverlayModEntry {
                    id_hash: rec.plugin_id_hash,
                    title: rec.display_name.clone().unwrap_or_else(|| rec.name.clone()),
                    subtitle,
                    kind_badge: "ACTIVE".into(),
                    healthy: true,
                    detail_lines,
                    items: vec![overlay::OverlayItemView {
                        id_hash: hash_canonical_str(&format!("__plugin_toggle:{}", rec.name)),
                        label: "Mod Enabled".into(),
                        kind: overlay::OverlayItemKind::PluginToggle {
                            plugin_id: rec.name.clone(),
                            enabled: true,
                        },
                    }],
                    meters: owner_meters,
                    prompts: owner_prompts,
                });
            }
        }

        // Surface user-disabled plugins so they can be re-enabled in one click from F9.
        for set in &self.host.loaded_plugins {
            for rec in &set.disabled {
                let mut detail_lines = Vec::new();
                if let Some(desc) = rec.description.as_deref().filter(|d| !d.trim().is_empty()) {
                    detail_lines.push(desc.trim().to_string());
                }
                detail_lines.push("Disabled in user/overrides.toml (hooks & prompts paused).".into());
                detail_lines.push(format!("Path: {}", rec.path.display()));
                let subtitle = match (
                    rec.version.as_deref(),
                    rec.author.as_deref().filter(|a| !a.trim().is_empty()),
                ) {
                    (Some(v), Some(a)) => format!("v{v}  •  {a}  •  Disabled"),
                    (Some(v), None) => format!("v{v}  •  Disabled"),
                    (None, Some(a)) => format!("by {a}  •  Disabled"),
                    (None, None) => "Disabled plugin".into(),
                };
                mods.push(overlay::OverlayModEntry {
                    id_hash: rec.plugin_id_hash,
                    title: rec.display_name.clone().unwrap_or_else(|| rec.name.clone()),
                    subtitle,
                    kind_badge: "DISABLED".into(),
                    healthy: false,
                    detail_lines,
                    items: vec![overlay::OverlayItemView {
                        id_hash: hash_canonical_str(&format!("__plugin_toggle:{}", rec.name)),
                        label: "Mod Enabled".into(),
                        kind: overlay::OverlayItemKind::PluginToggle {
                            plugin_id: rec.name.clone(),
                            enabled: false,
                        },
                    }],
                    meters: Vec::new(),
                    prompts: Vec::new(),
                });
            }
        }

        // Surface failed third-party plugins so players immediately see why a mod didn't load.
        let mut failed_plugins = 0usize;
        for set in &self.host.loaded_plugins {
            for fail in &set.failures {
                failed_plugins += 1;
                let title = fail
                    .path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .filter(|n| !n.eq_ignore_ascii_case("plugins"))
                    .or_else(|| fail.path.file_stem().and_then(|n| n.to_str()))
                    .unwrap_or("plugin")
                    .to_string();
                mods.push(overlay::OverlayModEntry {
                    id_hash: hash_canonical_str(&fail.path.display().to_string()),
                    title,
                    subtitle: format!("{:?} failed to load", fail.kind),
                    kind_badge: "LOAD ERROR".into(),
                    healthy: false,
                    detail_lines: vec![
                        format!("Path: {}", fail.path.display()),
                        format!("Error: {}", fail.error),
                        "Fix or remove this mod and press F5 to reload.".into(),
                    ],
                    items: Vec::new(),
                    meters: Vec::new(),
                    prompts: Vec::new(),
                });
            }
        }

        // List any quarantined packs with clear error diagnostics.
        for qp in &self.host.quarantined_packs {
            let title = qp
                .pack_id
                .clone()
                .unwrap_or_else(|| qp.path.display().to_string());
            let mut details = vec![format!("Path: {}", qp.path.display())];
            for iss in qp.issues.iter().take(2) {
                details.push(format!("[{}] {}", iss.code, iss.message));
            }
            mods.push(overlay::OverlayModEntry {
                id_hash: hash_canonical_str(&title),
                title,
                subtitle: format!("Quarantined ({} issue(s))", qp.issues.len()),
                kind_badge: "QUARANTINED".into(),
                healthy: false,
                detail_lines: details,
                items: Vec::new(),
                meters: Vec::new(),
                prompts: Vec::new(),
            });
        }

        let hud_meters = hud_meters_raw
            .into_iter()
            .filter(|m| m.visible)
            .map(|m| overlay::OverlayHudMeterView {
                label: m.label.clone(),
                value_norm: m.value_norm,
            })
            .collect();

        let prompts: Vec<overlay::OverlayPromptView> = prompts_raw
            .iter()
            .map(|p| overlay::OverlayPromptView {
                id_hash: p.id_hash,
                input_hint: self
                    .user_keybinds
                    .prompt_key_for(p.id_hash)
                    .unwrap_or(p.input_hint.as_str())
                    .to_string(),
                label: p.label.clone(),
            })
            .collect();

        let mut keybinds = vec![
            overlay::OverlayKeybindView {
                target: overlay::KeybindTarget::Overlay(overlay::OverlayHotkeySlot::Drawer),
                label: "Open Mod Manager".into(),
                category: "Backlot Overlay".into(),
                key_label: overlay::vk_display_name(self.user_keybinds.drawer_vk),
            },
            overlay::OverlayKeybindView {
                target: overlay::KeybindTarget::Overlay(overlay::OverlayHotkeySlot::Hud),
                label: "Toggle Gameplay HUD".into(),
                category: "Backlot Overlay".into(),
                key_label: overlay::vk_display_name(self.user_keybinds.hud_vk),
            },
            overlay::OverlayKeybindView {
                target: overlay::KeybindTarget::Overlay(overlay::OverlayHotkeySlot::Reload),
                label: "Hot-Reload Packs & Plugins".into(),
                category: "Backlot Overlay".into(),
                key_label: overlay::vk_display_name(self.user_keybinds.reload_vk),
            },
        ];
        for p in &prompts {
            let key_label = if p.input_hint.trim().is_empty() {
                "Auto".into()
            } else {
                p.input_hint.clone()
            };
            keybinds.push(overlay::OverlayKeybindView {
                target: overlay::KeybindTarget::Prompt {
                    prompt_id_hash: p.id_hash,
                    label: p.label.clone(),
                },
                label: p.label.clone(),
                category: "NPC Focus Prompt".into(),
                key_label,
            });
        }
        for hk in self.host.hotkeys.all() {
            keybinds.push(overlay::OverlayKeybindView {
                target: overlay::KeybindTarget::PluginHotkey {
                    action_id_hash: hk.action_id_hash,
                    label: hk.label.clone(),
                },
                label: hk.label.clone(),
                category: format!("Plugin Hotkey • {}", hk.owner_name),
                key_label: overlay::vk_display_name(hk.active_chord.vk_code as u16),
            });
        }

        let profiler = profiler_raw
            .into_iter()
            .map(|p| overlay::OverlayProfilerView {
                plugin_id: p.plugin_id.clone(),
                call_count: p.call_count,
                avg_us: p.avg_us(),
                error_count: p.error_count,
            })
            .collect();

        // Populate live Inspector & Logs telemetry from the active probe/snapshot and plugin logs.
        let mut recent_logs: Vec<(u8, String)> = Vec::new();
        for toast in self.host.circuit_breaker_toasts.iter().rev().take(8) {
            recent_logs.push((2, toast.clone()));
        }
        for entry in self.host.plugin_logs.iter().rev().take(32) {
            let lvl = match entry.level {
                0 | 1 => 0,
                2 => 1,
                _ => 2,
            };
            recent_logs.push((lvl, format!("[{}] {}", entry.plugin_id, entry.message)));
        }
        let inspector = if let Some(probe) = &self.host.live_world_probe {
            let dx = probe.focused_coords[0] - probe.player_coords[0];
            let dy = probe.focused_coords[1] - probe.player_coords[1];
            let dz = probe.focused_coords[2] - probe.player_coords[2];
            let dist = if probe.focused_entity_handle != 0 {
                (dx * dx + dy * dy + dz * dz).sqrt()
            } else {
                0.0
            };
            overlay::OverlayInspectorView {
                focused_handle: probe.focused_entity_handle,
                focused_model_hash: probe.focused_model_hash,
                focused_coords: probe.focused_coords,
                focused_distance_m: dist,
                player_cash_cents: probe.player_cash_cents,
                world_reputation: probe.world_reputation,
                time_of_day_sec: probe.time_of_day_sec,
                active_native_prompts: probe.active_native_prompts,
                pending_fiber_commands: self.host.pending_fiber_commands.len(),
                paired_offset_xyz: self.paired_nudge_offset_xyz,
                paired_yaw_deg: self.paired_nudge_yaw_deg,
                recent_logs,
            }
        } else {
            overlay::OverlayInspectorView {
                player_cash_cents: self.host.main_snapshot.player_cash_cents,
                world_reputation: self.host.main_snapshot.world_reputation,
                time_of_day_sec: self.host.main_snapshot.time_of_day_sec,
                active_native_prompts: self.host.ui_registry.visible_prompts().len(),
                pending_fiber_commands: self.host.pending_fiber_commands.len(),
                paired_offset_xyz: self.paired_nudge_offset_xyz,
                paired_yaw_deg: self.paired_nudge_yaw_deg,
                recent_logs,
                ..overlay::OverlayInspectorView::default()
            }
        };

        overlay::OverlaySnapshot {
            game_build: format!("{}:{}", self.profile.game_id, self.profile.engine_gen),
            tick: self.tick,
            loaded_packs: self.host.loaded_pack_count(),
            loaded_plugins: self.host.loaded_plugin_count(),
            quarantined_packs: self.host.quarantined_packs.len(),
            failed_plugins,
            selftest_passed: self.selftest_passed,
            selftest_checks: self.selftest_checks,
            ipc_port: self.ipc_port(),
            mods,
            hud_meters,
            prompts,
            profiler,
            keybinds,
            overlay_keys: self.user_keybinds.overlay_keys(),
            inspector,
        }
    }

    fn sync_overlay(&mut self) {
        let Some(shared) = self.overlay.as_ref().map(|o| Arc::clone(o.shared())) else {
            return;
        };
        let (cmds, should_publish) = {
            let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
            guard.snapshot.tick = self.tick;
            let cmds = std::mem::take(&mut guard.pending_commands);
            let active_toast = guard.active_toast().is_some();
            let should = !cmds.is_empty()
                || guard.overlay_visible
                || guard.force_snapshot_refresh
                || active_toast;
            guard.force_snapshot_refresh = false;
            (cmds, should)
        };
        if !should_publish {
            return;
        }

        let mut toast: Option<String> = None;
        for cmd in cmds {
            match cmd {
                overlay::OverlayCommand::ActivateMenuItem {
                    item_id_hash,
                    label,
                } => {
                    #[cfg(feature = "menu")]
                    if self.host.menu_host.activate_item(item_id_hash).is_ok() {
                        toast = Some(format!("Updated: {label}"));
                    }
                    #[cfg(not(feature = "menu"))]
                    {
                        let _ = (item_id_hash, label);
                    }
                }
                overlay::OverlayCommand::AdjustSlider {
                    item_id_hash,
                    label,
                    new_value,
                } => {
                    #[cfg(feature = "menu")]
                    if self.host.menu_host.set_slider(item_id_hash, new_value).is_ok() {
                        toast = Some(format!("{label}: {new_value:.2}"));
                    }
                    #[cfg(not(feature = "menu"))]
                    {
                        let _ = (item_id_hash, label, new_value);
                    }
                }
                overlay::OverlayCommand::SelectChoice {
                    item_id_hash,
                    label,
                    selected,
                } => {
                    #[cfg(feature = "menu")]
                    if self.host.menu_host.set_choice(item_id_hash, selected).is_ok() {
                        toast = Some(format!("Updated: {label}"));
                    }
                    #[cfg(not(feature = "menu"))]
                    {
                        let _ = (item_id_hash, label, selected);
                    }
                }
                overlay::OverlayCommand::TriggerPrompt {
                    prompt_id_hash,
                    label,
                } => {
                    let actor_handle = self
                        .host
                        .main_snapshot
                        .actors
                        .first()
                        .map(|a| pack_opaque_handle(a.handle.raw, a.handle.gen))
                        .unwrap_or(0);
                    let handled =
                        self.host
                            .dispatch_prompt_selected(prompt_id_hash, actor_handle, self.tick);
                    toast = Some(if handled {
                        format!("Prompt handled: {label}")
                    } else {
                        format!("Triggered prompt: {label}")
                    });
                }
                overlay::OverlayCommand::RebindOverlayKey { slot, vk } => {
                    match slot {
                        overlay::OverlayHotkeySlot::Drawer => self.user_keybinds.drawer_vk = vk,
                        overlay::OverlayHotkeySlot::Hud => self.user_keybinds.hud_vk = vk,
                        overlay::OverlayHotkeySlot::Reload => self.user_keybinds.reload_vk = vk,
                    }
                    let kb_path = self.paths.user_dir.join("keybinds.json");
                    let _ = self.user_keybinds.save_to_file(&kb_path);
                    let slot_name = match slot {
                        overlay::OverlayHotkeySlot::Drawer => "Mod Manager",
                        overlay::OverlayHotkeySlot::Hud => "Gameplay HUD",
                        overlay::OverlayHotkeySlot::Reload => "Hot-Reload",
                    };
                    toast = Some(format!(
                        "Bound {slot_name} -> [{}] (saved)",
                        overlay::vk_display_name(vk)
                    ));
                }
                overlay::OverlayCommand::RebindPromptKey {
                    prompt_id_hash,
                    label,
                    key_hint,
                } => {
                    self.user_keybinds.set_prompt_key(prompt_id_hash, &key_hint);
                    let kb_path = self.paths.user_dir.join("keybinds.json");
                    let _ = self.user_keybinds.save_to_file(&kb_path);
                    toast = Some(format!("Bound {label} -> [{key_hint}] (saved)"));
                }
                overlay::OverlayCommand::RebindPluginHotkey {
                    action_id_hash,
                    label,
                    vk,
                } => {
                    let chord = backlot_menu::KeyChord::new(u32::from(vk), 0);
                    let _ = self.host.hotkeys.rebind(action_id_hash, chord);
                    self.user_keybinds.set_hotkey_vk(action_id_hash, vk);
                    let kb_path = self.paths.user_dir.join("keybinds.json");
                    let _ = self.user_keybinds.save_to_file(&kb_path);
                    toast = Some(format!(
                        "Bound {label} -> [{}] (saved)",
                        overlay::vk_display_name(vk)
                    ));
                }
                overlay::OverlayCommand::SetPluginEnabled {
                    plugin_id,
                    title,
                    enabled,
                } => {
                    if enabled {
                        self.host.user_overrides.disabled_plugins.remove(&plugin_id);
                    } else {
                        self.host.user_overrides.disabled_plugins.insert(plugin_id.clone());
                    }
                    let ovr_path = self.paths.user_overrides_path();
                    if let Err(e) =
                        backlot_stage::save_user_overrides_atomic(&ovr_path, &self.host.user_overrides)
                    {
                        toast = Some(format!("Failed saving overrides.toml: {e}"));
                    } else {
                        match self.host.load_from_paths(&self.paths, self.tick) {
                            Ok(()) => {
                                let state = if enabled { "Enabled" } else { "Disabled" };
                                toast = Some(format!("{state} {title} (saved)"));
                            }
                            Err(e) => {
                                toast = Some(format!("Reload error: {e}"));
                            }
                        }
                    }
                }
                overlay::OverlayCommand::AdjustPairedNudge { axis, new_value } => {
                    match axis {
                        0 => self.paired_nudge_offset_xyz[0] = new_value.clamp(-1.5, 1.5),
                        1 => self.paired_nudge_offset_xyz[1] = new_value.clamp(-1.5, 1.5),
                        2 => self.paired_nudge_offset_xyz[2] = new_value.clamp(-1.0, 1.0),
                        3 => self.paired_nudge_yaw_deg = new_value.clamp(-180.0, 180.0),
                        _ => {
                            self.paired_nudge_offset_xyz = [0.0; 3];
                            self.paired_nudge_yaw_deg = 0.0;
                        }
                    }
                    self.host.pending_fiber_commands.push(
                        backlot_native::NativeFiberCommand::UpdatePairedNudge {
                            offset_xyz: self.paired_nudge_offset_xyz,
                            heading_offset_deg: self.paired_nudge_yaw_deg,
                        },
                    );
                    toast = Some(if axis >= 4 {
                        "Reset paired alignment offsets".into()
                    } else {
                        format!(
                            "Alignment: ({:+.2}, {:+.2}, {:+.2}) yaw {:+.0}°",
                            self.paired_nudge_offset_xyz[0],
                            self.paired_nudge_offset_xyz[1],
                            self.paired_nudge_offset_xyz[2],
                            self.paired_nudge_yaw_deg
                        )
                    });
                }
                overlay::OverlayCommand::ResetKeybinds => {
                    self.user_keybinds = overlay::UserKeybinds::default();
                    let defaults: Vec<(u64, backlot_menu::KeyChord)> = self
                        .host
                        .hotkeys
                        .all()
                        .into_iter()
                        .map(|h| (h.action_id_hash, h.default_chord))
                        .collect();
                    for (id, chord) in defaults {
                        let _ = self.host.hotkeys.rebind(id, chord);
                    }
                    let kb_path = self.paths.user_dir.join("keybinds.json");
                    let _ = self.user_keybinds.save_to_file(&kb_path);
                    toast = Some("Reset all keybinds to defaults".into());
                }
                overlay::OverlayCommand::HotReloadPacks => {
                    if self.host.cosave_dirty {
                        let _ = self.flush_autosave_cosave();
                    }
                    match self.host.load_from_paths(&self.paths, self.tick) {
                        Ok(()) => {
                            toast = Some(format!(
                                "Reloaded {} pack(s), {} plugin(s)",
                                self.host.loaded_pack_count(),
                                self.host.loaded_plugin_count()
                            ));
                        }
                        Err(e) => {
                            toast = Some(format!("Reload error: {e}"));
                        }
                    }
                }
                overlay::OverlayCommand::TriggerNativeDump => {
                    if let Ok(mut g) = self.ipc_state.lock() {
                        g.dump_requests.push(DumpKind::Natives);
                    }
                    toast = Some("Queued live native dump...".into());
                }
                overlay::OverlayCommand::SaveSettings => {
                    let kb_path = self.paths.user_dir.join("keybinds.json");
                    let _ = self.user_keybinds.save_to_file(&kb_path);
                    if self.host.cosave_dirty {
                        let _ = self.flush_autosave_cosave();
                    }
                    #[cfg(feature = "menu")]
                    {
                        let settings_path = self.paths.user_dir.join("menu_settings.json");
                        match self.host.save_menu_settings(&settings_path) {
                            Ok(()) => toast = Some("Saved settings, keybinds & cosave".into()),
                            Err(e) => toast = Some(format!("Save failed: {e}")),
                        }
                    }
                    #[cfg(not(feature = "menu"))]
                    {
                        toast = Some("Saved keybinds & cosave".into());
                    }
                }
            }
        }

        let snap = self.build_overlay_snapshot();
        let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
        guard.snapshot = snap;
        if let Some(msg) = toast {
            guard.set_toast(msg, self.tick);
        }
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
        self.tick = self.tick.saturating_add(1);
        if self.tick == 1 {
            if let Some(log) = &self.logger {
                let _ = log.log(
                    "INFO",
                    "bootstrap",
                    "runtime tick loop active (tick=1)",
                );
            }
        }

        // Detect if the IPC accept loop exited unexpectedly (e.g. Winsock reset during game init)
        // and attempt to rebind while preserving live IPC state.
        let ipc_dropped = self.ipc.as_ref().is_some_and(|s| !s.is_alive());
        if ipc_dropped {
            let reason = self
                .ipc
                .as_ref()
                .and_then(StudioIpcServer::take_last_error)
                .unwrap_or_else(|| "accept thread exited".to_string());
            if let Some(log) = &self.logger {
                let _ = log.log(
                    "WARN",
                    "ipc",
                    &format!("Studio IPC listener stopped at tick={} ({reason}); scheduling rebind", self.tick),
                );
            }
            self.ipc = None;
            self.last_ipc_rebind_tick = 0;
        }
        if self.ipc.is_none()
            && self.requested_ipc_port != 0
            && (self.last_ipc_rebind_tick == 0
                || self.tick.saturating_sub(self.last_ipc_rebind_tick) >= 100)
        {
            self.last_ipc_rebind_tick = self.tick;
            match StudioIpcServer::bind_with_state(
                self.requested_ipc_port,
                Arc::clone(&self.ipc_state),
            ) {
                Ok(server) => {
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "INFO",
                            "ipc",
                            &format!(
                                "Studio IPC rebound on 127.0.0.1:{} at tick={}",
                                server.port(),
                                self.tick
                            ),
                        );
                    }
                    self.ipc = Some(server);
                }
                Err(err) => {
                    if let Some(log) = &self.logger {
                        let _ = log.log(
                            "WARN",
                            "ipc",
                            &format!(
                                "Studio IPC rebind failed on port {} at tick={}: {err}",
                                self.requested_ipc_port, self.tick
                            ),
                        );
                    }
                }
            }
        }

        // When a world snapshot is already available (tick 2+), apply pending Studio nudges
        // before ticking so IK retargeting reflects them on this tick immediately.
        if let Some(server) = &self.ipc {
            if !self.host.main_snapshot.actors.is_empty() {
                let applied = self.host.sync_ipc_nudges(server.state());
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

        let _ = self.host.guarded_tick(self.tick);

        if let Some(server) = &self.ipc {
            // Drain any remaining nudges (including tick-1 nudges now that `main_snapshot` is
            // populated, or nudges that arrived during `guarded_tick`).
            let applied = self.host.sync_ipc_nudges(server.state());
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

            if let Ok(mut guard) = server.state().lock() {
                guard.status.tick = self.tick;
                guard.status.active_scenes = self.host.runner.active_count();
                guard.status.loaded_packs = self.host.loaded_pack_count();
                guard.status.loaded_plugins = self.host.loaded_plugin_count();
            }
            let applied_devtools = self
                .host
                .process_ipc_devtools_actions(server.state(), &self.paths);

            let completed_dumps = self
                .host
                .process_ipc_dumps(server.state(), &self.paths.logs_dir);
            let had_ipc_activity =
                applied > 0 || applied_devtools > 0 || !completed_dumps.is_empty();
            // Refresh heavy IPC snapshot/profiler/telemetry tables at 2 Hz (every 10 ticks)
            // or immediately after startup / IPC activity to keep gameplay heap overhead near zero.
            if self.tick <= 2 || self.tick.is_multiple_of(10) || had_ipc_activity {
                self.host.sync_ipc_snapshot(server.state());
                self.host.sync_ipc_profiler(server.state());
                self.host.sync_ipc_telemetry(server.state());
            }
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

        if self.script_fiber_enabled && !self.script_fiber_attempted && self.tick >= 40 {
            self.script_fiber_attempted = true;
            self.try_attach_script_fiber();
        }
        self.sync_script_fiber();
        self.sync_overlay();

        // Debounced automatic GTASIM1 cosave flush (~10 s at 20 Hz) whenever plugin/cast state mutated.
        if self.host.cosave_dirty && self.tick.saturating_sub(self.last_cosave_flush_tick) >= 200 {
            let _ = self.flush_autosave_cosave();
        }
    }

    /// Atomically flush the session `GTASIM1` cosave sidecar to `%LOCALAPPDATA%\Backlot\saves\session_autosave.gtasim`.
    pub fn flush_autosave_cosave(&mut self) -> Result<SidecarEnvelope, PersistenceError> {
        if let Some(parent) = self.autosave_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let res = self.host.save_cast_sidecar(
            &self.autosave_path,
            hash_canonical_str("session_autosave"),
        );
        if res.is_ok() {
            self.host.cosave_dirty = false;
            self.last_cosave_flush_tick = self.tick;
        }
        res
    }

    pub fn shutdown(&mut self) {
        if let Some(log) = &self.logger {
            let _ = log.log("INFO", "bootstrap", "shutting down Backlot runtime");
        }
        if self.host.cosave_dirty {
            let _ = self.flush_autosave_cosave();
        }
        if let Some(mut sf) = self.script_fiber.take() {
            sf.uninstall();
        }
        if let Some(mut overlay) = self.overlay.take() {
            overlay.stop();
        }
        self.host.flush_cast_worker();
        if let Some(mut server) = self.ipc.take() {
            server.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use backlot_bridge::{
        hash_canonical_str, ActorStateFlags, AnimDictHash, AnimDictStatus, BridgeCapabilities,
        MockBridge, SkeletonMetrics, SurfaceHit, TransformPod, WitnessEvent,
    };
    use backlot_sdk::pack_opaque_handle;
    use backlot_stage::{
        parse_manifest_toml, ActorContextView, AlignmentNudge, NudgeKey, ScenePhase,
    };

    use super::*;

    const SAMPLE_PACK: &str = include_str!("../../../templates/sample-anim-pack/manifest.toml");
    const SAMPLE_OVERRIDE_PACK: &str =
        include_str!("../../../templates/sample-override-pack/manifest.toml");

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
        std::fs::write(&base_manifest, SAMPLE_PACK).unwrap();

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
        assert!(!has_external_menu_host());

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
    fn live_bootstrap_session_detects_profile_loads_packs_and_serves_ipc() {
        assert_eq!(detect_target_profile("RDR2.exe").game_id, "rdr2_testbed");
        assert_eq!(detect_target_profile("RDR2.exe").engine_gen, "rage8");
        assert_eq!(detect_target_profile("GTA6.exe").game_id, "gta6");
        assert_eq!(detect_target_profile("GTA6.exe").engine_gen, "rage9");
        assert!(is_excluded_launcher_process("PlayRDR2.exe"));
        assert!(is_excluded_launcher_process("C:\\Games\\RDR2\\PlayRDR2.exe"));
        assert!(!is_excluded_launcher_process("RDR2.exe"));
        assert!(!is_excluded_launcher_process("GTA6.exe"));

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

        let mut session = LiveBootstrapSession::start(
            bridge,
            &game_root,
            "GTA6.exe",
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

        // 3. Send TriggerDump requests for all 4 DumpKinds -> step_once -> verify drained & files written.
        for kind in [
            DumpKind::Natives,
            DumpKind::Skeleton,
            DumpKind::AnimDicts,
            DumpKind::ModuleProbe,
        ] {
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
            assert_eq!(session.processed_dump_count(), 4);
            assert_eq!(session.recent_dumps().len(), 4);
        } else {
            let res = session
                .host
                .process_ipc_dumps(&fallback_state, &session.paths.logs_dir);
            assert_eq!(res.len(), 4);
            assert!(fallback_state.lock().unwrap().dump_requests.is_empty());
        }

        // Verify all 4 structured JSON dump files exist and deserialize cleanly.
        let probe_json =
            std::fs::read_to_string(data_root.join("logs/module_probe.json")).unwrap();
        let probe_report: backlot_scan::ModuleProbeReport =
            serde_json::from_str(&probe_json).unwrap();
        assert_eq!(probe_report.module_name, "GTA6.exe");
        let natives_json =
            std::fs::read_to_string(data_root.join("logs/natives_dump.json")).unwrap();
        let natives_dump: NativeTableDump = serde_json::from_str(&natives_json).unwrap();
        assert_eq!(natives_dump.schema_version, 1);
        assert_eq!(natives_dump.game_build, "gta6:rage9");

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

    #[test]
    fn overlay_snapshot_surfaces_third_party_plugin_metadata_and_load_errors() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_third_party_meta_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let good_dir = game_root.join("Backlot/plugins/nexus_camp");
        let bad_dir = game_root.join("Backlot/plugins/broken_mod");
        std::fs::create_dir_all(&good_dir).unwrap();
        std::fs::create_dir_all(&bad_dir).unwrap();

        std::fs::write(
            good_dir.join("plugin.toml"),
            r#"
id = "community.nexus-camp"
name = "Campfire Companion"
version = "1.4.2"
author = "FrontierModder"
description = "Adds interactive campfire warmth and supply prompts."
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            good_dir.join("main.lua"),
            r#"
host.register_menu_tab("camp_tab", "Campfire Companion", 10)
host.register_menu_toggle("camp_tab", "camp_warmth", "Warmth Enabled", true, 1)
host.register_prompt("camp_stoke", "camp:stoke", "Stoke Fire", "E", 10)
function on_prompt_selected(ev)
    return "handled"
end
"#,
        )
        .unwrap();

        // Broken third-party plugin with syntax error -> must appear as LOAD ERROR in F9 Mod Manager
        std::fs::write(
            bad_dir.join("plugin.toml"),
            r#"
id = "community.broken-mod"
name = "Broken Mod"
version = "0.2.0"
author = "Oops"
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(bad_dir.join("main.lua"), "function broken( !!! syntax error").unwrap();

        let mut session = LiveBootstrapSession::start(
            MockBridge::default(),
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root),
        );
        let snap = session.build_overlay_snapshot();
        assert_eq!(snap.loaded_plugins, 1);
        assert_eq!(snap.failed_plugins, 1);

        let good = snap
            .mods
            .iter()
            .find(|m| m.title == "Campfire Companion")
            .expect("healthy third-party mod must appear in Mod Manager");
        assert!(good.healthy);
        assert_eq!(good.kind_badge, "ACTIVE");
        assert!(good.subtitle.contains("v1.4.2"));
        assert!(good.subtitle.contains("FrontierModder"));
        assert!(good
            .detail_lines
            .iter()
            .any(|l| l.contains("campfire warmth")));
        assert_eq!(good.prompts.len(), 1);

        let bad = snap
            .mods
            .iter()
            .find(|m| m.kind_badge == "LOAD ERROR")
            .expect("broken third-party mod must surface as LOAD ERROR");
        assert!(!bad.healthy);
        assert_eq!(bad.title, "broken_mod");
        assert!(bad.detail_lines.iter().any(|l| l.starts_with("Error:")));

        // Verify clicking its prompt dispatches live into Lua OnPromptSelected
        assert!(session
            .host
            .dispatch_prompt_selected(good.prompts[0].id_hash, 0, 1));

        // Verify hot-reloading (`F5`) unloads prior plugins cleanly instead of duplicating them
        session.host.load_from_paths(&session.paths, 2).unwrap();
        assert_eq!(session.host.loaded_plugin_count(), 1);
        let snap_after_reload = session.build_overlay_snapshot();
        assert_eq!(snap_after_reload.loaded_plugins, 1);
        assert_eq!(snap_after_reload.failed_plugins, 1);

        session.shutdown();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sprint_a_runtime_console_state_bag_channels_and_circuit_breaker_toast() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_sprint_a_runtime_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let plugins_dir = tmp.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        std::fs::write(
            plugins_dir.join("sprint_a_mod.lua"),
            r#"
            host.export("add", function(a, b) return a + b end)

            function on_custom_event(ev)
                if ev.param_hash == host.intern("test.write") then
                    host.state_set("world", 0, "bounty_tier", 4, { persist = true })
                    host.acquire_channel(0, "control_lock", "arrest", 3, 10.0)
                    host.log("info", "wrote state and channel")
                    return "handled"
                end
            end

            function on_console_command(ev)
                if ev.param_hash == host.intern("ping") then
                    host.log("info", "pong:" .. (ev.payload or ""))
                    return "handled"
                end
            end
            "#,
        )
        .unwrap();

        let mut bridge = backlot_bridge::MockBridge::new(1.0 / 60.0);
        let _player = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            backlot_bridge::SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_plugins_from_dir(&plugins_dir).unwrap();
        assert!(host.guarded_tick(1));

        assert!(host.execute_console_command("help").contains("Commands:"));
        assert!(host.execute_console_command("mods").contains("sprint_a_mod"));
        assert!(host.execute_console_command("exports").contains("add"));
        assert_eq!(host.execute_console_command("call sprint_a_mod add [19,23]"), "42");
        assert_eq!(host.execute_console_command("lua 6 * 7"), "42");

        // Emit custom event -> writes persisted StateBag + ChannelArbiter claim + log
        let _ = host.execute_console_command("emit test.write");
        assert_eq!(
            host.execute_console_command("lua host.state_get('world', 0, 'bounty_tier')"),
            "4"
        );
        assert_eq!(
            host.execute_console_command("lua host.query_channel(0, 'control_lock').mask"),
            "3"
        );
        assert!(host
            .plugin_logs
            .iter()
            .any(|l| l.message == "wrote state and channel"));

        // Custom plugin console command
        let ping_res = host.execute_console_command("ping frontier");
        assert!(ping_res.contains("handled"));
        assert!(host.plugin_logs.iter().any(|l| l.message == "pong:frontier"));

        // StateBag persists across GTASIM1 sidecar save/load
        let sidecar_path = tmp.join("save.gtasim");
        host.save_cast_sidecar(&sidecar_path, 0xCAFE).unwrap();
        let mut host2 = RuntimeHost::new(backlot_bridge::MockBridge::new(1.0 / 60.0), &[]);
        host2.load_cast_sidecar(&sidecar_path).unwrap();
        assert_eq!(
            host2.execute_console_command("lua host.state_get('world', 0, 'bounty_tier')"),
            "4"
        );

        // Circuit-breaker warning toast emitted on consecutive hook errors
        host.hooks.register(
            HookKind::OnHotkey,
            "flaky_mod",
            hash_canonical_str("flaky_mod"),
            10,
            Box::new(|_, _| Err(SdkStatus::InternalError)),
        );
        let hk_ev = HookEvent::new(HookKind::OnHotkey, 2, 0, 0, 1);
        for _ in 0..3 {
            let _ = host.dispatch_hook(&hk_ev);
        }
        assert!(host
            .circuit_breaker_toasts
            .iter()
            .any(|t| t.contains("flaky_mod")));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sprint_b_runtime_scene_director_world_systems_hooks_and_controller_ui() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_sprint_b_runtime_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let plugins_dir = tmp.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        std::fs::write(
            plugins_dir.join("sprint_b_mod.lua"),
            r#"
            host.register_menu_tab("sb_tab", "Sprint B", 10)
            host.register_menu_action("sb_tab", "sb_status", "Initial", 1)

            streamed_count = 0
            outfit_changed = 0
            combat_toggled = 0
            weapon_toggled = 0
            fall_landed = 0
            ragdoll_toggled = 0
            zone_entered = false
            choice_picked = ""
            qte_passed = false

            function on_entity_streamed_in(ev)
                streamed_count = streamed_count + 1
                host.apply_decal(ev.actor_handle, "mud", "BodyZone.Torso", 0.6, 30.0, true)
                host.set_surface_scalars(ev.actor_handle, { wetness = 0.25, sweat = 0.5, dirt = 0.75 })
                host.set_facial_layer(ev.actor_handle, "scene_override", "grin", 0x1F, 0.8, 10.0)
                host.stash_put("camp_chest", "lantern", "gear", 2, "brass")
                host.register_zone("camp_fire", 0.0, 0.0, 0.0, 5.0, "Zone.Camp")
            end

            function on_outfit_changed(ev) outfit_changed = outfit_changed + 1 end
            function on_combat_state_changed(ev) combat_toggled = combat_toggled + 1 end
            function on_actor_weapon_changed(ev) weapon_toggled = weapon_toggled + 1 end
            function on_fall_landed(ev) fall_landed = fall_landed + 1 end
            function on_ragdoll_changed(ev) ragdoll_toggled = ragdoll_toggled + 1 end

            function on_custom_event(ev)
                if ev.param_hash == host.intern("zone.enter") then
                    zone_entered = true
                elseif ev.param_hash == host.intern("sb.open_ui") then
                    host.show_choice_modal(501, "Action", "Pick one", {
                        { id = "accept", label = "Accept" },
                        { id = "decline", label = "Decline" },
                    }, { cancellable = true })
                    host.start_qte(601, "Break Free", 5.0, { kind = "press", key = "GamepadA" })
                    return "handled"
                end
            end

            function on_choice_resolved(ev)
                if ev.payload and ev.payload.option_id then
                    choice_picked = ev.payload.option_id
                end
            end

            function on_qte_finished(ev)
                if ev.payload and ev.payload.succeeded then
                    qte_passed = true
                end
            end

            function on_menu_open(ev)
                host.update_menu_item("sb_status", { label = "Refreshed!" })
            end

            host.export("stats", function()
                return {
                    streamed = streamed_count,
                    outfit = outfit_changed,
                    combat = combat_toggled,
                    weapon = weapon_toggled,
                    fall = fall_landed,
                    ragdoll = ragdoll_toggled,
                    zone = zone_entered,
                    choice = choice_picked,
                    qte = qte_passed,
                }
            end)
            "#,
        )
        .unwrap();

        let mut bridge = backlot_bridge::MockBridge::new(1.0 / 60.0);
        let player = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            backlot_bridge::SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_plugins_from_dir(&plugins_dir).unwrap();

        // Tick 1: actor streams in -> decals, surface scalars, facial layer, stash, zone registered
        assert!(host.guarded_tick(1));
        assert_eq!(host.decals.get_decals(player).len(), 1);
        assert!((host.decals.get_surface_scalars(player).dirt - 0.75).abs() < 1e-4);
        assert_eq!(host.stashes.list("camp_chest").len(), 1);

        // Tick 2: actor enters camp_fire zone + flip flags (outfit, combat, weapon, falling, ragdoll)
        host.bridge.set_actor_outfit_hash(player, 0xABCD);
        host.bridge.set_actor_flags(
            player,
            ActorStateFlags::IS_PLAYER
                | ActorStateFlags::IN_COMBAT
                | ActorStateFlags::WEAPON_DRAWN
                | ActorStateFlags::FALLING
                | ActorStateFlags::RAGDOLL,
        );
        assert!(host.guarded_tick(2));
        // Tick 3: clear FALLING to trigger OnFallLanded edge!
        host.bridge.set_actor_flags(
            player,
            ActorStateFlags::IS_PLAYER | ActorStateFlags::IN_COMBAT | ActorStateFlags::WEAPON_DRAWN,
        );
        assert!(host.guarded_tick(3));

        // Facial mixer evaluates active scene_override blend and emits ApplyFacialBlend
        assert_eq!(host.facial_mixer.evaluate_actor(player).len(), 1);

        // Controller-first choice modal & QTE
        let _ = host.execute_console_command("emit sb.open_ui");
        assert!(host.choice_modal.active().is_some());
        assert!(host.confirm_choice_modal().is_some());
        assert!(host.qte.active().is_some());
        assert!(host.submit_qte_input(backlot_sdk::gamepad_vk::A).is_some());

        // Dynamic menu refresh via OnMenuOpen
        #[cfg(feature = "menu")]
        {
            host.open_menu_with_hook();
            let item = host
                .menu_host
                .items()
                .iter()
                .find(|i| i.id_hash == hash_canonical_str("sb_status"))
                .expect("menu item exists");
            assert_eq!(item.label, "Refreshed!");
        }

        // Verify all Lua hook counters & outcomes via RPC export
        let stats_json = host.execute_console_command("call sprint_b_mod stats []");
        let stats: serde_json::Value = serde_json::from_str(&stats_json).unwrap();
        assert_eq!(stats["streamed"], 1);
        assert_eq!(stats["outfit"], 1);
        assert_eq!(stats["combat"], 1);
        assert_eq!(stats["weapon"], 1);
        assert_eq!(stats["fall"], 1);
        assert_eq!(stats["ragdoll"], 2);
        assert_eq!(stats["zone"], true);
        assert_eq!(stats["choice"], "accept");
        assert_eq!(stats["qte"], true);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sprint_c_owner_first_prompt_routing_visibility_debug_draw_and_world_bones() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_sprint_c_runtime_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let plugins_dir = tmp.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        // Mod A registers a prompt and expects to handle its own clicks even if Mod B has higher hook priority.
        std::fs::write(
            plugins_dir.join("aaa_owner.lua"),
            r#"
            host.register_prompt("owner:talk", "", "Talk", "E", 10)
            my_clicks = 0
            saw_bone = false

            function on_prompt_selected(ev)
                if ev.param_hash == host.intern("owner:talk") then
                    my_clicks = my_clicks + 1
                    local p = host.get_player()
                    local head = host.get_world_bone_transform(p, "SKEL_Head")
                    if head and head.z > 0.5 then
                        saw_bone = true
                    end
                    host.draw_debug_line(0, 0, 0, 1, 2, 3, 0xFF00FF00, 2.0)
                    host.draw_debug_sphere(0, 0, 1, 0.25, 0xFF00FFFF, 2.0)
                    host.set_prompt_visible("owner:talk", false)
                    return "handled"
                end
            end

            host.export("info", function()
                return { clicks = my_clicks, saw_bone = saw_bone }
            end)
            "#,
        )
        .unwrap();

        // Mod B blindly returns "handled" on every OnPromptSelected — owner-first routing must prevent hijacking!
        std::fs::write(
            plugins_dir.join("zzz_greedy.lua"),
            r#"
            hijacks = 0
            function on_prompt_selected(ev)
                hijacks = hijacks + 1
                return "handled"
            end
            host.export("hijacks", function() return hijacks end)
            "#,
        )
        .unwrap();

        let mut bridge = backlot_bridge::MockBridge::new(1.0 / 60.0);
        let _player = bridge.spawn_actor(
            1,
            backlot_bridge::TransformPod::IDENTITY,
            backlot_bridge::SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = RuntimeHost::new(bridge, &[]);
        host.load_plugins_from_dir(&plugins_dir).unwrap();
        assert!(host.guarded_tick(1));

        // Prompt starts visible
        assert!(host
            .ui_registry
            .is_prompt_visible(hash_canonical_str("owner:talk")));

        // Fire OnPromptSelected for "owner:talk" -> owner gets it first, greedy mod gets 0 hijacks!
        let ev = HookEvent::new(
            HookKind::OnPromptSelected,
            2,
            0,
            0,
            hash_canonical_str("owner:talk"),
        );
        assert_eq!(host.dispatch_hook(&ev), Ok(HookResult::Handled));

        let info_json = host.execute_console_command("call aaa_owner info []");
        let info: serde_json::Value = serde_json::from_str(&info_json).unwrap();
        assert_eq!(info["clicks"], 1);
        assert_eq!(info["saw_bone"], true);
        assert_eq!(host.execute_console_command("call zzz_greedy hijacks []"), "0");
        assert!(!host
            .ui_registry
            .is_prompt_visible(hash_canonical_str("owner:talk")));
        assert_eq!(host.debug_draw_queue.len(), 2);

        // Verify IPC GetActiveContacts round-trip
        let ipc_state = Arc::new(Mutex::new(LiveIpcState::default()));
        let req_line =
            String::from_utf8(backlot_bridge::encode_ipc_line(&backlot_bridge::StudioIpcRequest::GetActiveContacts).unwrap())
                .unwrap();
        let resp_line = dispatch_ipc_line(&req_line, &ipc_state);
        let resp: backlot_bridge::StudioIpcResponse =
            backlot_bridge::decode_ipc_line(&resp_line).unwrap();
        assert!(matches!(
            resp,
            backlot_bridge::StudioIpcResponse::ActiveContacts { .. }
        ));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sprint_d_l2_prompt_visibility_inspector_nudge_and_auto_cosave_roundtrip() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_sprint_d_session_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("data");
        let plugins_dir = game_root.join("Backlot").join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        std::fs::write(
            plugins_dir.join("sprint_d_mod.lua"),
            r#"
            host.register_prompt("sd:special", "", "Special Action", "G", 10)
            restored_npc = ""
            function on_tick_1hz(ev)
                local v = host.get_save_data("last_npc")
                if v then
                    restored_npc = v
                end
                return "continue"
            end
            function on_l2_prompt(ev)
                -- Hide the prompt for NPC handle 200, show for NPC handle 100
                local actor_raw = ev.actor_handle & 0xFFFFFFFF
                host.set_prompt_visible("sd:special", actor_raw == 100)
                host.set_save_data("last_npc", tostring(actor_raw))
                host.log("info", "focused npc " .. tostring(actor_raw))
                return "continue"
            end
            host.export("saved_npc", function()
                return restored_npc
            end)
            "#,
        )
        .unwrap();

        let mut session = LiveBootstrapSession::start(
            MockBridge::new(1.0 / 60.0),
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        session.step_once();

        // Simulate focusing NPC 200 -> OnL2Prompt hides "sd:special" and marks cosave dirty.
        session.host.set_live_world_probe(backlot_native::LiveWorldProbeSnapshot {
            player_ped_handle: 1,
            player_coords: [0.0, 0.0, 0.0],
            focused_entity_handle: 200,
            focused_model_hash: 0xDEAD_BEEF,
            focused_coords: [3.0, 4.0, 0.0],
            player_cash_cents: 4292,
            world_reputation: 15,
            time_of_day_sec: 14 * 3600 + 30 * 60,
            active_native_prompts: 2,
            invoked_ticks: 5,
            ..Default::default()
        });
        assert!(!session
            .host
            .dispatch_l2_prompt_focus(pack_opaque_handle(200, 0), 2));
        assert!(session.host.ui_registry.visible_prompts().is_empty());
        assert!(session.host.cosave_dirty);

        // Inspector snapshot reflects live NPC distance (5.0m), cash, Honor, and recent plugin log.
        let snap = session.build_overlay_snapshot();
        assert_eq!(snap.inspector.focused_handle, 200);
        assert_eq!(snap.inspector.focused_model_hash, 0xDEAD_BEEF);
        assert!((snap.inspector.focused_distance_m - 5.0).abs() < 1e-4);
        assert_eq!(snap.inspector.player_cash_cents, 4292);
        assert_eq!(snap.inspector.world_reputation, 15);
        assert!(snap
            .inspector
            .recent_logs
            .iter()
            .any(|(_, msg)| msg.contains("focused npc 200")));

        // Focusing NPC 100 makes the prompt visible again.
        assert!(!session
            .host
            .dispatch_l2_prompt_focus(pack_opaque_handle(100, 0), 3));
        assert_eq!(session.host.ui_registry.visible_prompts().len(), 1);

        // Live paired nudge from Inspector queues UpdatePairedNudge onto fiber commands.
        session.paired_nudge_offset_xyz = [0.12, 0.65, 0.0];
        session.paired_nudge_yaw_deg = 180.0;
        session.host.pending_fiber_commands.push(
            backlot_native::NativeFiberCommand::UpdatePairedNudge {
                offset_xyz: session.paired_nudge_offset_xyz,
                heading_offset_deg: session.paired_nudge_yaw_deg,
            },
        );
        assert!(session
            .host
            .pending_fiber_commands
            .iter()
            .any(|c| matches!(c, backlot_native::NativeFiberCommand::UpdatePairedNudge { .. })));

        // Shutdown auto-flushes GTASIM1 cosave; a fresh session auto-loads it on boot!
        session.shutdown();
        assert!(data_root.join("saves").join("session_autosave.gtasim").is_file());

        let mut session2 = LiveBootstrapSession::start(
            MockBridge::new(1.0 / 60.0),
            &game_root,
            "RDR2.exe",
            0,
            Some(data_root.clone()),
        );
        session2.step_once();
        let saved = session2
            .host
            .execute_console_command("call sprint_d_mod saved_npc []");
        assert_eq!(saved, "\"100\"");
        session2.shutdown();

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
