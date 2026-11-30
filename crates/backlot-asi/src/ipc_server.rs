use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use backlot_bridge::{
    decode_ipc_line, encode_ipc_line,
    ipc::{LiveBootSelfTestSummary, LiveTelemetryPayload},
    DumpKind, LivePluginProfileEntry, LiveSessionStatus, LiveWorldSummary, StudioIpcRequest,
    StudioIpcResponse, MAX_IPC_LINE_BYTES,
};

#[derive(Debug, Default)]
pub struct LiveIpcState {
    pub status: LiveSessionStatus,
    pub snapshot: LiveWorldSummary,
    pub nudges: BTreeMap<String, (f32, f32)>,
    pub dump_requests: Vec<DumpKind>,
    pub profiler: Vec<LivePluginProfileEntry>,
    pub telemetry: LiveTelemetryPayload,
    pub boot_selftest: LiveBootSelfTestSummary,
    pub pending_jumps: Vec<(u64, String, u8)>,
    pub pending_hot_reload: bool,
    pub pending_garments: Vec<(u64, u8, u8)>,
}

/// Localhost-only NDJSON IPC server attaching **Backlot Live Studio** to a live session.
#[derive(Debug)]
pub struct StudioIpcServer {
    port: u16,
    shutdown: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    state: Arc<Mutex<LiveIpcState>>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) fn is_transient_accept_error(kind: std::io::ErrorKind) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::TimedOut
    )
}

impl StudioIpcServer {
    pub fn bind(port: u16) -> std::io::Result<Self> {
        Self::bind_with_state(port, Arc::new(Mutex::new(LiveIpcState::default())))
    }

    pub fn bind_with_state(port: u16, state: Arc<Mutex<LiveIpcState>>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let actual_port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;

        let shutdown = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let last_error = Arc::new(Mutex::new(None));
        let sh = Arc::clone(&shutdown);
        let al = Arc::clone(&alive);
        let le = Arc::clone(&last_error);
        let st = Arc::clone(&state);

        let handle = thread::spawn(move || {
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                while !sh.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let _ = handle_client(stream, &st);
                            }));
                        }
                        Err(ref e) if is_transient_accept_error(e.kind()) => {
                            thread::sleep(Duration::from_millis(100));
                        }
                        Err(e) => {
                            if let Ok(mut guard) = le.lock() {
                                *guard = Some(format!("{e} (os_error={:?})", e.raw_os_error()));
                            }
                            break;
                        }
                    }
                }
            }));
            if let Err(payload) = run {
                let msg = payload
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("non-string panic payload");
                if let Ok(mut guard) = le.lock() {
                    *guard = Some(format!("accept loop panic: {msg}"));
                }
            }
            al.store(false, Ordering::Release);
        });

        Ok(Self {
            port: actual_port,
            shutdown,
            alive,
            last_error,
            state,
            thread: Some(handle),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn take_last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .ok()
            .and_then(|mut g| g.take())
    }

    pub fn state(&self) -> &Arc<Mutex<LiveIpcState>> {
        &self.state
    }

    pub fn stop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        self.alive.store(false, Ordering::Release);
    }
}

impl Drop for StudioIpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle_client(mut stream: TcpStream, state: &Arc<Mutex<LiveIpcState>>) -> std::io::Result<()> {
    // On Windows, sockets accepted from a non-blocking TcpListener inherit non-blocking mode.
    // Switch the client stream back to blocking mode so read/write timeouts take effect cleanly.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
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
    let resp = match decode_ipc_line::<StudioIpcRequest>(line) {
        Ok(req) => process_request(req, state),
        Err(e) => StudioIpcResponse::Error {
            message: format!("invalid IPC request: {e}"),
        },
    };
    let mut out = serde_json::to_string(&resp).unwrap_or_else(|_| {
        "{\"kind\":\"error\",\"message\":\"ipc serialization error\"}".into()
    });
    out.push('\n');
    out
}

/// Canonical dump filename inside the session `logs/` directory for each [`DumpKind`].
pub fn dump_filename(kind: DumpKind) -> &'static str {
    match kind {
        DumpKind::Natives => "natives_dump.json",
        DumpKind::Skeleton => "skeleton_dump.json",
        DumpKind::AnimDicts => "anim_dicts_dump.json",
        DumpKind::ModuleProbe => "module_probe.json",
        DumpKind::PeImage => "pe_image.bin",
    }
}

fn process_request(req: StudioIpcRequest, state: &Arc<Mutex<LiveIpcState>>) -> StudioIpcResponse {
    let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
    match req {
        StudioIpcRequest::Ping => StudioIpcResponse::Pong { version: 1 },
        StudioIpcRequest::GetStatus => StudioIpcResponse::Status(guard.status.clone()),
        StudioIpcRequest::GetLiveSnapshot => StudioIpcResponse::LiveSnapshot(guard.snapshot.clone()),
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
        StudioIpcRequest::GetActiveContacts => StudioIpcResponse::ActiveContacts {
            tick: guard.telemetry.tick,
            sim_time_sec: guard.telemetry.sim_time_sec,
            contacts: guard.telemetry.corridors.clone(),
        },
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
    fn ipc_server_classifies_transient_errors_and_preserves_state_on_rebind() {
        use std::io::ErrorKind;
        assert!(is_transient_accept_error(ErrorKind::WouldBlock));
        assert!(is_transient_accept_error(ErrorKind::Interrupted));
        assert!(is_transient_accept_error(ErrorKind::ConnectionReset));
        assert!(is_transient_accept_error(ErrorKind::ConnectionAborted));
        assert!(is_transient_accept_error(ErrorKind::TimedOut));
        assert!(!is_transient_accept_error(ErrorKind::BrokenPipe));

        let shared = Arc::new(Mutex::new(LiveIpcState::default()));
        shared.lock().unwrap().status.game_build = "rdr2_testbed:rage8".into();
        shared.lock().unwrap().status.tick = 77;

        let mut server = StudioIpcServer::bind_with_state(0, Arc::clone(&shared)).unwrap();
        assert!(server.is_alive());
        let port = server.port();
        server.stop();
        assert!(!server.is_alive());

        let mut rebound = StudioIpcServer::bind_with_state(port, Arc::clone(&shared)).unwrap();
        assert!(rebound.is_alive());
        let req_line =
            String::from_utf8(encode_ipc_line(&StudioIpcRequest::GetStatus).unwrap()).unwrap();
        let resp: StudioIpcResponse =
            decode_ipc_line(&dispatch_ipc_line(&req_line, rebound.state())).unwrap();
        match resp {
            StudioIpcResponse::Status(st) => {
                assert_eq!(st.game_build, "rdr2_testbed:rage8");
                assert_eq!(st.tick, 77);
            }
            other => panic!("unexpected response after rebind: {other:?}"),
        }
        rebound.stop();
        assert!(!rebound.is_alive());
    }
}
