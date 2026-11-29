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
    decode_ipc_line, encode_ipc_line, DumpKind, LivePluginProfileEntry, LiveSessionStatus,
    LiveWorldSummary, StudioIpcRequest, StudioIpcResponse, MAX_IPC_LINE_BYTES,
};

#[derive(Debug, Default)]
pub struct LiveIpcState {
    pub status: LiveSessionStatus,
    pub snapshot: LiveWorldSummary,
    pub nudges: BTreeMap<String, (f32, f32)>,
    pub dump_requests: Vec<DumpKind>,
    pub profiler: Vec<LivePluginProfileEntry>,
}

/// Localhost-only NDJSON IPC server attaching **Backlot Live Studio** to a live session.
#[derive(Debug)]
pub struct StudioIpcServer {
    port: u16,
    shutdown: Arc<AtomicBool>,
    state: Arc<Mutex<LiveIpcState>>,
    thread: Option<JoinHandle<()>>,
}

impl StudioIpcServer {
    pub fn bind(port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let actual_port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;

        let shutdown = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(LiveIpcState::default()));
        let sh = Arc::clone(&shutdown);
        let st = Arc::clone(&state);

        let handle = thread::spawn(move || {
            while !sh.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_client(stream, &st);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(15));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            port: actual_port,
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
