use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use backlot_bridge::{
    decode_ipc_line, encode_ipc_line,
    ipc::{
        LiveBootSelfTestSummary, LiveLogEntry, LiveNativeArg, LiveNativeCallResult,
        LiveNativeTraceEntry, LivePerfSummary, LiveSkeletonInspectResult, LiveStreamingSnapshot,
        LiveTelemetryPayload,
    },
    DumpKind, LivePluginProfileEntry, LiveSessionStatus, LiveStructDiffEntry, LiveWorldSummary,
    StudioIpcRequest, StudioIpcResponse, MAX_IPC_LINE_BYTES,
};

pub type PendingNativeCall = (
    String,
    Vec<LiveNativeArg>,
    std::sync::mpsc::SyncSender<LiveNativeCallResult>,
);

pub type PendingSkeletonInspect = (
    u32,
    Option<bool>,
    std::sync::mpsc::SyncSender<LiveSkeletonInspectResult>,
);

/// Queued `ExportRigCalibration` request `(actor_raw, prop_models, reply)` drained on the live
/// script fiber (`GameBridge::export_rig_calibration`).
pub type PendingRigCalibration = (
    u32,
    Vec<String>,
    std::sync::mpsc::SyncSender<Result<backlot_bridge::RigCalibration, String>>,
);

/// Queued `SetActorCustomBody` request `(actor_handle, bmesh_path, hide_vanilla, cutaway_mode, reply)`
/// drained on the live runtime tick.
pub type PendingCustomBodySet = (
    u64,
    Option<String>,
    bool,
    bool,
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Queued `StartScene` request `(scene_id, actor_handles, reply)`.
pub type PendingSceneStart = (
    String,
    Vec<u32>,
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Queued `StopScene` request `(scene_id, reply)`.
pub type PendingSceneStop = (
    Option<u64>,
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Queued `DirectTouchGrab` request `(scene_id, actor_handle, bone_name, target_world, stiffness_scale, release, reply)`.
pub type PendingDirectTouchGrab = (
    Option<u64>,
    u32,
    String,
    [f32; 3],
    Option<f32>,
    bool,
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Queued `DirectTouchImpulse` request `(scene_id, actor_handle, bone_name, impulse_ns, reply)`.
pub type PendingDirectTouchImpulse = (
    Option<u64>,
    u32,
    String,
    [f32; 3],
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Queued `XpbdTether` request `(scene_id, tether_id, actor_handle, bone_name, anchor_world, max_length_m, compliance, remove, reply)`.
pub type PendingXpbdTether = (
    Option<u64>,
    u64,
    u32,
    String,
    [f32; 3],
    f32,
    f32,
    bool,
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Queued `PoseComposer` request handled by `RuntimeHost::apply_pose_composer_ipc`.
#[derive(Debug, Clone)]
pub struct PendingPoseComposer {
    pub action: String,
    pub clip_id: Option<String>,
    pub pack_id: Option<String>,
    pub fps: Option<u16>,
    pub looping: Option<bool>,
    pub time_sec: Option<f32>,
    pub out_dir: Option<String>,
    pub roles: Vec<String>,
    pub reply: std::sync::mpsc::SyncSender<StudioIpcResponse>,
}

/// Queued `SetPreExprTestPose` request `(actor_raw, bones, additive, clear, reply)`.
pub type PendingPreExprTestPose = (
    u32,
    Vec<backlot_bridge::PreExprTestBone>,
    bool,
    bool,
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Queued `TestActor` request `(action, preset, outfit_preset, distance_m, reply)`.
pub type PendingTestActor = (
    String,
    Option<String>,
    Option<i32>,
    Option<f32>,
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Queued `ResetBenchStage` request `(anchor_pos, anchor_heading_deg, reply)`.
pub type PendingBenchStageReset = (
    Option<[f32; 3]>,
    Option<f32>,
    std::sync::mpsc::SyncSender<StudioIpcResponse>,
);

/// Handler invoked by `StudioIpcRequest::ReloadCore`.
pub type CoreReloadHandler = Arc<dyn Fn(Option<String>) -> Result<String, String> + Send + Sync>;

#[derive(Clone)]
struct CoreReloadCallback(CoreReloadHandler);

impl core::fmt::Debug for CoreReloadCallback {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("CoreReloadCallback(..)")
    }
}

/// Per-connection socket read/write timeout (accepted sockets are forced back to blocking mode).
pub const IPC_CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct LiveIpcState {
    pub(crate) process_gate: Option<&'static backlot_bridge::SafetyGate>,
    pub(crate) pose_capture: Option<crate::pose_capture::CaptureWindow>,
    pub(crate) missed_capture_tick: Arc<AtomicU64>,
    pub status: LiveSessionStatus,
    pub snapshot: LiveWorldSummary,
    pub nudges: BTreeMap<String, (f32, f32)>,
    pub dump_requests: Vec<DumpKind>,
    pub profiler: Vec<LivePluginProfileEntry>,
    pub telemetry: LiveTelemetryPayload,
    pub boot_selftest: LiveBootSelfTestSummary,
    pub perf_summary: LivePerfSummary,
    pub recent_logs: Vec<LiveLogEntry>,
    pub latest_log_seq: u64,
    pub streaming_stats: LiveStreamingSnapshot,
    pub native_traces: Vec<LiveNativeTraceEntry>,
    pub pending_jumps: Vec<(u64, String, u8)>,
    pub pending_hot_reload: bool,
    pub pending_garments: Vec<(u64, u8, u8)>,
    /// What the live backend can do right now, published by the runtime. `None` until the
    /// runtime has published once; requests are then queued without a capability check.
    pub live_capabilities: Option<backlot_bridge::CapabilitySet>,
    core_reload_handler: Option<CoreReloadCallback>,
    pub pending_native_calls: Vec<PendingNativeCall>,
    pub pending_skeleton_inspects: Vec<PendingSkeletonInspect>,
    pub pending_rig_calibrations: Vec<PendingRigCalibration>,
    pub pending_custom_bodies: Vec<PendingCustomBodySet>,
    pub pending_scene_starts: Vec<PendingSceneStart>,
    pub pending_scene_stops: Vec<PendingSceneStop>,
    pub pending_direct_touch_grabs: Vec<PendingDirectTouchGrab>,
    pub pending_direct_touch_impulses: Vec<PendingDirectTouchImpulse>,
    pub pending_xpbd_tethers: Vec<PendingXpbdTether>,
    pub pending_pose_composers: Vec<PendingPoseComposer>,
    pub pending_pre_expr_test_poses: Vec<PendingPreExprTestPose>,
    pub pending_test_actors: Vec<PendingTestActor>,
    pub pending_bench_stage_resets: Vec<PendingBenchStageReset>,
    pub pending_injected_keys: Vec<u32>,
    pub struct_probe_snapshots: BTreeMap<String, (u64, Vec<u8>)>,
    pub mock_probe_memory: BTreeMap<u64, Vec<u8>>,
}

impl LiveIpcState {
    /// Include a final failed publication even if the client stops before
    /// another sample can arrive. The fiber never waits on the client.
    pub(crate) fn reconcile_capture(&mut self) -> u64 {
        let tick = self.missed_capture_tick.load(Ordering::Acquire);
        if let Some(window) = &mut self.pose_capture {
            window.missed_through(tick);
        }
        tick.max(self.status.tick)
    }
}

/// Localhost-only NDJSON IPC server attaching **Backlot Live Studio** to a live session.
#[derive(Debug)]
pub struct StudioIpcServer {
    port: u16,
    missed_capture_tick: Arc<AtomicU64>,
    shutdown: Arc<AtomicBool>,
    state: Arc<Mutex<LiveIpcState>>,
    thread: Option<JoinHandle<()>>,
}

fn is_transient_client_accept_err(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::BrokenPipe
    )
}

impl StudioIpcServer {
    pub fn bind(port: u16) -> std::io::Result<Self> {
        backlot_native::ensure_winsock_initialized();
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let actual_port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;

        let shutdown = Arc::new(AtomicBool::new(false));
        let initial = LiveIpcState::default();
        let missed_capture_tick = Arc::clone(&initial.missed_capture_tick);
        let state = Arc::new(Mutex::new(initial));
        let sh = Arc::clone(&shutdown);
        let st = Arc::clone(&state);

        let handle = thread::spawn(move || {
            let mut active_listener = Some(listener);
            while !sh.load(Ordering::Acquire) {
                if let Some(ref l) = active_listener {
                    match l.accept() {
                        Ok((stream, _)) => {
                            let _ = handle_client(stream, &st);
                        }
                        Err(ref e) if is_transient_client_accept_err(e) => {
                            thread::sleep(Duration::from_millis(15));
                        }
                        Err(_) => {
                            // Never exit the IPC thread silently (e.g. if the host game cycles
                            // Winsock / WSACleanup during startup): drop and rebind below.
                            active_listener = None;
                            thread::sleep(Duration::from_millis(250));
                        }
                    }
                } else {
                    backlot_native::ensure_winsock_initialized();
                    match TcpListener::bind(("127.0.0.1", actual_port))
                        .and_then(|l| l.set_nonblocking(true).map(|()| l))
                    {
                        Ok(l) => {
                            active_listener = Some(l);
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_millis(250));
                        }
                    }
                }
            }
        });

        Ok(Self {
            port: actual_port,
            missed_capture_tick,
            shutdown,
            state,
            thread: Some(handle),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn state(&self) -> &Arc<Mutex<LiveIpcState>> {
        &self.state
    }

    pub(crate) fn missed_capture(&self, tick: u64) {
        self.missed_capture_tick.store(tick, Ordering::Release);
    }

    pub fn set_core_reload_handler(&self, handler: CoreReloadHandler) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.core_reload_handler = Some(CoreReloadCallback(handler));
    }

    pub fn stop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for StudioIpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle_client(mut stream: TcpStream, state: &Arc<Mutex<LiveIpcState>>) -> std::io::Result<()> {
    // On Windows, sockets returned by `accept()` on a non-blocking listener inherit
    // `FIONBIO = 1`. A non-blocking accepted stream makes `read_line` fail immediately with
    // `WouldBlock` when the client's request bytes have not arrived yet, dropping the socket
    // and surfacing as `ECONNRESET` (10054) on the client. Force blocking mode first.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(IPC_CLIENT_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IPC_CLIENT_IO_TIMEOUT));
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Ok(());
    }
    if n > MAX_IPC_LINE_BYTES {
        let err = encode_ipc_line(&StudioIpcResponse::Error {
            message: "request exceeds MAX_IPC_LINE_BYTES".into(),
        })
        .unwrap_or_default();
        let _ = stream.write_all(&err);
        return Ok(());
    }
    let encoded = dispatch_ipc_line(&line, state);
    stream.write_all(encoded.as_bytes())?;
    Ok(())
}

/// Process a single NDJSON `StudioIpcRequest` line against `state` and return an encoded
/// NDJSON `StudioIpcResponse` line (also usable directly in-memory without sockets).
pub fn dispatch_ipc_line(line: &str, state: &Arc<Mutex<LiveIpcState>>) -> String {
    let mut resp = match decode_ipc_line::<StudioIpcRequest>(line) {
        Ok(req) => process_request(req, state),
        Err(e) => StudioIpcResponse::Error {
            message: format!("invalid IPC request: {e}"),
        },
    };
    // Encode on the server thread after releasing the state lock. Only
    // advance through records actually returned, including the NDJSON newline.
    loop {
        let mut out = serde_json::to_string(&resp).unwrap_or_else(|_| {
            "{\"kind\":\"error\",\"message\":\"ipc serialization error\"}".into()
        });
        out.push('\n');
        let StudioIpcResponse::PoseCapturePage(page) = &mut resp else {
            return out;
        };
        if out.len() <= MAX_IPC_LINE_BYTES {
            return out;
        }
        page.attempts.truncate(page.attempts.len() / 2);
        let Some(last) = page.attempts.last() else {
            return "{\"kind\":\"error\",\"message\":\"pose capture page exceeds IPC limit\"}\n".into();
        };
        page.next_cursor = last.trace_seq;
    }
}

/// Canonical dump filename inside the session `logs/` directory for each [`DumpKind`].
pub fn dump_filename(kind: DumpKind) -> &'static str {
    match kind {
        DumpKind::Natives => "natives_dump.json",
        DumpKind::Skeleton => "skeleton_dump.json",
        DumpKind::AnimDicts => "anim_dicts_dump.json",
        DumpKind::Anchors => "anchors_dump.json",
        DumpKind::Databinding => "databinding_dump.json",
        DumpKind::Events => "events_dump.json",
    }
}

fn log_level_rank(level: &str) -> u8 {
    match level.trim().to_ascii_uppercase().as_str() {
        "TRACE" => 0,
        "DEBUG" => 1,
        "INFO" => 2,
        "WARN" | "WARNING" => 3,
        "ERROR" | "ERR" => 4,
        _ => 2,
    }
}

fn process_request(req: StudioIpcRequest, state: &Arc<Mutex<LiveIpcState>>) -> StudioIpcResponse {
    let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
    // A stopped fiber cannot publish a status transition. Consult the same
    // atomic proof as hook readers before exposing safety or serving capture.
    if guard.status.single_player_safe && guard.process_gate.is_some_and(|gate| !gate.is_confirmed()) {
        guard.status.single_player_safe = false;
        guard.reconcile_capture();
        if let Some(window) = &mut guard.pose_capture {
            window.stop(backlot_bridge::pose_capture::CaptureStop::Safety);
        }
    }
    match req {
        StudioIpcRequest::Ping => StudioIpcResponse::Pong { version: 1 },
        StudioIpcRequest::GetStatus => StudioIpcResponse::Status(guard.status.clone()),
        StudioIpcRequest::GetLiveSnapshot => StudioIpcResponse::LiveSnapshot(guard.snapshot.clone()),
        StudioIpcRequest::StartPoseCapture { plan } => {
            if !guard.status.attached || !guard.status.single_player_safe {
                return StudioIpcResponse::Error {
                    message: "pose capture requires a confirmed single-player session".into(),
                };
            }
            let tick = guard.reconcile_capture();
            crate::pose_capture::CaptureWindow::start(&mut guard.pose_capture, *plan, tick)
        }
        StudioIpcRequest::ReadPoseCapture {
            capture_id,
            after_seq,
        } => {
            guard.reconcile_capture();
            crate::pose_capture::CaptureWindow::page(
                &mut guard.pose_capture,
                capture_id,
                after_seq,
                false,
            )
        }
        StudioIpcRequest::StopPoseCapture { capture_id } => {
            guard.reconcile_capture();
            crate::pose_capture::CaptureWindow::page(&mut guard.pose_capture, capture_id, 0, true)
        }
        StudioIpcRequest::CancelPoseCapture {
            capture_id,
            plan,
            core_generation,
            core_loaded_unix_ms,
        } => {
            // Check ownership and transition under the same lock. A restart
            // can assign a different collector the same small capture ID.
            if core_generation != guard.status.core_generation
                || core_loaded_unix_ms != guard.status.core_loaded_unix_ms
                || guard.pose_capture.as_ref().and_then(|w| w.active_plan()).as_deref() != Some(&plan)
            {
                return StudioIpcResponse::Error {
                    message: "pose capture ownership changed".into(),
                };
            }
            guard.reconcile_capture();
            crate::pose_capture::CaptureWindow::page(&mut guard.pose_capture, capture_id, 0, true)
        }
        StudioIpcRequest::GetProfilerStats => StudioIpcResponse::ProfilerStats {
            entries: guard.profiler.clone(),
        },
        StudioIpcRequest::SetNudge {
            scene_id,
            dy_mm,
            dz_mm,
        } => {
            guard.nudges.insert(scene_id.clone(), (dy_mm, dz_mm));
            StudioIpcResponse::NudgeAck {
                scene_id,
                dy_mm,
                dz_mm,
            }
        }
        StudioIpcRequest::TriggerDump { kind } => {
            guard.dump_requests.push(kind);
            let output_path = format!("logs/{}", dump_filename(kind));
            StudioIpcResponse::DumpQueued {
                dump: kind,
                output_path,
            }
        }
        StudioIpcRequest::GetLiveTelemetry => StudioIpcResponse::LiveTelemetry(guard.telemetry.clone()),
        StudioIpcRequest::JumpToNode {
            scene_id,
            node_id,
            match_mode,
        } => {
            guard.pending_jumps.push((scene_id, node_id.clone(), match_mode));
            StudioIpcResponse::ActionAck {
                ok: true,
                message: format!("queued jump to node '{node_id}' on scene {scene_id}"),
            }
        }
        StudioIpcRequest::HotReloadPacks => {
            guard.pending_hot_reload = true;
            StudioIpcResponse::ActionAck {
                ok: true,
                message: "queued pack hot-reload".into(),
            }
        }
        StudioIpcRequest::SetGarmentState {
            actor_raw,
            slot,
            state: garment_state,
        } => {
            // The synchronous answer for a queued op is the capability check at enqueue time.
            if guard
                .live_capabilities
                .is_some_and(|caps| !caps.contains(backlot_bridge::Capability::GarmentState))
            {
                return StudioIpcResponse::ActionAck {
                    ok: false,
                    message: format!(
                        "unsupported: the live backend has no '{}' capability right now; \
                         nothing was queued",
                        backlot_bridge::Capability::GarmentState.name()
                    ),
                };
            }
            guard.pending_garments.push((actor_raw, slot, garment_state));
            StudioIpcResponse::ActionAck {
                ok: true,
                message: format!(
                    "queued garment slot={slot} state={garment_state} for actor {actor_raw}"
                ),
            }
        }
        StudioIpcRequest::GetBootSelfTest => {
            StudioIpcResponse::BootSelfTest(guard.boot_selftest.clone())
        }
        StudioIpcRequest::StructProbeCapture {
            label,
            base_addr,
            len,
        } => {
            let clamped_len = len.clamp(1, 64 * 1024);
            if label.is_empty() || base_addr == 0 {
                return StudioIpcResponse::Error {
                    message: "StructProbeCapture requires non-empty label and non-zero base_addr"
                        .into(),
                };
            }
            let mock_captured = guard.mock_probe_memory.get(&base_addr).map(|mock_bytes| {
                let take = mock_bytes.len().min(clamped_len);
                mock_bytes[..take].to_vec()
            });
            // Release mutex BEFORE any 64 KiB process memory read so the 60 Hz script fiber never
            // contends with OS memory probes.
            drop(guard);
            #[cfg(target_os = "windows")]
            let captured = mock_captured.or_else(|| {
                let mut buf = vec![0u8; clamped_len];
                crate::diagnostics::win32::try_read_process_bytes(base_addr as usize, &mut buf)
                    .then_some(buf)
            });
            #[cfg(not(target_os = "windows"))]
            let captured = mock_captured;
            match captured {
                Some(bytes) => {
                    let byte_len = bytes.len();
                    let mut reacquired = state.lock().unwrap_or_else(|p| p.into_inner());
                    reacquired
                        .struct_probe_snapshots
                        .insert(label.clone(), (base_addr, bytes));
                    StudioIpcResponse::ActionAck {
                        ok: true,
                        message: format!(
                            "captured {byte_len} bytes at 0x{base_addr:x} as `{label}`"
                        ),
                    }
                }
                None => StudioIpcResponse::Error {
                    message: format!(
                        "failed to read {clamped_len} bytes at 0x{base_addr:x}"
                    ),
                },
            }
        }
        StudioIpcRequest::StructProbeDiff {
            before_label,
            after_label,
        } => {
            let Some((_, before)) = guard.struct_probe_snapshots.get(&before_label) else {
                return StudioIpcResponse::Error {
                    message: format!("unknown probe snapshot `{before_label}`"),
                };
            };
            let Some((_, after)) = guard.struct_probe_snapshots.get(&after_label) else {
                return StudioIpcResponse::Error {
                    message: format!("unknown probe snapshot `{after_label}`"),
                };
            };
            let diffs = backlot_scan::diff_struct_snapshots(before, after, 0)
                .into_iter()
                .map(|d| LiveStructDiffEntry {
                    offset: d.offset,
                    size: d.size,
                    before_u64: d.before_u64,
                    after_u64: d.after_u64,
                    before_f32: d.before_f32,
                    after_f32: d.after_f32,
                })
                .collect();
            StudioIpcResponse::StructProbeDiffResult { diffs }
        }
        StudioIpcRequest::GetPerfSummary => StudioIpcResponse::PerfSummary(guard.perf_summary.clone()),
        StudioIpcRequest::GetLiveLogs {
            after_seq,
            min_level,
            limit,
        } => {
            let max_entries = if limit == 0 { 64 } else { limit.clamp(1, 128) };
            let min_rank = min_level.as_deref().map(log_level_rank).unwrap_or(0);
            let mut entries: Vec<LiveLogEntry> = guard
                .recent_logs
                .iter()
                .filter(|e| e.seq > after_seq && log_level_rank(&e.level) >= min_rank)
                .cloned()
                .collect();
            if entries.len() > max_entries {
                entries.drain(..(entries.len() - max_entries));
            }
            StudioIpcResponse::LiveLogs {
                entries,
                latest_seq: guard.latest_log_seq,
            }
        }
        StudioIpcRequest::GetStreamingStats => {
            let mut snap = guard.streaming_stats.clone();
            snap.dicts.truncate(64);
            snap.quarantined_pack_ids.truncate(32);
            StudioIpcResponse::StreamingStats(snap)
        }
        StudioIpcRequest::CallNative { name_or_hash, args } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard
                .pending_native_calls
                .push((name_or_hash.clone(), args, tx));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(1500)) {
                Ok(result) => StudioIpcResponse::NativeCallResult(result),
                Err(_) => StudioIpcResponse::Error {
                    message: format!(
                        "timed out waiting for live script fiber to execute `{name_or_hash}`"
                    ),
                },
            }
        }
        StudioIpcRequest::CallNativeBatch { calls } => {
            if calls.len() > 32 {
                return StudioIpcResponse::Error {
                    message: format!(
                        "call_native_batch supports at most 32 calls (got {})",
                        calls.len()
                    ),
                };
            }
            if calls.is_empty() {
                return StudioIpcResponse::NativeCallBatchResult {
                    results: Vec::new(),
                };
            }
            let mut rxs = Vec::with_capacity(calls.len());
            for call in &calls {
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                guard
                    .pending_native_calls
                    .push((call.name_or_hash.clone(), call.args.clone(), tx));
                rxs.push((call.name_or_hash.clone(), rx));
            }
            drop(guard);
            let deadline = std::time::Instant::now() + Duration::from_millis(1500);
            let mut results = Vec::with_capacity(rxs.len());
            for (name_or_hash, rx) in rxs {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                match rx.recv_timeout(remaining) {
                    Ok(result) => results.push(result),
                    Err(_) => {
                        return StudioIpcResponse::Error {
                            message: format!(
                                "timed out waiting for live script fiber batch call `{name_or_hash}`"
                            ),
                        };
                    }
                }
            }
            StudioIpcResponse::NativeCallBatchResult { results }
        }
        StudioIpcRequest::GetNativeTrace { limit } => {
            let max_entries = if limit == 0 { 64 } else { limit.clamp(1, 256) };
            let skip = guard.native_traces.len().saturating_sub(max_entries);
            let entries = guard.native_traces.iter().skip(skip).cloned().collect();
            StudioIpcResponse::NativeTrace { entries }
        }
        StudioIpcRequest::InjectKey { vk } => {
            guard.pending_injected_keys.push(vk);
            StudioIpcResponse::ActionAck {
                ok: true,
                message: format!("queued virtual key 0x{vk:02X}"),
            }
        }
        StudioIpcRequest::InspectSkeleton {
            actor_raw,
            set_write_enabled,
        } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard
                .pending_skeleton_inspects
                .push((actor_raw, set_write_enabled, tx));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(1500)) {
                Ok(result) => StudioIpcResponse::SkeletonInspect(Box::new(result)),
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live script fiber to inspect skeleton".into(),
                },
            }
        }
        StudioIpcRequest::StartFrameCapture {
            out_dir,
            frame_count,
            fps,
            max_width,
        } => {
            drop(guard);
            let status =
                backlot_native::frame_capture::start_frame_capture(&out_dir, frame_count, fps, max_width);
            StudioIpcResponse::FrameCaptureStatus(status)
        }
        StudioIpcRequest::GetFrameCaptureStatus => {
            drop(guard);
            StudioIpcResponse::FrameCaptureStatus(backlot_native::frame_capture::frame_capture_status())
        }
        StudioIpcRequest::StopFrameCapture => {
            drop(guard);
            StudioIpcResponse::FrameCaptureStatus(backlot_native::frame_capture::stop_frame_capture())
        }
        StudioIpcRequest::ExportRigCalibration {
            actor_raw,
            prop_models,
        } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard
                .pending_rig_calibrations
                .push((actor_raw, prop_models, tx));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(3000)) {
                Ok(Ok(calibration)) => StudioIpcResponse::RigCalibration(Box::new(calibration)),
                Ok(Err(message)) => StudioIpcResponse::Error {
                    message: format!("rig calibration export failed: {message}"),
                },
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live script fiber to export rig calibration"
                        .into(),
                },
            }
        }
        StudioIpcRequest::SetActorCustomBody {
            actor_handle,
            bmesh_path,
            hide_vanilla,
            cutaway_mode,
        } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard.pending_custom_bodies.push((
                actor_handle,
                bmesh_path,
                hide_vanilla,
                cutaway_mode,
                tx,
            ));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live runtime to apply custom body mesh".into(),
                },
            }
        }
        StudioIpcRequest::StartScene {
            scene_id,
            actor_handles,
        } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard
                .pending_scene_starts
                .push((scene_id, actor_handles, tx));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live runtime to start scene".into(),
                },
            }
        }
        StudioIpcRequest::StopScene { scene_id } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard.pending_scene_stops.push((scene_id, tx));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live runtime to stop scene".into(),
                },
            }
        }
        StudioIpcRequest::DirectTouchGrab {
            scene_id,
            actor_handle,
            bone_name,
            target_world,
            stiffness_scale,
            release,
        } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard.pending_direct_touch_grabs.push((
                scene_id,
                actor_handle,
                bone_name,
                target_world,
                stiffness_scale,
                release,
                tx,
            ));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live runtime to apply direct-touch grab".into(),
                },
            }
        }
        StudioIpcRequest::DirectTouchImpulse {
            scene_id,
            actor_handle,
            bone_name,
            impulse_ns,
        } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard.pending_direct_touch_impulses.push((
                scene_id,
                actor_handle,
                bone_name,
                impulse_ns,
                tx,
            ));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live runtime to inject direct-touch impulse".into(),
                },
            }
        }
        StudioIpcRequest::XpbdTether {
            scene_id,
            tether_id,
            actor_handle,
            bone_name,
            anchor_world,
            max_length_m,
            compliance,
            remove,
        } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard.pending_xpbd_tethers.push((
                scene_id,
                tether_id,
                actor_handle,
                bone_name,
                anchor_world,
                max_length_m,
                compliance,
                remove,
                tx,
            ));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live runtime to update XPBD tether".into(),
                },
            }
        }
        StudioIpcRequest::PoseComposer {
            action,
            clip_id,
            pack_id,
            fps,
            looping,
            time_sec,
            out_dir,
            roles,
        } => {
            let norm_action = action.trim().to_ascii_lowercase();
            if !matches!(
                norm_action.as_str(),
                "start" | "stop" | "keyframe" | "delete_keyframe" | "scrub" | "export"
            ) {
                return StudioIpcResponse::ActionAck {
                    ok: false,
                    message: format!(
                        "unsupported PoseComposer action `{action}` (expected start|stop|keyframe|delete_keyframe|scrub|export)"
                    ),
                };
            }
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard.pending_pose_composers.push(PendingPoseComposer {
                action: norm_action,
                clip_id,
                pack_id,
                fps,
                looping,
                time_sec,
                out_dir,
                roles,
                reply: tx,
            });
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live runtime to apply PoseComposer action".into(),
                },
            }
        }
        StudioIpcRequest::SetPreExprTestPose {
            actor_raw,
            bones,
            additive,
            clear,
        } => {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard
                .pending_pre_expr_test_poses
                .push((actor_raw, bones, additive, clear, tx));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(1500)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live script fiber to apply pre-expression test pose".into(),
                },
            }
        }
        StudioIpcRequest::ReloadCore { source_dll_path } => {
            let handler = guard.core_reload_handler.clone();
            drop(guard);
            let Some(CoreReloadCallback(cb)) = handler else {
                return StudioIpcResponse::Error {
                    message: "hot-reload requires Backlot.asi shim host".into(),
                };
            };
            match cb(source_dll_path) {
                Ok(message) => StudioIpcResponse::ActionAck { ok: true, message },
                Err(message) => StudioIpcResponse::Error { message },
            }
        }
        StudioIpcRequest::TestActor {
            action,
            preset,
            outfit_preset,
            distance_m,
        } => {
            if !guard.status.attached || !guard.status.single_player_safe {
                return StudioIpcResponse::Error {
                    message: "test_actor requires a confirmed single-player session".into(),
                };
            }
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard
                .pending_test_actors
                .push((action, preset, outfit_preset, distance_m, tx));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live script fiber to advance test actor".into(),
                },
            }
        }
        StudioIpcRequest::ResetBenchStage {
            anchor_pos,
            anchor_heading_deg,
        } => {
            if !guard.status.attached || !guard.status.single_player_safe {
                return StudioIpcResponse::Error {
                    message: "reset_bench_stage requires a confirmed single-player session".into(),
                };
            }
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            guard
                .pending_bench_stage_resets
                .push((anchor_pos, anchor_heading_deg, tx));
            drop(guard);
            match rx.recv_timeout(Duration::from_millis(2000)) {
                Ok(resp) => resp,
                Err(_) => StudioIpcResponse::Error {
                    message: "timed out waiting for live script fiber to reset bench stage".into(),
                },
            }
        }
    }
}

/// Client helper connecting to a localhost `StudioIpcServer` for one request/response round-trip.
pub fn send_ipc_request(
    port: u16,
    req: &StudioIpcRequest,
    timeout: Duration,
) -> Result<StudioIpcResponse, String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream =
        TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let bytes = encode_ipc_line(req).map_err(|e| e.to_string())?;
    stream.write_all(&bytes).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    decode_ipc_line::<StudioIpcResponse>(&line).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::ipc::{LiveCorridorTelemetryEntry, LiveLeaseEntry};

    #[test]
    fn stale_monitor_heartbeat_revokes_ipc_status_without_a_fiber_tick() {
        static GATE: backlot_bridge::SafetyGate = backlot_bridge::SafetyGate::new(1);
        GATE.observe(backlot_bridge::SessionProbe::SinglePlayer, false);
        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        {
            let mut guard = state.lock().unwrap();
            guard.process_gate = Some(&GATE);
            guard.status.single_player_safe = true;
        }
        for _ in 0..=backlot_bridge::SafetyGate::MAX_PROBE_AGE {
            GATE.heartbeat();
        }
        assert!(matches!(process_request(StudioIpcRequest::GetStatus, &state),
            StudioIpcResponse::Status(status) if !status.single_player_safe));
    }

    #[test]
    fn ipc_devtools_requests_update_state_and_return_typed_responses() {
        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        {
            let mut g = state.lock().unwrap();
            g.telemetry = LiveTelemetryPayload {
                tick: 42,
                sim_time_sec: 0.7,
                corridors: vec![LiveCorridorTelemetryEntry {
                    scene_id: 7,
                    corridor_id: "main".into(),
                    depth_m: 0.12,
                    normalized_depth: 0.4,
                    radial_offset_m: [0.0, 0.0],
                    radial_strain: 0.05,
                    axial_velocity_mps: 0.2,
                    entry_contact: true,
                }],
                leases: vec![LiveLeaseEntry {
                    scene_id: 7,
                    actor_raw: 1,
                    actor_gen: 1,
                    role: "lead".into(),
                    lease_state: "Active".into(),
                    current_node: "loop_a".into(),
                }],
                layer_traces: Vec::new(),
            };
            g.boot_selftest = LiveBootSelfTestSummary {
                passed: true,
                total_checks: 6,
                failed_checks: 0,
                details: vec!["inertializer: PASS".into()],
            };
        }

        let telem_line = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::GetLiveTelemetry).unwrap(),
        )
        .unwrap();
        let telem_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&telem_line, &state)).unwrap();
        match telem_resp {
            StudioIpcResponse::LiveTelemetry(payload) => {
                assert_eq!(payload.tick, 42);
                assert_eq!(payload.corridors.len(), 1);
                assert_eq!(payload.leases.len(), 1);
            }
            other => panic!("unexpected response: {other:?}"),
        }

        let jump_line = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::JumpToNode {
                scene_id: 7,
                node_id: "peak_a".into(),
                match_mode: 1,
            })
            .unwrap(),
        )
        .unwrap();
        let jump_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&jump_line, &state)).unwrap();
        assert!(matches!(
            jump_resp,
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));

        let reload_line = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::HotReloadPacks).unwrap(),
        )
        .unwrap();
        let reload_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&reload_line, &state)).unwrap();
        assert!(matches!(
            reload_resp,
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));

        let garment_line = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::SetGarmentState {
                actor_raw: 99,
                slot: 2,
                state: 1,
            })
            .unwrap(),
        )
        .unwrap();
        let garment_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&garment_line, &state)).unwrap();
        assert!(matches!(
            garment_resp,
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));

        let boot_line = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::GetBootSelfTest).unwrap(),
        )
        .unwrap();
        let boot_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&boot_line, &state)).unwrap();
        match boot_resp {
            StudioIpcResponse::BootSelfTest(summary) => {
                assert!(summary.passed);
                assert_eq!(summary.total_checks, 6);
            }
            other => panic!("unexpected response: {other:?}"),
        }

        let g = state.lock().unwrap();
        assert_eq!(g.pending_jumps, vec![(7, "peak_a".to_string(), 1)]);
        assert!(g.pending_hot_reload);
        assert_eq!(g.pending_garments, vec![(99, 2, 1)]);
    }

    #[test]
    fn ipc_perf_logs_and_streaming_stay_bounded_and_roundtrip() {
        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        {
            let mut g = state.lock().unwrap();
            g.perf_summary = LivePerfSummary {
                tick: 55,
                total_ema_us: 900.0,
                budget_percent: 5.4,
                estimated_fps: 60.0,
                ..LivePerfSummary::default()
            };
            g.latest_log_seq = 3;
            g.recent_logs = vec![
                LiveLogEntry {
                    seq: 1,
                    ts_ms: 10,
                    level: "INFO".into(),
                    target: "boot".into(),
                    msg: "init".into(),
                },
                LiveLogEntry {
                    seq: 2,
                    ts_ms: 20,
                    level: "WARN".into(),
                    target: "packs".into(),
                    msg: "warning line".into(),
                },
                LiveLogEntry {
                    seq: 3,
                    ts_ms: 30,
                    level: "ERROR".into(),
                    target: "lua".into(),
                    msg: "error line".into(),
                },
            ];
            for i in 0..80 {
                g.streaming_stats.dicts.push(backlot_bridge::LiveStreamDictEntry {
                    dict_hash_hex: format!("0x{i:08x}"),
                    refcount: 1,
                    active_scene_pinned: true,
                    resident_in_snapshot: false,
                });
            }
        }

        let perf_req = String::from_utf8(encode_ipc_line(&StudioIpcRequest::GetPerfSummary).unwrap()).unwrap();
        let perf_resp: StudioIpcResponse = decode_ipc_line(&dispatch_ipc_line(&perf_req, &state)).unwrap();
        assert!(matches!(perf_resp, StudioIpcResponse::PerfSummary(p) if p.tick == 55));

        let logs_req = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::GetLiveLogs {
                after_seq: 1,
                min_level: Some("WARN".into()),
                limit: 10,
            })
            .unwrap(),
        )
        .unwrap();
        let logs_resp: StudioIpcResponse = decode_ipc_line(&dispatch_ipc_line(&logs_req, &state)).unwrap();
        match logs_resp {
            StudioIpcResponse::LiveLogs { entries, latest_seq } => {
                assert_eq!(latest_seq, 3);
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].seq, 2);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let stream_req = String::from_utf8(encode_ipc_line(&StudioIpcRequest::GetStreamingStats).unwrap()).unwrap();
        let stream_line = dispatch_ipc_line(&stream_req, &state);
        assert!(stream_line.len() < MAX_IPC_LINE_BYTES);
        let stream_resp: StudioIpcResponse = decode_ipc_line(&stream_line).unwrap();
        match stream_resp {
            StudioIpcResponse::StreamingStats(s) => assert_eq!(s.dicts.len(), 64),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn ipc_live_native_call_trace_and_inject_key_roundtrip() {
        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        {
            let mut g = state.lock().unwrap();
            g.native_traces.push(LiveNativeTraceEntry {
                seq: 1,
                tick: 10,
                op: "TASK_PLAY_ANIM".into(),
                detail: "ped=2 ok=true".into(),
                ok: true,
            });
        }

        let trace_req = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::GetNativeTrace { limit: 8 }).unwrap(),
        )
        .unwrap();
        let trace_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&trace_req, &state)).unwrap();
        assert!(matches!(
            trace_resp,
            StudioIpcResponse::NativeTrace { ref entries } if entries.len() == 1 && entries[0].op == "TASK_PLAY_ANIM"
        ));

        let key_req =
            String::from_utf8(encode_ipc_line(&StudioIpcRequest::InjectKey { vk: 0x76 }).unwrap())
                .unwrap();
        let key_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&key_req, &state)).unwrap();
        assert!(matches!(key_resp, StudioIpcResponse::ActionAck { ok: true, .. }));
        assert_eq!(state.lock().unwrap().pending_injected_keys, vec![0x76]);

        let worker_state = Arc::clone(&state);
        let handle = thread::spawn(move || {
            for _ in 0..100 {
                let pending = std::mem::take(&mut worker_state.lock().unwrap().pending_native_calls);
                if !pending.is_empty() {
                    for (name, _args, tx) in pending {
                        let _ = tx.send(LiveNativeCallResult {
                            ok: true,
                            native_name: name,
                            native_hash_hex: "0x096275889B8E0EE0".into(),
                            ret_i32: 42,
                            ret_raw: [42, 0, 0],
                            ..LiveNativeCallResult::default()
                        });
                    }
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });

        let call_req = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::CallNative {
                name_or_hash: "PLAYER_PED_ID".into(),
                args: Vec::new(),
            })
            .unwrap(),
        )
        .unwrap();
        let call_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&call_req, &state)).unwrap();
        handle.join().unwrap();
        assert!(matches!(
            call_resp,
            StudioIpcResponse::NativeCallResult(ref r) if r.ok && r.ret_i32 == 42
        ));
    }

    #[test]
    fn ipc_frame_capture_start_status_stop_roundtrip() {
        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        let dir = std::env::temp_dir().join(format!(
            "backlot_ipc_cap_test_{}",
            std::process::id()
        ));
        let start_req = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::StartFrameCapture {
                out_dir: dir.to_string_lossy().into_owned(),
                frame_count: 2,
                fps: 30,
                max_width: 640,
            })
            .unwrap(),
        )
        .unwrap();
        let start_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&start_req, &state)).unwrap();
        assert!(matches!(
            start_resp,
            StudioIpcResponse::FrameCaptureStatus(ref s) if s.active && !s.done && s.target_frames == 2
        ));

        let status_req = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::GetFrameCaptureStatus).unwrap(),
        )
        .unwrap();
        let status_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&status_req, &state)).unwrap();
        assert!(matches!(
            status_resp,
            StudioIpcResponse::FrameCaptureStatus(ref s) if s.active && s.target_frames == 2
        ));

        let stop_req =
            String::from_utf8(encode_ipc_line(&StudioIpcRequest::StopFrameCapture).unwrap())
                .unwrap();
        let stop_resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&stop_req, &state)).unwrap();
        assert!(matches!(
            stop_resp,
            StudioIpcResponse::FrameCaptureStatus(ref s) if !s.active && s.done
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ipc_tcp_50_rapid_sequential_requests_have_zero_connection_resets() {
        let mut server = StudioIpcServer::bind(0).expect("bind ephemeral localhost port");
        let port = server.port();
        let timeout = Duration::from_secs(5);
        let mut resets = 0usize;
        let mut failures = Vec::new();
        for i in 0..50u32 {
            // Every 5th request delays its payload after `connect` so the accepted socket is
            // serviced before any bytes arrive (the exact Windows inherited-`FIONBIO` failure).
            let result = if i % 5 == 4 {
                let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                TcpStream::connect_timeout(&addr, timeout)
                    .map_err(|e| e.to_string())
                    .and_then(|mut stream| {
                        let _ = stream.set_read_timeout(Some(timeout));
                        thread::sleep(Duration::from_millis(40));
                        let bytes = encode_ipc_line(&StudioIpcRequest::Ping).map_err(|e| e.to_string())?;
                        stream.write_all(&bytes).map_err(|e| e.to_string())?;
                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        reader.read_line(&mut line).map_err(|e| e.to_string())?;
                        decode_ipc_line::<StudioIpcResponse>(&line).map_err(|e| e.to_string())
                    })
            } else {
                send_ipc_request(port, &StudioIpcRequest::Ping, timeout)
            };
            match result {
                Ok(StudioIpcResponse::Pong { version: 1 }) => {}
                Ok(other) => failures.push(format!("#{i}: unexpected response {other:?}")),
                Err(e) => {
                    let lower = e.to_ascii_lowercase();
                    if lower.contains("reset") || lower.contains("10054") || lower.contains("aborted") {
                        resets += 1;
                    }
                    failures.push(format!("#{i}: {e}"));
                }
            }
        }
        server.stop();
        assert_eq!(resets, 0, "connection resets: {failures:?}");
        assert!(failures.is_empty(), "IPC failures: {failures:?}");
    }

    #[test]
    fn ipc_export_rig_calibration_routes_through_script_fiber_queue_over_tcp() {
        let mut server = StudioIpcServer::bind(0).expect("bind ephemeral localhost port");
        let port = server.port();
        let worker_state = Arc::clone(server.state());
        let worker = thread::spawn(move || {
            for _ in 0..400 {
                let pending =
                    std::mem::take(&mut worker_state.lock().unwrap().pending_rig_calibrations);
                if !pending.is_empty() {
                    for (actor_raw, prop_models, tx) in pending {
                        let calib = backlot_bridge::RigCalibration {
                            actor_handle: actor_raw,
                            engine_profile: "unit_test".into(),
                            prop_geometries: prop_models
                                .iter()
                                .map(|m| {
                                    backlot_bridge::PropGeometry::from_min_max(
                                        m.clone(),
                                        0,
                                        [-0.02, -0.02, -0.1],
                                        [0.02, 0.02, 0.12],
                                    )
                                })
                                .collect(),
                            ..backlot_bridge::RigCalibration::default()
                        };
                        let _ = tx.send(Ok(calib));
                    }
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });
        let resp = send_ipc_request(
            port,
            &StudioIpcRequest::ExportRigCalibration {
                actor_raw: 77,
                prop_models: vec!["p_bottle01x".into()],
            },
            Duration::from_secs(5),
        )
        .expect("rig calibration IPC round-trip");
        worker.join().unwrap();
        server.stop();
        match resp {
            StudioIpcResponse::RigCalibration(c) => {
                assert_eq!(c.actor_handle, 77);
                assert_eq!(c.engine_profile, "unit_test");
                assert_eq!(c.prop_geometries.len(), 1);
                assert!((c.prop_geometries[0].pivot_offset_local[2] - 0.01).abs() < 1e-5);
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Script-fiber errors propagate as typed IPC errors.
        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        let err_state = Arc::clone(&state);
        let err_worker = thread::spawn(move || {
            for _ in 0..400 {
                let pending = std::mem::take(&mut err_state.lock().unwrap().pending_rig_calibrations);
                if !pending.is_empty() {
                    for (_, _, tx) in pending {
                        let _ = tx.send(Err("no live skeleton".into()));
                    }
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });
        let req = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::ExportRigCalibration {
                actor_raw: 0,
                prop_models: Vec::new(),
            })
            .unwrap(),
        )
        .unwrap();
        let resp: StudioIpcResponse = decode_ipc_line(&dispatch_ipc_line(&req, &state)).unwrap();
        err_worker.join().unwrap();
        assert!(matches!(
            resp,
            StudioIpcResponse::Error { ref message } if message.contains("no live skeleton")
        ));
    }

    #[test]
    fn ipc_call_native_batch_drains_atomically_in_one_tick_order() {
        let mut server = StudioIpcServer::bind(0).expect("bind ephemeral localhost port");
        let port = server.port();
        let worker_state = Arc::clone(server.state());
        let worker = thread::spawn(move || {
            for _ in 0..400 {
                let pending = std::mem::take(&mut worker_state.lock().unwrap().pending_native_calls);
                if !pending.is_empty() {
                    assert_eq!(
                        pending.len(),
                        3,
                        "all 3 calls in CallNativeBatch must arrive atomically in one drain"
                    );
                    for (idx, (name, _args, tx)) in pending.into_iter().enumerate() {
                        let _ = tx.send(backlot_bridge::LiveNativeCallResult {
                            ok: true,
                            native_name: name,
                            native_hash_hex: format!("0x{idx:X}"),
                            ret_i32: (idx as i32) + 10,
                            ..Default::default()
                        });
                    }
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });
        let resp = send_ipc_request(
            port,
            &StudioIpcRequest::CallNativeBatch {
                calls: vec![
                    backlot_bridge::LiveNativeCallSpec {
                        name_or_hash: "GET_ENTITY_COORDS".into(),
                        args: vec![backlot_bridge::LiveNativeArg::Int(1)],
                    },
                    backlot_bridge::LiveNativeCallSpec {
                        name_or_hash: "GET_ENTITY_ROTATION".into(),
                        args: vec![backlot_bridge::LiveNativeArg::Int(1)],
                    },
                    backlot_bridge::LiveNativeCallSpec {
                        name_or_hash: "GET_PED_BONE_COORDS".into(),
                        args: vec![backlot_bridge::LiveNativeArg::Int(2)],
                    },
                ],
            },
            Duration::from_secs(5),
        )
        .expect("batch native IPC round-trip");
        worker.join().unwrap();
        server.stop();
        match resp {
            StudioIpcResponse::NativeCallBatchResult { results } => {
                assert_eq!(results.len(), 3);
                assert_eq!(results[0].native_name, "GET_ENTITY_COORDS");
                assert_eq!(results[0].ret_i32, 10);
                assert_eq!(results[1].native_name, "GET_ENTITY_ROTATION");
                assert_eq!(results[1].ret_i32, 11);
                assert_eq!(results[2].native_name, "GET_PED_BONE_COORDS");
                assert_eq!(results[2].ret_i32, 12);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn garment_state_request_is_refused_when_the_backend_cannot_do_it() {
        use backlot_bridge::{Capability, CapabilitySet};

        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        let line = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::SetGarmentState {
                actor_raw: 5,
                slot: 2,
                state: 1,
            })
            .unwrap(),
        )
        .unwrap();
        let send = || -> StudioIpcResponse {
            decode_ipc_line(&dispatch_ipc_line(&line, &state)).unwrap()
        };

        // Nothing published yet: queued without a capability check, as before.
        assert!(matches!(
            send(),
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));
        assert_eq!(state.lock().unwrap().pending_garments.len(), 1);

        // The runtime published a backend without garment state: refused, nothing queued.
        state.lock().unwrap().live_capabilities =
            Some(CapabilitySet::ALL.without(Capability::GarmentState));
        match send() {
            StudioIpcResponse::ActionAck { ok: false, message } => {
                assert!(message.contains("garment_state"), "{message}");
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert_eq!(state.lock().unwrap().pending_garments.len(), 1);

        // The capability is there: queued.
        state.lock().unwrap().live_capabilities =
            Some(CapabilitySet::EMPTY.with(Capability::GarmentState));
        assert!(matches!(
            send(),
            StudioIpcResponse::ActionAck { ok: true, .. }
        ));
        assert_eq!(state.lock().unwrap().pending_garments.len(), 2);
    }

    #[test]
    fn test_actor_and_reset_bench_stage_require_confirmed_single_player_and_roundtrip() {
        use backlot_bridge::{MockBridge, SkeletonMetrics, TransformPod};

        // 1. Fail closed before attached/confirmed single-player status.
        let unconfirmed = Arc::new(Mutex::new(LiveIpcState::default()));
        {
            let mut st = unconfirmed.lock().unwrap();
            st.status.attached = true;
            st.status.single_player_safe = false;
        }
        let spawn_line = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::TestActor {
                action: "spawn".into(),
                preset: Some("male_heavy".into()),
                outfit_preset: Some(1),
                distance_m: Some(2.0),
            })
            .unwrap(),
        )
        .unwrap();
        let spawn_err: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&spawn_line, &unconfirmed)).unwrap();
        assert!(matches!(spawn_err, StudioIpcResponse::Error { .. }));
        assert!(unconfirmed.lock().unwrap().pending_test_actors.is_empty());

        let reset_line = String::from_utf8(
            encode_ipc_line(&StudioIpcRequest::ResetBenchStage {
                anchor_pos: Some([10.0, 20.0, 3.0]),
                anchor_heading_deg: Some(45.0),
            })
            .unwrap(),
        )
        .unwrap();
        let reset_err: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&reset_line, &unconfirmed)).unwrap();
        assert!(matches!(reset_err, StudioIpcResponse::Error { .. }));
        assert!(unconfirmed
            .lock()
            .unwrap()
            .pending_bench_stage_resets
            .is_empty());

        // 2. End-to-end IPC round-trip through RuntimeHost with MockBridge.
        let mut bridge = MockBridge::default();
        let _player = bridge.spawn_actor(
            1,
            TransformPod {
                position: [15.0, 25.0, 4.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            true,
        );
        let mut host = crate::RuntimeHost::new(bridge, &[]);
        let mut server = StudioIpcServer::bind(0).expect("bind IPC");
        let port = server.port();
        {
            let mut st = server.state().lock().unwrap();
            st.status.attached = true;
            st.status.single_player_safe = true;
        }
        let state = Arc::clone(server.state());
        let client = thread::spawn(move || {
            let r1 = send_ipc_request(
                port,
                &StudioIpcRequest::ResetBenchStage {
                    anchor_pos: None,
                    anchor_heading_deg: None,
                },
                Duration::from_secs(2),
            )
            .unwrap();
            let r2 = send_ipc_request(
                port,
                &StudioIpcRequest::TestActor {
                    action: "spawn".into(),
                    preset: Some("male_heavy".into()),
                    outfit_preset: Some(1),
                    distance_m: Some(2.2),
                },
                Duration::from_secs(2),
            )
            .unwrap();
            let r3 = send_ipc_request(
                port,
                &StudioIpcRequest::TestActor {
                    action: "status".into(),
                    preset: None,
                    outfit_preset: None,
                    distance_m: None,
                },
                Duration::from_secs(2),
            )
            .unwrap();
            let r4 = send_ipc_request(
                port,
                &StudioIpcRequest::TestActor {
                    action: "remove".into(),
                    preset: None,
                    outfit_preset: None,
                    distance_m: None,
                },
                Duration::from_secs(2),
            )
            .unwrap();
            (r1, r2, r3, r4)
        });

        let paths = backlot_bridge::BacklotPaths::resolve(
            std::env::temp_dir().join("backlot_ipc_test_actor_game"),
            Some(std::env::temp_dir().join("backlot_ipc_test_actor_data")),
        );
        for _ in 1..=200 {
            let _ = host.process_ipc_devtools_actions(&state, &paths);
            if client.is_finished() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let (r1, r2, r3, r4) = client.join().unwrap();
        server.stop();

        match r1 {
            StudioIpcResponse::BenchStageStatus {
                ok,
                anchor_pos,
                anchor_heading_deg,
                ..
            } => {
                assert!(ok);
                assert_eq!(anchor_pos, Some([15.0, 25.0, 4.0]));
                assert_eq!(anchor_heading_deg, Some(0.0));
            }
            other => panic!("unexpected reset stage resp: {other:?}"),
        }
        let spawned_raw = match r2 {
            StudioIpcResponse::TestActorStatus {
                ok,
                state,
                handle_raw,
                preset,
                ..
            } => {
                assert!(ok);
                assert_eq!(state, "ready");
                assert_eq!(preset.as_deref(), Some("male_heavy"));
                handle_raw.expect("handle_raw")
            }
            other => panic!("unexpected spawn resp: {other:?}"),
        };
        match r3 {
            StudioIpcResponse::TestActorStatus {
                ok,
                state,
                handle_raw,
                preset,
                ..
            } => {
                assert!(ok);
                assert_eq!(state, "ready");
                assert_eq!(handle_raw, Some(spawned_raw));
                assert_eq!(preset.as_deref(), Some("male_heavy"));
            }
            other => panic!("unexpected status resp: {other:?}"),
        }
        match r4 {
            StudioIpcResponse::TestActorStatus {
                ok,
                state,
                handle_raw,
                ..
            } => {
                assert!(ok);
                assert_eq!(state, "empty");
                assert_eq!(handle_raw, None);
            }
            other => panic!("unexpected remove resp: {other:?}"),
        }
    }
}
