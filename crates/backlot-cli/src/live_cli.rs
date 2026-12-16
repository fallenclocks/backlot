use std::{process::ExitCode, time::Duration};

use backlot_bridge::{
    write_file_atomic, LiveNativeArg, LiveNativeCallSpec, PreExprTestBone, RigCalibration,
    StudioIpcRequest, StudioIpcResponse, DEFAULT_STUDIO_IPC_PORT,
};
use backlot_runtime::send_ipc_request;

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

fn parse_port(args: &[String]) -> u16 {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == "--port" {
            if let Ok(p) = args[i + 1].parse::<u16>() {
                return p;
            }
        }
        i += 1;
    }
    DEFAULT_STUDIO_IPC_PORT
}

fn parse_limit(args: &[String], default: usize) -> usize {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == "--limit" {
            if let Ok(n) = args[i + 1].parse::<usize>() {
                return n;
            }
        }
        i += 1;
    }
    default
}

/// Parse a CLI token into a typed [`LiveNativeArg`] for `backlot-cli live call-native`.
pub fn parse_live_native_arg(raw: &str) -> Result<LiveNativeArg, String> {
    if let Some(rest) = raw.strip_prefix("s:") {
        return Ok(LiveNativeArg::Str(rest.to_string()));
    }
    if let Some(rest) = raw.strip_prefix("f:") {
        let v = rest
            .parse::<f32>()
            .map_err(|_| format!("invalid float arg `{raw}`"))?;
        return Ok(LiveNativeArg::Float(v));
    }
    if let Some(rest) = raw.strip_prefix("b:") {
        return match rest.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Ok(LiveNativeArg::Bool(true)),
            "false" | "0" | "no" => Ok(LiveNativeArg::Bool(false)),
            _ => Err(format!("invalid bool arg `{raw}`")),
        };
    }
    if let Some(rest) = raw.strip_prefix("i:") {
        return parse_int_literal(rest).map(LiveNativeArg::Int);
    }
    if raw.eq_ignore_ascii_case("true") {
        return Ok(LiveNativeArg::Bool(true));
    }
    if raw.eq_ignore_ascii_case("false") {
        return Ok(LiveNativeArg::Bool(false));
    }
    if raw.starts_with("0x") || raw.starts_with("0X") {
        return parse_int_literal(raw).map(LiveNativeArg::Int);
    }
    if let Ok(v) = raw.parse::<i64>() {
        return Ok(LiveNativeArg::Int(v));
    }
    if raw.contains('.') {
        if let Ok(v) = raw.parse::<f32>() {
            return Ok(LiveNativeArg::Float(v));
        }
    }
    Ok(LiveNativeArg::Str(raw.to_string()))
}

fn parse_int_literal(s: &str) -> Result<i64, String> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        let clean: String = hex.chars().filter(|&c| c != '_').collect();
        u64::from_str_radix(&clean, 16)
            .map(|v| v as i64)
            .map_err(|_| format!("invalid hex integer `{s}`"))
    } else {
        trimmed
            .parse::<i64>()
            .map_err(|_| format!("invalid integer `{s}`"))
    }
}

/// Parse a key name (`F2`, `F4`, `F7`, `F8`, `F9`, `F10`, `ESC`, `ENTER`, or `0x..`) into a Win32 VK code.
pub fn parse_vk_name(raw: &str) -> Result<u32, String> {
    let upper = raw.trim().to_ascii_uppercase();
    if let Some(hex) = upper.strip_prefix("0X") {
        return u32::from_str_radix(hex, 16).map_err(|_| format!("invalid VK hex `{raw}`"));
    }
    match upper.as_str() {
        "F1" => Ok(0x70),
        "F2" => Ok(0x71),
        "F3" => Ok(0x72),
        "F4" => Ok(0x73),
        "F5" => Ok(0x74),
        "F6" => Ok(0x75),
        "F7" => Ok(0x76),
        "F8" => Ok(0x77),
        "F9" => Ok(0x78),
        "F10" => Ok(0x79),
        "F11" => Ok(0x7A),
        "F12" => Ok(0x7B),
        "ESC" | "ESCAPE" => Ok(0x1B),
        "ENTER" | "RETURN" => Ok(0x0D),
        "SPACE" => Ok(0x20),
        "UP" => Ok(0x26),
        "DOWN" => Ok(0x28),
        "LEFT" => Ok(0x25),
        "RIGHT" => Ok(0x27),
        _ => upper
            .parse::<u32>()
            .map_err(|_| format!("unknown key `{raw}` (try F2, F4, F7, F8, F9, F10, ESC, or 0x76)")),
    }
}

fn strip_flags(args: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port"
            | "--limit"
            | "--format"
            | "--actor"
            | "--write-enable"
            | "--out-dir"
            | "--frames"
            | "--fps"
            | "--max-width"
            | "--out"
            | "--props"
            | "--bmesh"
            | "--actors"
            | "--scene-id"
            | "--call"
            | "--dict"
            | "--clip"
            | "--timeout-sec"
            | "--duration-sec"
            | "--max-repins"
            | "--game-root"
            | "--core-dll"
            | "--profile"
            | "--repo-root"
            | "--data-root"
            | "--bone"
            | "--preset"
            | "--outfit"
            | "--distance"
            | "--wait-sec"
            | "--pos"
            | "--heading" => {
                i += 2;
            }
            "--no-color"
            | "--no-build"
            | "--all"
            | "--no-wait"
            | "--hide-vanilla"
            | "--cutaway"
            | "--clear"
            | "--additive"
            | "--require-prop-attach" => {
                i += 1;
            }
            token => {
                out.push(token);
                i += 1;
            }
        }
    }
    out
}

pub fn cmd_live(args: &[String], format: OutputFormat) -> ExitCode {
    let positional = strip_flags(args);
    let port = parse_port(args);
    let timeout = Duration::from_secs(2);

    let Some(&sub) = positional.first() else {
        let mut report = DiagnosticReport::new("live");
        report.push(Diagnostic {
            code: "E0900".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli live <status|smoke|screenshot|cycle|trace|call-native|call-native-batch|reload|reload-core|key|skeleton|capture|capture-status|capture-stop|export-rig-calibration|custom-body|start-scene|stop-scene|test-actor|reset-stage|direct-touch|tether|compose> [args...] [--port 7879] [--format human|json]".into(),
            hint: Some("Examples: `backlot-cli live smoke`, `backlot-cli live reload-core --game-root <DIR>`, `backlot-cli live test-actor spawn --preset male_heavy --wait-sec 10`, `backlot-cli live reset-stage`.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    match sub {
        "status" => cmd_live_status(port, timeout, format),
        "cycle" => crate::live_cycle::cmd_live_cycle(args, format),
        "smoke" => cmd_live_smoke(port, args, timeout, format),
        "screenshot" => cmd_live_screenshot(port, args, timeout, format),
        "trace" => cmd_live_trace(port, parse_limit(args, 32), timeout, format),
        "call-native" | "native" => cmd_live_call_native(port, &positional[1..], timeout, format),
        "call-native-batch" | "native-batch" => {
            cmd_live_call_native_batch(port, args, timeout, format)
        }
        "reload" => cmd_live_reload(port, timeout, format),
        "reload-core" | "reload_core" => cmd_live_reload_core(port, args, format),
        "key" | "trigger-key" => cmd_live_key(port, &positional[1..], timeout, format),
        "skeleton" | "skel" => cmd_live_skeleton(port, args, timeout, format),
        "capture" => cmd_live_capture(port, args, timeout, format),
        "capture-status" => cmd_live_capture_status(port, timeout, format),
        "capture-stop" => cmd_live_capture_stop(port, timeout, format),
        "export-rig-calibration" | "rig-calibration" => {
            cmd_live_export_rig_calibration(port, args, RIG_CALIBRATION_TIMEOUT, format)
        }
        "custom-body" | "custom_body" => cmd_live_custom_body(port, args, timeout, format),
        "start-scene" | "start_scene" => {
            cmd_live_start_scene(port, args, &positional[1..], timeout, format)
        }
        "stop-scene" | "stop_scene" => cmd_live_stop_scene(port, args, timeout, format),
        "test-actor" | "test_actor" => {
            cmd_live_test_actor(port, args, &positional[1..], timeout, format)
        }
        "reset-stage" | "reset_stage" => cmd_live_reset_stage(port, args, timeout, format),
        "verify-scene" | "verify_scene" => {
            cmd_live_verify_scene(port, args, &positional[1..], timeout, format)
        }
        "direct-touch" | "direct_touch" => {
            cmd_live_direct_touch(port, args, &positional[1..], timeout, format)
        }
        "tether" => cmd_live_tether(port, args, &positional[1..], timeout, format),
        "compose" => cmd_live_compose(port, args, &positional[1..], timeout, format),
        "pre-expr-test" | "pre_expr_test" => cmd_live_pre_expr_test(port, args, timeout, format),
        other => {
            let mut report = DiagnosticReport::new("live");
            report.push(Diagnostic {
                code: "E0901".into(),
                severity: Severity::Error,
                path: None,
                field: None,
                message: format!("unknown `live` subcommand `{other}`"),
                hint: Some("Valid subcommands: status, smoke, screenshot, cycle, trace, call-native, reload, reload-core, key, skeleton, capture, capture-status, capture-stop, export-rig-calibration, custom-body, start-scene, stop-scene, test-actor, reset-stage, direct-touch, tether, compose.".into()),
            });
            println!("{}", report.render(format));
            ExitCode::FAILURE
        }
    }
}

fn cmd_live_status(port: u16, timeout: Duration, format: OutputFormat) -> ExitCode {
    let status = match send_ipc_request(port, &StudioIpcRequest::GetStatus, timeout) {
        Ok(StudioIpcResponse::Status(s)) => s,
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            return ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("failed to connect to live Backlot IPC on 127.0.0.1:{port}: {err}");
            return ExitCode::FAILURE;
        }
    };
    let snapshot = match send_ipc_request(port, &StudioIpcRequest::GetLiveSnapshot, timeout) {
        Ok(StudioIpcResponse::LiveSnapshot(s)) => s,
        _ => Default::default(),
    };
    let recent_logs = match send_ipc_request(
        port,
        &StudioIpcRequest::GetLiveLogs {
            after_seq: 0,
            min_level: Some("WARN".into()),
            limit: 10,
        },
        timeout,
    ) {
        Ok(StudioIpcResponse::LiveLogs { entries, .. }) => entries,
        _ => Vec::new(),
    };

    if matches!(format, OutputFormat::Json) {
        let payload = serde_json::json!({
            "port": port,
            "status": status,
            "snapshot": snapshot,
            "recent_warn_errors": recent_logs,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
        );
        return ExitCode::SUCCESS;
    }

    println!(
        "Backlot Live Session (127.0.0.1:{port}) | backend={} | build={} | core_gen={} | tick={}",
        if snapshot.backend_mode.is_empty() {
            "unknown"
        } else {
            &snapshot.backend_mode
        },
        status.game_build,
        status.core_generation,
        status.tick
    );
    if let Some(err) = &status.last_core_reload_error {
        println!("  last_core_reload_error={err}");
    }
    println!(
        "  packs={} plugins={} active_scenes={} loaded_dicts={} actors={}",
        status.loaded_packs,
        status.loaded_plugins,
        status.active_scenes,
        snapshot.loaded_dict_count,
        snapshot.actors.len()
    );
    println!(
        "  player_ped={} focused_ped={} cam_fov={:.1} cam_pos={:?}",
        snapshot.player_handle_raw,
        snapshot.focused_handle_raw,
        snapshot.camera_fov_deg,
        snapshot.camera_pos
    );
    if let Some(p) = snapshot
        .actors
        .iter()
        .find(|a| a.handle_raw == snapshot.player_handle_raw)
        .or_else(|| snapshot.actors.first())
    {
        println!(
            "  player_pos=[{:.2}, {:.2}, {:.2}] in_combat={}",
            p.pos[0], p.pos[1], p.pos[2], p.in_combat
        );
    }
    if !recent_logs.is_empty() {
        println!("  recent warnings/errors ({}):", recent_logs.len());
        for log in &recent_logs {
            println!("    [{}] {}: {}", log.level, log.target, log.msg);
        }
    }
    ExitCode::SUCCESS
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SmokeCheckResult {
    pub(crate) name: &'static str,
    pub(crate) passed: bool,
    pub(crate) elapsed_ms: u64,
    pub(crate) detail: String,
}

/// Inputs of the live smoke suite shared by `live smoke` and `live cycle`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SmokeOptions {
    pub(crate) dict: String,
    pub(crate) clip: String,
    pub(crate) timeout_sec: u32,
}

impl Default for SmokeOptions {
    fn default() -> Self {
        Self {
            dict: DEFAULT_SMOKE_DICT.to_string(),
            clip: DEFAULT_SMOKE_CLIP.to_string(),
            timeout_sec: DEFAULT_SMOKE_TIMEOUT_SEC,
        }
    }
}

/// A dictionary that streams in on the RDR2 testbed (checked in a live Story Mode session).
/// The earlier default, `mech_loco_m@generic@idle@unarmed@idle_variations`, never loads there.
pub(crate) const DEFAULT_SMOKE_DICT: &str =
    "amb_misc@world_human_wash_face_bucket@ground@male_a@idle_a";
pub(crate) const DEFAULT_SMOKE_CLIP: &str = "idle_a";
pub(crate) const DEFAULT_SMOKE_TIMEOUT_SEC: u32 = 3;

/// Result of one live smoke suite run (`ok` is true only when every check passed).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SmokeOutcome {
    pub(crate) ok: bool,
    pub(crate) elapsed_ms: u64,
    pub(crate) timeout_ms: u64,
    pub(crate) checks: Vec<SmokeCheckResult>,
}

fn call_native_smoke(
    port: u16,
    name: &str,
    args: Vec<LiveNativeArg>,
    timeout: Duration,
) -> Result<backlot_bridge::LiveNativeCallResult, String> {
    match send_ipc_request(
        port,
        &StudioIpcRequest::CallNative {
            name_or_hash: name.to_string(),
            args,
        },
        timeout,
    ) {
        Ok(StudioIpcResponse::NativeCallResult(res)) => Ok(res),
        Ok(StudioIpcResponse::Error { message }) => Err(format!("IPC error on {name}: {message}")),
        Ok(other) => Err(format!("unexpected IPC response on {name}: {other:?}")),
        Err(err) => Err(format!("IPC transport failed on {name}: {err}")),
    }
}

fn cmd_live_smoke(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let opts = SmokeOptions {
        dict: parse_str_flag(args, "--dict").unwrap_or_else(|| DEFAULT_SMOKE_DICT.to_string()),
        clip: parse_str_flag(args, "--clip").unwrap_or_else(|| DEFAULT_SMOKE_CLIP.to_string()),
        timeout_sec: parse_u32_flag(args, "--timeout-sec", DEFAULT_SMOKE_TIMEOUT_SEC),
    };
    let outcome = run_live_smoke(port, &opts, timeout);

    if matches!(format, OutputFormat::Json) {
        let payload = serde_json::json!({
            "ok": outcome.ok,
            "elapsed_ms": outcome.elapsed_ms,
            "timeout_ms": outcome.timeout_ms,
            "checks": outcome.checks,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
        );
    } else {
        println!(
            "Backlot Live Smoke (127.0.0.1:{port}) — {}",
            if outcome.ok { "PASS" } else { "FAIL" }
        );
        for c in &outcome.checks {
            println!(
                "  [{}] {:<26} {:>4}ms  {}",
                if c.passed { "PASS" } else { "FAIL" },
                c.name,
                c.elapsed_ms,
                c.detail
            );
        }
    }

    if outcome.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Run the five live smoke checks against the Studio IPC server on `port` without printing.
///
/// `timeout` bounds each IPC request; `opts.timeout_sec` is the latency budget of the whole suite.
pub(crate) fn run_live_smoke(port: u16, opts: &SmokeOptions, timeout: Duration) -> SmokeOutcome {
    let dict = opts.dict.clone();
    let clip = opts.clip.clone();
    let timeout_sec = opts.timeout_sec.max(1);
    let budget_ms = u64::from(timeout_sec) * 1000;
    let suite_start = std::time::Instant::now();
    let mut checks = Vec::with_capacity(5);

    // 1. DirectRage script fiber active + valid player ped + finite camera pose.
    let t0 = std::time::Instant::now();
    let mut player_ped_raw: u32 = 0;
    let mut cam_anchor = [0.0f32, 0.0f32, 10.0f32];
    let (session_ok, session_detail) = match send_ipc_request(port, &StudioIpcRequest::GetStatus, timeout) {
        Ok(StudioIpcResponse::Status(st)) => {
            match send_ipc_request(port, &StudioIpcRequest::GetLiveSnapshot, timeout) {
                Ok(StudioIpcResponse::LiveSnapshot(snap)) => {
                    player_ped_raw = snap.player_handle_raw;
                    let cam_finite = snap
                        .camera_pos
                        .is_some_and(|p| p.iter().all(|v| v.is_finite()));
                    if let Some(p) = snap.camera_pos {
                        if p.iter().all(|v| v.is_finite()) {
                            cam_anchor = [p[0], p[1], p[2] + 0.5];
                        }
                    }
                    let ok = st.attached && st.single_player_safe && player_ped_raw != 0 && cam_finite;
                    let detail = format!(
                        "attached={} sp_safe={} tick={} player_ped={} cam_pos={:?}",
                        st.attached, st.single_player_safe, st.tick, player_ped_raw, snap.camera_pos
                    );
                    (ok, detail)
                }
                Ok(other) => (false, format!("unexpected snapshot response: {other:?}")),
                Err(err) => (false, format!("snapshot failed: {err}")),
            }
        }
        Ok(StudioIpcResponse::Error { message }) => (false, format!("status IPC error: {message}")),
        Ok(other) => (false, format!("unexpected status response: {other:?}")),
        Err(err) => (false, format!("failed to connect to 127.0.0.1:{port}: {err}")),
    };
    checks.push(SmokeCheckResult {
        name: "session_and_camera",
        passed: session_ok,
        elapsed_ms: t0.elapsed().as_millis() as u64,
        detail: session_detail,
    });

    // 2. Animation dict stream + TASK_PLAY_ANIM + IS_ENTITY_PLAYING_ANIM + clean STOP_ANIM_TASK.
    let t1 = std::time::Instant::now();
    let (anim_ok, anim_detail) = if player_ped_raw == 0 {
        (false, "skipped: no valid player ped handle".to_string())
    } else {
        let ped_arg = LiveNativeArg::Int(i64::from(player_ped_raw));
        let mut played = false;
        let mut run = || -> Result<String, String> {
            let req = call_native_smoke(
                port,
                "REQUEST_ANIM_DICT",
                vec![LiveNativeArg::Str(dict.clone())],
                timeout,
            )?;
            if !req.ok {
                return Err(req.error.unwrap_or_else(|| "REQUEST_ANIM_DICT failed".into()));
            }
            let mut loaded = false;
            for attempt in 0..8 {
                let has = call_native_smoke(
                    port,
                    "HAS_ANIM_DICT_LOADED",
                    vec![LiveNativeArg::Str(dict.clone())],
                    timeout,
                )?;
                if has.ok && (has.ret_bool || has.ret_i32 != 0) {
                    loaded = true;
                    break;
                }
                if attempt < 7 {
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
            if !loaded {
                return Err(format!("HAS_ANIM_DICT_LOADED remained false for `{dict}`"));
            }
            let play = call_native_smoke(
                port,
                "TASK_PLAY_ANIM",
                vec![
                    ped_arg.clone(),
                    LiveNativeArg::Str(dict.clone()),
                    LiveNativeArg::Str(clip.clone()),
                    LiveNativeArg::Float(8.0),
                    LiveNativeArg::Float(-8.0),
                    LiveNativeArg::Int(1500),
                    LiveNativeArg::Int(1),
                    LiveNativeArg::Float(0.0),
                    LiveNativeArg::Bool(false),
                    LiveNativeArg::Int(0),
                    LiveNativeArg::Bool(false),
                    LiveNativeArg::Int(0),
                    LiveNativeArg::Bool(false),
                ],
                timeout,
            )?;
            if !play.ok {
                return Err(play.error.unwrap_or_else(|| "TASK_PLAY_ANIM failed".into()));
            }
            played = true;
            let playing = call_native_smoke(
                port,
                "IS_ENTITY_PLAYING_ANIM",
                vec![
                    ped_arg.clone(),
                    LiveNativeArg::Str(dict.clone()),
                    LiveNativeArg::Str(clip.clone()),
                    LiveNativeArg::Int(3),
                ],
                timeout,
            )?;
            if !(playing.ok && (playing.ret_bool || playing.ret_i32 != 0)) {
                return Err(format!(
                    "IS_ENTITY_PLAYING_ANIM returned false for `{dict}` / `{clip}`"
                ));
            }
            Ok(format!("ped={player_ped_raw} dict=`{dict}` clip=`{clip}` played+stopped"))
        };
        let res = run();
        let stop_res = if played {
            call_native_smoke(
                port,
                "STOP_ANIM_TASK",
                vec![
                    ped_arg,
                    LiveNativeArg::Str(dict.clone()),
                    LiveNativeArg::Str(clip.clone()),
                    LiveNativeArg::Float(-4.0),
                ],
                timeout,
            )
        } else {
            Ok(backlot_bridge::LiveNativeCallResult {
                ok: false,
                ..Default::default()
            })
        };
        match res {
            Ok(msg) if stop_res.as_ref().is_ok_and(|s| s.ok) => (true, msg),
            Ok(_) => (
                false,
                format!(
                    "STOP_ANIM_TASK failed: {:?}",
                    stop_res.map(|s| s.error)
                ),
            ),
            Err(err) => (false, err),
        }
    };
    checks.push(SmokeCheckResult {
        name: "anim_stream_play_stop",
        passed: anim_ok,
        elapsed_ms: t1.elapsed().as_millis() as u64,
        detail: anim_detail,
    });

    // 3. Scripted camera create / DOES_CAM_EXIST / DESTROY_CAM / verify destroyed.
    let t2 = std::time::Instant::now();
    let (cam_ok, cam_detail) = if !session_ok {
        (false, "skipped: live session unavailable".to_string())
    } else {
        let run = || -> Result<String, String> {
            let created = call_native_smoke(
                port,
                "CREATE_CAM_WITH_PARAMS",
                vec![
                    LiveNativeArg::Str("DEFAULT_SCRIPTED_CAMERA".into()),
                    LiveNativeArg::Float(cam_anchor[0]),
                    LiveNativeArg::Float(cam_anchor[1]),
                    LiveNativeArg::Float(cam_anchor[2]),
                    LiveNativeArg::Float(0.0),
                    LiveNativeArg::Float(0.0),
                    LiveNativeArg::Float(0.0),
                    LiveNativeArg::Float(50.0),
                    LiveNativeArg::Bool(false),
                    LiveNativeArg::Int(2),
                ],
                timeout,
            )?;
            let cam_id = created.ret_i32;
            if !created.ok || cam_id <= 0 {
                return Err(format!("CREATE_CAM_WITH_PARAMS returned invalid handle {cam_id}"));
            }
            let exists_before = call_native_smoke(
                port,
                "DOES_CAM_EXIST",
                vec![LiveNativeArg::Int(i64::from(cam_id))],
                timeout,
            );
            let destroy = call_native_smoke(
                port,
                "DESTROY_CAM",
                vec![LiveNativeArg::Int(i64::from(cam_id)), LiveNativeArg::Bool(false)],
                timeout,
            );
            let exists_after = call_native_smoke(
                port,
                "DOES_CAM_EXIST",
                vec![LiveNativeArg::Int(i64::from(cam_id))],
                timeout,
            );
            let before_ok = exists_before
                .map(|r| r.ok && (r.ret_bool || r.ret_i32 != 0))
                .unwrap_or(false);
            let destroy_ok = destroy.map(|r| r.ok).unwrap_or(false);
            let after_ok = exists_after
                .map(|r| r.ok && !r.ret_bool && r.ret_i32 == 0)
                .unwrap_or(false);
            if before_ok && destroy_ok && after_ok {
                Ok(format!("cam={cam_id} created->exists->destroyed"))
            } else {
                Err(format!(
                    "cam={cam_id} before_ok={before_ok} destroy_ok={destroy_ok} after_cleared={after_ok}"
                ))
            }
        };
        match run() {
            Ok(msg) => (true, msg),
            Err(err) => (false, err),
        }
    };
    checks.push(SmokeCheckResult {
        name: "scripted_camera_lifecycle",
        passed: cam_ok,
        elapsed_ms: t2.elapsed().as_millis() as u64,
        detail: cam_detail,
    });

    // 4. Zero unexpected plugin load / script runtime error logs.
    let t3 = std::time::Instant::now();
    let (logs_ok, logs_detail) = if !session_ok {
        (false, "skipped: live session unavailable".to_string())
    } else {
        match send_ipc_request(
            port,
            &StudioIpcRequest::GetLiveLogs {
                after_seq: 0,
                min_level: Some("ERROR".into()),
                limit: 64,
            },
            timeout,
        ) {
            Ok(StudioIpcResponse::LiveLogs { entries, .. }) => {
                if entries.is_empty() {
                    (true, "0 error log entries".to_string())
                } else {
                    (
                        false,
                        format!(
                            "{} error log(s); first: [{}] {}",
                            entries.len(),
                            entries[0].target,
                            entries[0].msg
                        ),
                    )
                }
            }
            Ok(StudioIpcResponse::Error { message }) => (false, format!("IPC error: {message}")),
            Ok(other) => (false, format!("unexpected log response: {other:?}")),
            Err(err) => (false, format!("GetLiveLogs failed: {err}")),
        }
    };
    checks.push(SmokeCheckResult {
        name: "plugin_load_errors",
        passed: logs_ok,
        elapsed_ms: t3.elapsed().as_millis() as u64,
        detail: logs_detail,
    });

    // 5. Total runtime within latency budget (< timeout_sec).
    let total_elapsed_ms = suite_start.elapsed().as_millis() as u64;
    let budget_ok = total_elapsed_ms < budget_ms;
    checks.push(SmokeCheckResult {
        name: "latency_budget",
        passed: budget_ok,
        elapsed_ms: total_elapsed_ms,
        detail: format!("{total_elapsed_ms}ms / {budget_ms}ms limit"),
    });

    let all_ok = checks.iter().all(|c| c.passed);
    SmokeOutcome {
        ok: all_ok,
        elapsed_ms: total_elapsed_ms,
        timeout_ms: budget_ms,
        checks,
    }
}

fn cmd_live_trace(port: u16, limit: usize, timeout: Duration, format: OutputFormat) -> ExitCode {
    match send_ipc_request(port, &StudioIpcRequest::GetNativeTrace { limit }, timeout) {
        Ok(StudioIpcResponse::NativeTrace { entries }) => {
            if matches!(format, OutputFormat::Json) {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".into())
                );
            } else if entries.is_empty() {
                println!("No native trace entries recorded yet.");
            } else {
                for e in &entries {
                    println!(
                        "#{:<4} tick={:<6} [{}] {} — {}",
                        e.seq,
                        e.tick,
                        if e.ok { "OK" } else { "ERR" },
                        e.op,
                        e.detail
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("IPC error: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to query trace on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_live_call_native(
    port: u16,
    positional: &[&str],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(&name_or_hash) = positional.first() else {
        eprintln!("usage: backlot-cli live call-native <NAME_OR_HASH> [args...] [--port 7879] [--format human|json]");
        return ExitCode::FAILURE;
    };
    let mut parsed_args = Vec::with_capacity(positional.len().saturating_sub(1));
    for raw in &positional[1..] {
        match parse_live_native_arg(raw) {
            Ok(a) => parsed_args.push(a),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        }
    }

    match send_ipc_request(
        port,
        &StudioIpcRequest::CallNative {
            name_or_hash: name_or_hash.to_string(),
            args: parsed_args,
        },
        timeout,
    ) {
        Ok(StudioIpcResponse::NativeCallResult(res)) => {
            if matches!(format, OutputFormat::Json) {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into())
                );
            } else if res.ok {
                println!(
                    "{} ({}) -> i32={} bool={} f32={:.4} vec3=[{:.3}, {:.3}, {:.3}] raw=[0x{:x}, 0x{:x}, 0x{:x}]",
                    res.native_name,
                    res.native_hash_hex,
                    res.ret_i32,
                    res.ret_bool,
                    res.ret_f32,
                    res.ret_vec3[0],
                    res.ret_vec3[1],
                    res.ret_vec3[2],
                    res.ret_raw[0],
                    res.ret_raw[1],
                    res.ret_raw[2],
                );
            } else {
                eprintln!(
                    "{} failed: {}",
                    res.native_name,
                    res.error.as_deref().unwrap_or("unknown error")
                );
            }
            if res.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("IPC error: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to call native over IPC on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_live_call_native_batch(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let mut raw_calls = Vec::new();
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == "--call" {
            raw_calls.push(args[i + 1].as_str());
            i += 2;
        } else {
            i += 1;
        }
    }
    if raw_calls.is_empty() || raw_calls.len() > 32 {
        eprintln!("usage: backlot-cli live call-native-batch --call \"<NAME_OR_HASH> [args...]\" [--call ...] (1..32 calls)");
        return ExitCode::FAILURE;
    }
    let mut calls = Vec::with_capacity(raw_calls.len());
    for spec in raw_calls {
        let mut tokens = spec.split_ascii_whitespace();
        let Some(name_or_hash) = tokens.next() else {
            eprintln!("empty --call specification");
            return ExitCode::FAILURE;
        };
        let mut parsed_args = Vec::new();
        for tok in tokens {
            match parse_live_native_arg(tok) {
                Ok(a) => parsed_args.push(a),
                Err(e) => {
                    eprintln!("invalid arg in --call `{spec}`: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        calls.push(LiveNativeCallSpec {
            name_or_hash: name_or_hash.to_string(),
            args: parsed_args,
        });
    }

    match send_ipc_request(port, &StudioIpcRequest::CallNativeBatch { calls }, timeout) {
        Ok(StudioIpcResponse::NativeCallBatchResult { results }) => {
            if matches!(format, OutputFormat::Json) {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({ "results": results }))
                        .unwrap_or_else(|_| "{}".into())
                );
            } else {
                for (idx, res) in results.iter().enumerate() {
                    println!(
                        "[{idx}] {} ok={} i32={} f32={:.4} vec3=[{:.3}, {:.3}, {:.3}]",
                        res.native_name,
                        res.ok,
                        res.ret_i32,
                        res.ret_f32,
                        res.ret_vec3[0],
                        res.ret_vec3[1],
                        res.ret_vec3[2]
                    );
                }
            }
            if results.iter().all(|r| r.ok) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("IPC error: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to call native batch over IPC on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_live_reload(port: u16, timeout: Duration, format: OutputFormat) -> ExitCode {
    match send_ipc_request(port, &StudioIpcRequest::HotReloadPacks, timeout) {
        Ok(StudioIpcResponse::ActionAck { ok, message }) => {
            if matches!(format, OutputFormat::Json) {
                println!(
                    "{}",
                    serde_json::json!({ "ok": ok, "message": message })
                );
            } else {
                println!("{message}");
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("IPC error: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to reload via IPC on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct ReloadCoreOutcome {
    ok: bool,
    previous_generation: u32,
    current_generation: u32,
    rolled_back: bool,
    trigger_fallback_used: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    core_dll_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    elapsed_ms: u64,
    shim_log_tail: Vec<String>,
}

fn read_shim_log_tail(paths: &backlot_bridge::BacklotPaths, max_lines: usize) -> Vec<String> {
    let log_path = paths.logs_dir.join("backlot_shim.log");
    let Ok(raw) = std::fs::read_to_string(&log_path) else {
        return Vec::new();
    };
    let lines: Vec<String> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].to_vec()
}

fn emit_reload_core_outcome(outcome: &ReloadCoreOutcome, format: OutputFormat) -> ExitCode {
    if matches!(format, OutputFormat::Json) {
        println!(
            "{}",
            serde_json::to_string_pretty(outcome).unwrap_or_else(|_| "{}".into())
        );
    } else if outcome.ok {
        println!(
            "BacklotCore.dll reloaded: gen {} -> {} in {}ms{}",
            outcome.previous_generation,
            outcome.current_generation,
            outcome.elapsed_ms,
            outcome
                .core_dll_path
                .as_deref()
                .map(|p| format!(" ({p})"))
                .unwrap_or_default()
        );
    } else {
        eprintln!(
            "BacklotCore.dll reload FAILED (gen={}, rolled_back={}): {}",
            outcome.current_generation,
            outcome.rolled_back,
            outcome.error.as_deref().unwrap_or("unknown error")
        );
        if !outcome.shim_log_tail.is_empty() {
            eprintln!("backlot_shim.log tail:");
            for line in &outcome.shim_log_tail {
                eprintln!("  {line}");
            }
        }
    }
    if outcome.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_live_reload_core(port: u16, args: &[String], format: OutputFormat) -> ExitCode {
    let started = std::time::Instant::now();
    let mut game_root: Option<std::path::PathBuf> = None;
    let mut core_dll: Option<std::path::PathBuf> = None;
    let mut repo_root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let mut data_root: Option<std::path::PathBuf> = None;
    let mut profile = "dev-fast".to_string();
    let mut no_build = false;
    let mut timeout_sec: u64 = 15;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "reload-core" | "reload_core" | "--no-color" => i += 1,
            "--no-build" => {
                no_build = true;
                i += 1;
            }
            "--game-root" if i + 1 < args.len() => {
                game_root = Some(std::path::PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--core-dll" if i + 1 < args.len() => {
                core_dll = Some(std::path::PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--profile" if i + 1 < args.len() => {
                profile = args[i + 1].trim().to_string();
                i += 2;
            }
            "--repo-root" if i + 1 < args.len() => {
                repo_root = std::path::PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--data-root" if i + 1 < args.len() => {
                data_root = Some(std::path::PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--port" | "--format" if i + 1 < args.len() => i += 2,
            "--timeout-sec" if i + 1 < args.len() => {
                if let Ok(sec) = args[i + 1].parse::<u64>() {
                    timeout_sec = sec.max(1);
                }
                i += 2;
            }
            other => {
                let outcome = ReloadCoreOutcome {
                    ok: false,
                    previous_generation: 0,
                    current_generation: 0,
                    rolled_back: false,
                    trigger_fallback_used: false,
                    core_dll_path: None,
                    error: Some(format!("unknown `live reload-core` argument `{other}`")),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    shim_log_tail: Vec::new(),
                };
                return emit_reload_core_outcome(&outcome, format);
            }
        }
    }

    let paths = backlot_bridge::BacklotPaths::resolve(
        game_root
            .clone()
            .unwrap_or_else(|| repo_root.clone()),
        data_root,
    );

    if !no_build {
        let mut cmd = std::process::Command::new("cargo");
        cmd.current_dir(&repo_root).arg("build");
        if profile == "release" {
            cmd.arg("--release");
        } else {
            cmd.arg("--profile").arg(&profile);
        }
        cmd.arg("-p").arg("backlot-core");
        match cmd.status() {
            Ok(st) if st.success() => {}
            Ok(st) => {
                let outcome = ReloadCoreOutcome {
                    ok: false,
                    previous_generation: 0,
                    current_generation: 0,
                    rolled_back: false,
                    trigger_fallback_used: false,
                    core_dll_path: None,
                    error: Some(format!("`cargo build` for backlot-core exited with {st}")),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    shim_log_tail: Vec::new(),
                };
                return emit_reload_core_outcome(&outcome, format);
            }
            Err(e) => {
                let outcome = ReloadCoreOutcome {
                    ok: false,
                    previous_generation: 0,
                    current_generation: 0,
                    rolled_back: false,
                    trigger_fallback_used: false,
                    core_dll_path: None,
                    error: Some(format!("failed to spawn cargo build: {e}")),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    shim_log_tail: Vec::new(),
                };
                return emit_reload_core_outcome(&outcome, format);
            }
        }
    }

    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| repo_root.join("target"));
    let built_dll = core_dll.unwrap_or_else(|| target_dir.join(&profile).join("backlot_core.dll"));

    let reload_source_path: Option<String> = if let Some(ref gr) = game_root {
        let dest = gr.join("Backlot").join("BacklotCore.dll");
        if let Err(err) = crate::live_cycle::check_deploy_target(gr, &dest) {
            let outcome = ReloadCoreOutcome {
                ok: false,
                previous_generation: 0,
                current_generation: 0,
                rolled_back: false,
                trigger_fallback_used: false,
                core_dll_path: Some(dest.display().to_string()),
                error: Some(err),
                elapsed_ms: started.elapsed().as_millis() as u64,
                shim_log_tail: Vec::new(),
            };
            return emit_reload_core_outcome(&outcome, format);
        }
        match std::fs::read(&built_dll) {
            Ok(bytes) if !bytes.is_empty() => {
                if let Err(err) = backlot_bridge::write_file_atomic_with_backup(&dest, &bytes) {
                    let outcome = ReloadCoreOutcome {
                        ok: false,
                        previous_generation: 0,
                        current_generation: 0,
                        rolled_back: false,
                        trigger_fallback_used: false,
                        core_dll_path: Some(dest.display().to_string()),
                        error: Some(format!(
                            "failed to deploy `{}` -> `{}`: {err}",
                            built_dll.display(),
                            dest.display()
                        )),
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        shim_log_tail: Vec::new(),
                    };
                    return emit_reload_core_outcome(&outcome, format);
                }
                Some(dest.display().to_string())
            }
            Ok(_) => {
                let outcome = ReloadCoreOutcome {
                    ok: false,
                    previous_generation: 0,
                    current_generation: 0,
                    rolled_back: false,
                    trigger_fallback_used: false,
                    core_dll_path: Some(built_dll.display().to_string()),
                    error: Some(format!("built module `{}` is empty", built_dll.display())),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    shim_log_tail: Vec::new(),
                };
                return emit_reload_core_outcome(&outcome, format);
            }
            Err(err) => {
                let outcome = ReloadCoreOutcome {
                    ok: false,
                    previous_generation: 0,
                    current_generation: 0,
                    rolled_back: false,
                    trigger_fallback_used: false,
                    core_dll_path: Some(built_dll.display().to_string()),
                    error: Some(format!(
                        "cannot read `{}`: {err}",
                        built_dll.display()
                    )),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    shim_log_tail: Vec::new(),
                };
                return emit_reload_core_outcome(&outcome, format);
            }
        }
    } else if built_dll.is_file() {
        Some(built_dll.display().to_string())
    } else {
        None
    };

    let ipc_timeout = Duration::from_secs(2);
    let (prev_generation, prev_loaded_ms, prev_err) =
        match send_ipc_request(port, &StudioIpcRequest::GetStatus, ipc_timeout) {
            Ok(StudioIpcResponse::Status(s)) => (
                s.core_generation,
                s.core_loaded_unix_ms,
                s.last_core_reload_error,
            ),
            _ => (0, 0, None),
        };

    let mut trigger_fallback_used = false;
    match send_ipc_request(
        port,
        &StudioIpcRequest::ReloadCore {
            source_dll_path: reload_source_path.clone(),
        },
        ipc_timeout,
    ) {
        Ok(StudioIpcResponse::ActionAck { ok: true, .. }) => {}
        Ok(StudioIpcResponse::ActionAck { ok: false, message })
        | Ok(StudioIpcResponse::Error { message }) => {
            let outcome = ReloadCoreOutcome {
                ok: false,
                previous_generation: prev_generation,
                current_generation: prev_generation,
                rolled_back: false,
                trigger_fallback_used: false,
                core_dll_path: reload_source_path,
                error: Some(message),
                elapsed_ms: started.elapsed().as_millis() as u64,
                shim_log_tail: read_shim_log_tail(&paths, 30),
            };
            return emit_reload_core_outcome(&outcome, format);
        }
        Ok(other) => {
            let outcome = ReloadCoreOutcome {
                ok: false,
                previous_generation: prev_generation,
                current_generation: prev_generation,
                rolled_back: false,
                trigger_fallback_used: false,
                core_dll_path: reload_source_path,
                error: Some(format!("unexpected IPC response: {other:?}")),
                elapsed_ms: started.elapsed().as_millis() as u64,
                shim_log_tail: read_shim_log_tail(&paths, 30),
            };
            return emit_reload_core_outcome(&outcome, format);
        }
        Err(_) => {
            // IPC server unreachable (e.g. previous core crashed during init): fall back to the
            // shim's trigger file watcher.
            let tmp_dir = paths
                .user_dir
                .parent()
                .unwrap_or(&paths.backlot_root)
                .join("tmp");
            let trigger_path = tmp_dir.join("reload_core.trigger");
            let body = reload_source_path.as_deref().unwrap_or("");
            if let Err(err) = write_file_atomic(&trigger_path, body.as_bytes()) {
                let outcome = ReloadCoreOutcome {
                    ok: false,
                    previous_generation: prev_generation,
                    current_generation: prev_generation,
                    rolled_back: false,
                    trigger_fallback_used: true,
                    core_dll_path: reload_source_path,
                    error: Some(format!(
                        "IPC unreachable and trigger file `{}` write failed: {err}",
                        trigger_path.display()
                    )),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    shim_log_tail: read_shim_log_tail(&paths, 30),
                };
                return emit_reload_core_outcome(&outcome, format);
            }
            trigger_fallback_used = true;
        }
    }

    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_sec);
    let mut last_seen_gen = prev_generation;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(StudioIpcResponse::Status(st)) =
            send_ipc_request(port, &StudioIpcRequest::GetStatus, Duration::from_millis(500))
        {
            last_seen_gen = st.core_generation;
            let reloaded_stamp = st.core_loaded_unix_ms > prev_loaded_ms
                || st.core_generation > prev_generation
                || st.last_core_reload_error != prev_err;
            if !reloaded_stamp {
                continue;
            }
            if let Some(err) = st.last_core_reload_error {
                let outcome = ReloadCoreOutcome {
                    ok: false,
                    previous_generation: prev_generation,
                    current_generation: st.core_generation,
                    rolled_back: true,
                    trigger_fallback_used,
                    core_dll_path: st.core_dll_path.or(reload_source_path),
                    error: Some(err),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    shim_log_tail: read_shim_log_tail(&paths, 30),
                };
                return emit_reload_core_outcome(&outcome, format);
            }
            if st.core_generation > prev_generation {
                let outcome = ReloadCoreOutcome {
                    ok: true,
                    previous_generation: prev_generation,
                    current_generation: st.core_generation,
                    rolled_back: false,
                    trigger_fallback_used,
                    core_dll_path: st.core_dll_path.or(reload_source_path),
                    error: None,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    shim_log_tail: Vec::new(),
                };
                return emit_reload_core_outcome(&outcome, format);
            }
        }
    }

    let outcome = ReloadCoreOutcome {
        ok: false,
        previous_generation: prev_generation,
        current_generation: last_seen_gen,
        rolled_back: false,
        trigger_fallback_used,
        core_dll_path: reload_source_path,
        error: Some(format!(
            "timed out after {timeout_sec}s waiting for BacklotCore.dll generation to advance past {prev_generation}"
        )),
        elapsed_ms: started.elapsed().as_millis() as u64,
        shim_log_tail: read_shim_log_tail(&paths, 30),
    };
    emit_reload_core_outcome(&outcome, format)
}

fn cmd_live_key(
    port: u16,
    positional: &[&str],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(&key_str) = positional.first() else {
        eprintln!("usage: backlot-cli live key <F2|F4|F7|F8|F9|F10|ESC|0x..> [--port 7879]");
        return ExitCode::FAILURE;
    };
    let vk = match parse_vk_name(key_str) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    match send_ipc_request(port, &StudioIpcRequest::InjectKey { vk }, timeout) {
        Ok(StudioIpcResponse::ActionAck { ok, message }) => {
            if matches!(format, OutputFormat::Json) {
                println!(
                    "{}",
                    serde_json::json!({ "ok": ok, "vk": vk, "message": message })
                );
            } else {
                println!("{message}");
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("IPC error: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to inject key via IPC on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_live_skeleton(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let mut actor_raw: u32 = 0;
    let mut set_write_enabled: Option<bool> = None;
    let mut inspect_all = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--actor" if i + 1 < args.len() => {
                actor_raw = args[i + 1].parse::<u32>().unwrap_or(0);
                i += 2;
            }
            "--write-enable" if i + 1 < args.len() => {
                set_write_enabled = match args[i + 1].to_ascii_lowercase().as_str() {
                    "true" | "1" | "on" | "yes" => Some(true),
                    "false" | "0" | "off" | "no" => Some(false),
                    _ => None,
                };
                i += 2;
            }
            "--all" => {
                inspect_all = true;
                i += 1;
            }
            _ => i += 1,
        }
    }

    let targets: Vec<u32> = if inspect_all {
        match send_ipc_request(port, &StudioIpcRequest::GetLiveSnapshot, timeout) {
            Ok(StudioIpcResponse::LiveSnapshot(snap)) => {
                let mut ids: Vec<u32> = snap.actors.iter().map(|a| a.handle_raw).collect();
                if ids.is_empty() && snap.player_handle_raw != 0 {
                    ids.push(snap.player_handle_raw);
                }
                if ids.is_empty() {
                    vec![0]
                } else {
                    ids
                }
            }
            _ => vec![0],
        }
    } else {
        vec![actor_raw]
    };

    let mut results = Vec::with_capacity(targets.len());
    for (idx, &target_actor) in targets.iter().enumerate() {
        let write_arg = if idx == 0 { set_write_enabled } else { None };
        match send_ipc_request(
            port,
            &StudioIpcRequest::InspectSkeleton {
                actor_raw: target_actor,
                set_write_enabled: write_arg,
            },
            timeout,
        ) {
            Ok(StudioIpcResponse::SkeletonInspect(res)) => results.push(*res),
            Ok(StudioIpcResponse::Error { message }) => {
                eprintln!("IPC error: {message}");
                return ExitCode::FAILURE;
            }
            Ok(other) => {
                eprintln!("unexpected IPC response: {other:?}");
                return ExitCode::FAILURE;
            }
            Err(err) => {
                eprintln!("failed to inspect skeleton on 127.0.0.1:{port}: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if matches!(format, OutputFormat::Json) {
        if inspect_all {
            println!(
                "{}",
                serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".into())
            );
        } else if let Some(first) = results.first() {
            println!(
                "{}",
                serde_json::to_string_pretty(first).unwrap_or_else(|_| "{}".into())
            );
        }
        return if results.iter().any(|r| r.ok) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    for (idx, res) in results.iter().enumerate() {
        if idx == 0 {
            println!(
                "crSkeleton::Update hook: installed={} write_enabled={} update_va={} handle_to_entity_va={}",
                res.hook_installed,
                res.hook_write_enabled,
                res.hook_update_va_hex,
                res.hook_handle_to_entity_va_hex
            );
            println!(
                "  calls: total={} matched={} bones_written={} post_facial_written={} pre_expr_calls={} pre_expr_dofs={} ik_pins_solved={} six_dof_solved={} self_col_pushouts={} seh_faults={}",
                res.hook_total_calls,
                res.hook_matched_calls,
                res.hook_bones_written,
                res.hook_post_facial_written,
                res.hook_pre_expr_calls,
                res.hook_pre_expr_dofs_written,
                res.hook_ik_pins_solved,
                res.hook_six_dof_solved,
                res.hook_self_collision_pushouts,
                res.hook_seh_faults
            );
        }
        if res.ok {
            println!(
                "Entity {} (ptr={}, crSkeleton={}, m_Transforms={}): sub_skels={} total_bones={} scale={:.3}",
                res.entity_id,
                res.entity_ptr_hex,
                res.cr_skeleton_ptr_hex,
                res.transforms_ptr_hex,
                res.num_sub_skeletons,
                res.total_bones,
                res.skel_scale
            );
            if !res.sub_skeleton_attachments.is_empty() {
                let subs: Vec<String> = res
                    .sub_skeleton_attachments
                    .iter()
                    .map(|a| format!("sub{}({}b->attach={})", a[0], a[1], a[2]))
                    .collect();
                println!("  sub-skeletons: {}", subs.join(", "));
            }
            if res.cached_foot_floor_z.is_some() || !res.active_layer_bone_indices.is_empty() {
                println!(
                    "  cache: foot_floor_z={:?} active_layer_bones={:?}",
                    res.cached_foot_floor_z, res.active_layer_bone_indices
                );
            }
            if !res.facial_roles.is_empty() {
                println!("  facial_roles ({}):", res.facial_roles.len());
                for f in &res.facial_roles {
                    println!("    {f}");
                }
            }
            if let Some(ref census) = res.cr_frame_census {
                println!(
                    "  crFrame census: samples={} frame_size={} num_dofs={} pose_entries={} mover_trans={} mover_rot={} canonical_rot={}/{} missing_rot={} canonical_trans={} helper_rot={}",
                    census.samples,
                    census.frame_size,
                    census.num_dofs,
                    census.has_pose_entries,
                    census.mover_trans_writable,
                    census.mover_rot_writable,
                    census.canonical_rot_writable.len(),
                    census.canonical_rot_writable.len() + census.canonical_rot_missing.len(),
                    census.canonical_rot_missing.len(),
                    census.canonical_trans_writable.len(),
                    census.helper_rot_writable.len(),
                );
            }
            for b in &res.bones {
                let w_str = b
                    .computed_world_pos
                    .map(|p| format!("[{:.3},{:.3},{:.3}]", p[0], p[1], p[2]))
                    .unwrap_or_else(|| "n/a".into());
                let n_str = b
                    .native_world_pos
                    .map(|p| format!("[{:.3},{:.3},{:.3}]", p[0], p[1], p[2]))
                    .unwrap_or_else(|| "n/a".into());
                let d_str = b
                    .delta_m
                    .map(|d| format!("{d:.4}m"))
                    .unwrap_or_else(|| "n/a".into());
                let lp_str = b
                    .local_pos
                    .map(|p| format!(" lpos=[{:.3},{:.3},{:.3}]", p[0], p[1], p[2]))
                    .unwrap_or_default();
                let ang_str = match (b.default_rot, b.local_rot) {
                    (Some(dr), Some(lr)) => {
                        let dot = (dr[0] * lr[0] + dr[1] * lr[1] + dr[2] * lr[2] + dr[3] * lr[3])
                            .abs()
                            .min(1.0);
                        let deg = 2.0 * dot.acos().to_degrees();
                        format!(" rest_diff={deg:.1}deg")
                    }
                    _ => String::new(),
                };
                println!(
                    "  {:<16} idx={:<3} eng_id={:<5} parent={:<3} world={} native={} delta={}{}{}",
                    b.name, b.bone_index, b.engine_bone_id, b.parent_index, w_str, n_str, d_str, lp_str, ang_str
                );
            }
        } else {
            eprintln!(
                "Entity {} skeleton inspect failed: {}",
                res.entity_id,
                res.error.as_deref().unwrap_or("unknown error")
            );
        }
    }
    if results.iter().any(|r| r.ok) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn parse_str_flag(args: &[String], flag: &str) -> Option<String> {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == flag {
            return Some(args[i + 1].clone());
        }
        i += 1;
    }
    None
}

fn parse_u32_flag(args: &[String], flag: &str, default: u32) -> u32 {
    parse_str_flag(args, flag)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(default)
}

fn render_capture_status(
    st: &backlot_bridge::LiveFrameCaptureStatus,
    format: OutputFormat,
) -> ExitCode {
    if matches!(format, OutputFormat::Json) {
        println!(
            "{}",
            serde_json::to_string_pretty(st).unwrap_or_else(|_| "{}".into())
        );
    } else {
        println!(
            "FrameCapture #{} | backend={} | active={} done={} | frames={}/{} (written={}, dropped={}) | {}x{} -> {}",
            st.session_id,
            if st.backend.is_empty() { "pending" } else { &st.backend },
            st.active,
            st.done,
            st.captured_frames,
            st.target_frames,
            st.written_frames,
            st.dropped_frames,
            st.width,
            st.height,
            st.out_dir
        );
        if let Some(ref err) = st.error {
            eprintln!("  error: {err}");
        }
    }
    if st.error.is_none() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameCaptureRequest<'a> {
    pub(crate) port: u16,
    pub(crate) out_dir_raw: &'a str,
    pub(crate) frame_count: u32,
    pub(crate) fps: u32,
    pub(crate) max_width: u32,
    pub(crate) timeout_sec: u32,
    pub(crate) no_wait: bool,
    pub(crate) timeout: Duration,
}

pub(crate) const DEFAULT_SCREENSHOT_MAX_WIDTH: u32 = 1280;
pub(crate) const DEFAULT_SCREENSHOT_TIMEOUT_SEC: u32 = 10;

/// Request for the single-frame capture behind `live screenshot` (shared with `live cycle`).
pub(crate) fn screenshot_request(
    port: u16,
    out_dir_raw: &str,
    max_width: u32,
    timeout_sec: u32,
    no_wait: bool,
    timeout: Duration,
) -> FrameCaptureRequest<'_> {
    FrameCaptureRequest {
        port,
        out_dir_raw,
        frame_count: 1,
        fps: 15,
        max_width,
        timeout_sec: timeout_sec.max(2),
        no_wait,
        timeout,
    }
}

fn run_frame_capture(req: FrameCaptureRequest<'_>, format: OutputFormat) -> ExitCode {
    let no_wait = req.no_wait;
    let status = match execute_frame_capture(&req) {
        Ok(status) => status,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let code = render_capture_status(&status, format);
    if no_wait || (status.written_frames > 0 && status.error.is_none()) {
        code
    } else {
        ExitCode::FAILURE
    }
}

/// Start a frame capture over Studio IPC and (unless `no_wait`) poll it to completion, without
/// printing. `Err` is a transport / protocol failure; a capture that started but did not finish
/// cleanly is returned as `Ok` with `error` set or `written_frames == 0`.
pub(crate) fn execute_frame_capture(
    req: &FrameCaptureRequest<'_>,
) -> Result<backlot_bridge::LiveFrameCaptureStatus, String> {
    let FrameCaptureRequest {
        port,
        out_dir_raw,
        frame_count,
        fps,
        max_width,
        timeout_sec,
        no_wait,
        timeout,
    } = *req;
    let out_dir = std::path::PathBuf::from(out_dir_raw);
    let abs_out_dir = if out_dir.is_absolute() {
        out_dir
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(out_dir)
    };

    let start_resp = send_ipc_request(
        port,
        &StudioIpcRequest::StartFrameCapture {
            out_dir: abs_out_dir.to_string_lossy().into_owned(),
            frame_count,
            fps,
            max_width,
        },
        timeout,
    );
    let mut status = match start_resp {
        Ok(StudioIpcResponse::FrameCaptureStatus(st)) => st,
        Ok(StudioIpcResponse::Error { message }) => {
            return Err(format!("live capture failed: {message}"));
        }
        Ok(other) => {
            return Err(format!("unexpected IPC response: {other:?}"));
        }
        Err(err) => {
            return Err(format!(
                "failed to connect to live Backlot IPC on 127.0.0.1:{port}: {err}"
            ));
        }
    };
    if status.error.is_some() || no_wait {
        return Ok(status);
    }

    let deadline = std::time::Instant::now() + Duration::from_secs(u64::from(timeout_sec));
    while !status.done && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        match send_ipc_request(port, &StudioIpcRequest::GetFrameCaptureStatus, timeout) {
            Ok(StudioIpcResponse::FrameCaptureStatus(st)) => status = st,
            Ok(StudioIpcResponse::Error { message }) => {
                return Err(format!("live capture status error: {message}"));
            }
            Ok(other) => {
                return Err(format!("unexpected IPC status response: {other:?}"));
            }
            Err(err) => {
                return Err(format!("lost connection to live Backlot IPC: {err}"));
            }
        }
    }

    if !status.done {
        if let Ok(StudioIpcResponse::FrameCaptureStatus(stopped)) =
            send_ipc_request(port, &StudioIpcRequest::StopFrameCapture, timeout)
        {
            status = stopped;
        }
        if status.written_frames == 0 {
            status.error = Some(format!(
                "timed out after {timeout_sec}s with 0 captured frames (is Present hook active?)"
            ));
        }
    }
    Ok(status)
}

fn cmd_live_capture(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(out_dir_raw) = parse_str_flag(args, "--out-dir") else {
        eprintln!("usage: backlot-cli live capture --out-dir <DIR> [--frames 60] [--fps 15] [--max-width 960] [--timeout-sec 20] [--no-wait] [--port 7879] [--format human|json]");
        return ExitCode::FAILURE;
    };
    let frame_count = parse_u32_flag(args, "--frames", 60);
    let fps = parse_u32_flag(args, "--fps", 15);
    let max_width = parse_u32_flag(args, "--max-width", 960);
    let timeout_sec = parse_u32_flag(args, "--timeout-sec", 20).max(2);
    let no_wait = args.iter().any(|a| a == "--no-wait");
    run_frame_capture(
        FrameCaptureRequest {
            port,
            out_dir_raw: &out_dir_raw,
            frame_count,
            fps,
            max_width,
            timeout_sec,
            no_wait,
            timeout,
        },
        format,
    )
}

fn cmd_live_screenshot(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let out_dir_raw =
        parse_str_flag(args, "--out-dir").unwrap_or_else(|| "target/live-screenshots".to_string());
    let max_width = parse_u32_flag(args, "--max-width", DEFAULT_SCREENSHOT_MAX_WIDTH);
    let timeout_sec = parse_u32_flag(args, "--timeout-sec", DEFAULT_SCREENSHOT_TIMEOUT_SEC);
    let no_wait = args.iter().any(|a| a == "--no-wait");
    run_frame_capture(
        screenshot_request(port, &out_dir_raw, max_width, timeout_sec, no_wait, timeout),
        format,
    )
}

fn cmd_live_capture_status(port: u16, timeout: Duration, format: OutputFormat) -> ExitCode {
    match send_ipc_request(port, &StudioIpcRequest::GetFrameCaptureStatus, timeout) {
        Ok(StudioIpcResponse::FrameCaptureStatus(st)) => render_capture_status(&st, format),
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("capture-status error: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to connect to live Backlot IPC on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_live_capture_stop(port: u16, timeout: Duration, format: OutputFormat) -> ExitCode {
    match send_ipc_request(port, &StudioIpcRequest::StopFrameCapture, timeout) {
        Ok(StudioIpcResponse::FrameCaptureStatus(st)) => render_capture_status(&st, format),
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("capture-stop error: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to connect to live Backlot IPC on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Live skeleton + prop-geometry probing can take noticeably longer than a status ping.
const RIG_CALIBRATION_TIMEOUT: Duration = Duration::from_secs(5);

/// Split a `--props m1,m2,...` value into trimmed, non-empty model names.
fn parse_prop_models(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Engine-agnostic one-glance summary of an exported [`RigCalibration`].
fn summarize_rig_calibration(calib: &RigCalibration, out: &str) -> serde_json::Value {
    let sockets: Vec<&str> = calib
        .prop_sockets
        .iter()
        .map(|s| s.bone_name.as_str())
        .collect();
    let landmarks: Vec<&str> = calib.landmarks.iter().map(|l| l.id.as_str()).collect();
    let props: Vec<&str> = calib
        .prop_geometries
        .iter()
        .map(|p| p.model_name.as_str())
        .collect();
    serde_json::json!({
        "out": out,
        "engine_profile": calib.engine_profile,
        "game_build": calib.game_build,
        "actor_handle": calib.actor_handle,
        "bone_count": calib.bones.len(),
        "total_bones": calib.total_bones,
        "sub_skeleton_count": calib.sub_skeletons.len(),
        "prop_sockets": sockets,
        "landmarks": landmarks,
        "prop_geometries": props,
    })
}

fn cmd_live_export_rig_calibration(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    const USAGE: &str = "usage: backlot-cli live export-rig-calibration [--actor <handle>] --out <path> [--props <m1,m2,...>] [--port 7879] [--format human|json]";
    let Some(out_raw) = parse_str_flag(args, "--out") else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    let actor_raw = parse_u32_flag(args, "--actor", 0);
    let prop_models = parse_str_flag(args, "--props")
        .map(|raw| parse_prop_models(&raw))
        .unwrap_or_default();

    let resp = send_ipc_request(
        port,
        &StudioIpcRequest::ExportRigCalibration {
            actor_raw,
            prop_models,
        },
        timeout,
    );
    let calib = match resp {
        Ok(StudioIpcResponse::RigCalibration(calib)) => *calib,
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("export-rig-calibration failed: {message}");
            return ExitCode::FAILURE;
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            return ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("failed to export rig calibration from 127.0.0.1:{port}: {err}");
            return ExitCode::FAILURE;
        }
    };

    let out_path = std::path::PathBuf::from(out_raw);
    let mut bytes = match serde_json::to_vec_pretty(&calib) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("failed to serialize rig calibration: {err}");
            return ExitCode::FAILURE;
        }
    };
    bytes.push(b'\n');
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(err) = std::fs::create_dir_all(parent) {
            eprintln!("failed to create {}: {err}", parent.display());
            return ExitCode::FAILURE;
        }
    }
    if let Err(err) = write_file_atomic(&out_path, &bytes) {
        eprintln!("failed to write {}: {err}", out_path.display());
        return ExitCode::FAILURE;
    }

    let summary = summarize_rig_calibration(&calib, &out_path.to_string_lossy());
    if matches!(format, OutputFormat::Json) {
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_else(|_| "{}".into())
        );
    } else {
        let join = |key: &str| -> String {
            summary[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default()
        };
        println!(
            "Rig calibration [{}] build={} actor={} -> {}",
            calib.engine_profile,
            calib.game_build,
            calib.actor_handle,
            out_path.display()
        );
        println!(
            "  bones={} (total={}) sub-skeletons={} scale={:.3}",
            calib.bones.len(),
            calib.total_bones,
            calib.sub_skeletons.len(),
            calib.skel_scale
        );
        println!("  PH_* sockets ({}): {}", calib.prop_sockets.len(), join("prop_sockets"));
        println!("  facial landmarks ({}): {}", calib.landmarks.len(), join("landmarks"));
        println!(
            "  prop geometries ({}): {}",
            calib.prop_geometries.len(),
            join("prop_geometries")
        );
    }
    ExitCode::SUCCESS
}

fn parse_custom_body_request(args: &[String]) -> Result<StudioIpcRequest, String> {
    let clear = args.iter().any(|a| a == "--clear");
    let hide_vanilla = args.iter().any(|a| a == "--hide-vanilla");
    let cutaway_mode = args.iter().any(|a| a == "--cutaway");
    let bmesh_path = if clear {
        None
    } else {
        let raw = parse_str_flag(args, "--bmesh").ok_or_else(|| {
            "missing `--bmesh <path>` (or pass `--clear` to restore vanilla actor)".to_string()
        })?;
        Some(raw)
    };
    let actor_handle = match parse_str_flag(args, "--actor").as_deref() {
        None | Some("target") | Some("npc") | Some("0") => 0,
        Some("player") => 1,
        Some(raw) => parse_int_literal(raw)
            .map(|v| v as u64)
            .map_err(|e| format!("invalid `--actor` value `{raw}`: {e}"))?,
    };
    Ok(StudioIpcRequest::SetActorCustomBody {
        actor_handle,
        bmesh_path,
        hide_vanilla,
        cutaway_mode,
    })
}

fn cmd_live_custom_body(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let req = match parse_custom_body_request(args) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("usage: backlot-cli live custom-body [--actor <raw|target|player>] (--bmesh <path> | --clear) [--hide-vanilla] [--cutaway] [--port 7879] [--format human|json]\nerror: {msg}");
            return ExitCode::FAILURE;
        }
    };
    match send_ipc_request(port, &req, timeout) {
        Ok(StudioIpcResponse::CustomBodyStatus {
            ok,
            actor_handle,
            active,
            vertex_count,
            morph_count,
            gpu_compute_active,
            message,
        }) => {
            if matches!(format, OutputFormat::Json) {
                let payload = serde_json::json!({
                    "ok": ok,
                    "actor_handle": actor_handle,
                    "active": active,
                    "vertex_count": vertex_count,
                    "morph_count": morph_count,
                    "gpu_compute_active": gpu_compute_active,
                    "message": message,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
                );
            } else {
                println!(
                    "CustomBody actor={} active={} verts={} morphs={} gpu_compute={} | {}",
                    actor_handle, active, vertex_count, morph_count, gpu_compute_active, message
                );
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("custom-body failed: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to reach Backlot IPC on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

fn send_ipc_action_ack(
    port: u16,
    req: &StudioIpcRequest,
    timeout: Duration,
    format: OutputFormat,
    op_label: &str,
) -> ExitCode {
    match send_ipc_request(port, req, timeout) {
        Ok(StudioIpcResponse::ActionAck { ok, message }) => {
            if matches!(format, OutputFormat::Json) {
                println!("{}", serde_json::json!({ "ok": ok, "message": message }));
            } else {
                println!("{message}");
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Ok(StudioIpcResponse::Error { message }) => {
            eprintln!("{op_label} failed: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("unexpected IPC response: {other:?}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("failed to reach Backlot IPC on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

fn parse_actor_handle_token(tok: &str) -> Result<u32, String> {
    match tok.trim().to_ascii_lowercase().as_str() {
        "player" => Ok(1),
        "target" | "npc" => Ok(0),
        _ => match parse_int_literal(tok) {
            Ok(v) if v >= 0 && v <= i64::from(u32::MAX) => Ok(v as u32),
            Ok(_) => Err(format!("actor handle `{tok}` out of u32 range")),
            Err(e) => Err(format!("invalid actor token `{tok}`: {e}")),
        },
    }
}

fn parse_optional_scene_id(args: &[String]) -> Result<Option<u64>, String> {
    match parse_str_flag(args, "--scene-id") {
        Some(raw) => parse_u64_hex_or_dec(&raw).map(Some),
        None => Ok(None),
    }
}

fn parse_vec3_csv(raw: &str) -> Result<[f32; 3], String> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(format!("expected x,y,z triplet, got `{raw}`"));
    }
    let mut out = [0.0_f32; 3];
    for (i, p) in parts.iter().enumerate() {
        let v: f32 = p
            .parse()
            .map_err(|_| format!("invalid float `{p}` in `{raw}`"))?;
        if !v.is_finite() {
            return Err(format!("non-finite float `{p}` in `{raw}`"));
        }
        out[i] = v;
    }
    Ok(out)
}

fn cmd_live_start_scene(
    port: u16,
    args: &[String],
    tail: &[&str],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(&scene_id) = tail.first() else {
        eprintln!("usage: backlot-cli live start-scene <scene_id> [--actors <h1,h2>] [--port 7879] [--format human|json]");
        return ExitCode::FAILURE;
    };
    let mut actor_handles = Vec::new();
    if let Some(raw) = parse_str_flag(args, "--actors") {
        for tok in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match parse_actor_handle_token(tok) {
                Ok(h) => actor_handles.push(h),
                Err(e) => {
                    eprintln!("invalid `--actors`: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    let req = StudioIpcRequest::StartScene {
        scene_id: scene_id.to_string(),
        actor_handles,
    };
    send_ipc_action_ack(port, &req, timeout, format, "start-scene")
}

fn cmd_live_stop_scene(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let scene_id = match parse_optional_scene_id(args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("invalid `--scene-id`: {e}");
            return ExitCode::FAILURE;
        }
    };
    let req = StudioIpcRequest::StopScene { scene_id };
    send_ipc_action_ack(port, &req, timeout, format, "stop-scene")
}

fn emit_test_actor_json_or_human(
    format: OutputFormat,
    ok: bool,
    state: &str,
    handle_raw: Option<u32>,
    handle_gen: Option<u32>,
    preset: Option<&str>,
    message: &str,
) {
    if matches!(format, OutputFormat::Json) {
        let payload = serde_json::json!({
            "ok": ok,
            "state": state,
            "handle_raw": handle_raw,
            "handle_gen": handle_gen,
            "preset": preset,
            "message": message,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
        );
    } else if ok {
        match handle_raw {
            Some(raw) => println!(
                "test-actor state={state} handle={raw} gen={} preset={} — {message}",
                handle_gen.unwrap_or(1),
                preset.unwrap_or("-")
            ),
            None => println!(
                "test-actor state={state} preset={} — {message}",
                preset.unwrap_or("-")
            ),
        }
    } else {
        eprintln!("test-actor failed ({state}): {message}");
    }
}

fn cmd_live_test_actor(
    port: u16,
    args: &[String],
    tail: &[&str],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(&raw_action) = tail.first() else {
        let msg = "usage: backlot-cli live test-actor <spawn|poll|remove|status> [--preset <id>] [--outfit <n>] [--distance <m>] [--wait-sec <n>] [--port 7879] [--format human|json]";
        emit_test_actor_json_or_human(format, false, "error", None, None, None, msg);
        return ExitCode::FAILURE;
    };
    let action = raw_action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "spawn" | "poll" | "remove" | "status") {
        let msg = format!(
            "invalid test-actor action `{raw_action}` (expected spawn, poll, remove, or status)"
        );
        emit_test_actor_json_or_human(format, false, "error", None, None, None, &msg);
        return ExitCode::FAILURE;
    }

    let preset = parse_str_flag(args, "--preset");
    let outfit_preset = match parse_str_flag(args, "--outfit") {
        Some(raw) => match raw.trim().parse::<i32>() {
            Ok(v) if v >= 0 => Some(v),
            _ => {
                let msg = format!("invalid `--outfit` value `{raw}` (expected non-negative integer)");
                emit_test_actor_json_or_human(
                    format,
                    false,
                    "error",
                    None,
                    None,
                    preset.as_deref(),
                    &msg,
                );
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let distance_m = match parse_str_flag(args, "--distance") {
        Some(raw) => match raw.trim().parse::<f32>() {
            Ok(v) if v.is_finite() => Some(v),
            _ => {
                let msg = format!("invalid `--distance` value `{raw}` (expected finite meters)");
                emit_test_actor_json_or_human(
                    format,
                    false,
                    "error",
                    None,
                    None,
                    preset.as_deref(),
                    &msg,
                );
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let wait_sec = match parse_str_flag(args, "--wait-sec") {
        Some(raw) => match raw.trim().parse::<f64>() {
            Ok(v) if v.is_finite() && v >= 0.0 => Some(v),
            _ => {
                let msg = format!("invalid `--wait-sec` value `{raw}` (expected non-negative seconds)");
                emit_test_actor_json_or_human(
                    format,
                    false,
                    "error",
                    None,
                    None,
                    preset.as_deref(),
                    &msg,
                );
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };

    let req = StudioIpcRequest::TestActor {
        action: action.clone(),
        preset: preset.clone(),
        outfit_preset,
        distance_m,
    };
    let mut resp = match send_ipc_request(port, &req, timeout) {
        Ok(r) => r,
        Err(err) => {
            let msg = format!("failed to reach Backlot IPC on 127.0.0.1:{port}: {err}");
            emit_test_actor_json_or_human(
                format,
                false,
                "error",
                None,
                None,
                preset.as_deref(),
                &msg,
            );
            return ExitCode::FAILURE;
        }
    };

    if action == "spawn" {
        if let Some(secs) = wait_sec.filter(|&s| s > 0.0) {
            let deadline = std::time::Instant::now() + Duration::from_secs_f64(secs);
            while let StudioIpcResponse::TestActorStatus {
                ok: true,
                ref state,
                ..
            } = resp
            {
                if state != "loading" {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    let msg = format!(
                        "timed out after {secs:.1}s waiting for test actor `{}` to finish loading",
                        preset.as_deref().unwrap_or("female_default")
                    );
                    emit_test_actor_json_or_human(
                        format,
                        false,
                        "timeout",
                        None,
                        None,
                        preset.as_deref(),
                        &msg,
                    );
                    return ExitCode::FAILURE;
                }
                std::thread::sleep(Duration::from_millis(50));
                let poll_req = StudioIpcRequest::TestActor {
                    action: "poll".into(),
                    preset: None,
                    outfit_preset: None,
                    distance_m: None,
                };
                resp = match send_ipc_request(port, &poll_req, timeout) {
                    Ok(r) => r,
                    Err(err) => {
                        let msg =
                            format!("IPC poll failed while waiting for test actor: {err}");
                        emit_test_actor_json_or_human(
                            format,
                            false,
                            "error",
                            None,
                            None,
                            preset.as_deref(),
                            &msg,
                        );
                        return ExitCode::FAILURE;
                    }
                };
            }
        }
    }

    match resp {
        StudioIpcResponse::TestActorStatus {
            ok,
            state,
            handle_raw,
            handle_gen,
            preset: resp_preset,
            message,
        } => {
            let ready_missing_handle = action == "spawn"
                && wait_sec.is_some_and(|s| s > 0.0)
                && (state != "ready" || handle_raw.is_none());
            let final_ok = ok && !ready_missing_handle;
            emit_test_actor_json_or_human(
                format,
                final_ok,
                &state,
                handle_raw,
                handle_gen,
                resp_preset.as_deref().or(preset.as_deref()),
                &message,
            );
            if final_ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        StudioIpcResponse::Error { message } => {
            emit_test_actor_json_or_human(
                format,
                false,
                "error",
                None,
                None,
                preset.as_deref(),
                &message,
            );
            ExitCode::FAILURE
        }
        other => {
            let msg = format!("unexpected IPC response: {other:?}");
            emit_test_actor_json_or_human(
                format,
                false,
                "error",
                None,
                None,
                preset.as_deref(),
                &msg,
            );
            ExitCode::FAILURE
        }
    }
}

fn emit_reset_stage_json_or_human(
    format: OutputFormat,
    ok: bool,
    anchor_pos: Option<[f32; 3]>,
    anchor_heading_deg: Option<f32>,
    message: &str,
) {
    if matches!(format, OutputFormat::Json) {
        let payload = serde_json::json!({
            "ok": ok,
            "anchor_pos": anchor_pos,
            "anchor_heading_deg": anchor_heading_deg,
            "message": message,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
        );
    } else if ok {
        println!("{message}");
    } else {
        eprintln!("reset-stage failed: {message}");
    }
}

fn cmd_live_reset_stage(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let anchor_pos = match parse_str_flag(args, "--pos") {
        Some(raw) => match parse_vec3_csv(&raw) {
            Ok(v) => Some(v),
            Err(e) => {
                let msg = format!("invalid `--pos`: {e}");
                emit_reset_stage_json_or_human(format, false, None, None, &msg);
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let anchor_heading_deg = match parse_str_flag(args, "--heading") {
        Some(raw) => match raw.trim().parse::<f32>() {
            Ok(v) if v.is_finite() => Some(v),
            _ => {
                let msg = format!("invalid `--heading` value `{raw}` (expected finite degrees)");
                emit_reset_stage_json_or_human(format, false, None, None, &msg);
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let req = StudioIpcRequest::ResetBenchStage {
        anchor_pos,
        anchor_heading_deg,
    };
    match send_ipc_request(port, &req, timeout) {
        Ok(StudioIpcResponse::BenchStageStatus {
            ok,
            anchor_pos,
            anchor_heading_deg,
            message,
        }) => {
            emit_reset_stage_json_or_human(format, ok, anchor_pos, anchor_heading_deg, &message);
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Ok(StudioIpcResponse::Error { message }) => {
            emit_reset_stage_json_or_human(format, false, None, None, &message);
            ExitCode::FAILURE
        }
        Ok(other) => {
            let msg = format!("unexpected IPC response: {other:?}");
            emit_reset_stage_json_or_human(format, false, None, None, &msg);
            ExitCode::FAILURE
        }
        Err(err) => {
            let msg = format!("failed to reach Backlot IPC on 127.0.0.1:{port}: {err}");
            emit_reset_stage_json_or_human(format, false, None, None, &msg);
            ExitCode::FAILURE
        }
    }
}

/// Structured trace verification report produced by `backlot-cli live verify-scene` (W6.1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SceneTraceVerifyReport {
    pub scene_id: String,
    pub passed: bool,
    pub total_entries: usize,
    pub prop_attach_ok: usize,
    pub prop_attach_failed: usize,
    pub hold_settle_count: usize,
    pub hold_repin_count: usize,
    pub max_repins_allowed: usize,
    pub failed_ops: Vec<String>,
    pub violations: Vec<String>,
}

/// Evaluate a captured live native trace window against Backlot's showcase stability invariants:
/// - Zero failed `PROP_ATTACH` / `PROP_REATTACH` entries (and at least one ok when required),
/// - Bounded `HOLD_REPIN` drift (`<= max_repins`),
/// - Clean scene teardown (`STOP_ANIM_TASK`, `PROP_DETACH`, `HOLD_RELEASE`) with zero failed ops.
pub fn evaluate_live_scene_trace(
    scene_id: &str,
    entries: &[backlot_bridge::LiveNativeTraceEntry],
    max_repins: usize,
    require_prop_attach: bool,
) -> SceneTraceVerifyReport {
    let mut prop_attach_ok = 0usize;
    let mut prop_attach_failed = 0usize;
    let mut hold_settle_count = 0usize;
    let mut hold_repin_count = 0usize;
    let mut failed_ops = Vec::new();
    let mut violations = Vec::new();

    for e in entries {
        match e.op.as_str() {
            "PROP_ATTACH" | "PROP_REATTACH" => {
                if e.ok {
                    prop_attach_ok += 1;
                } else {
                    prop_attach_failed += 1;
                }
            }
            "HOLD_SETTLE" => {
                if e.ok {
                    hold_settle_count += 1;
                }
            }
            "HOLD_REPIN" => {
                hold_repin_count += 1;
            }
            _ => {}
        }
        if !e.ok {
            failed_ops.push(format!("#{} {} ({})", e.seq, e.op, e.detail));
        }
    }

    if require_prop_attach && prop_attach_ok == 0 {
        violations.push("expected at least one successful PROP_ATTACH or PROP_REATTACH".into());
    }
    if prop_attach_failed > 0 {
        violations.push(format!("{prop_attach_failed} failed PROP_ATTACH/PROP_REATTACH op(s)"));
    }
    if hold_repin_count > max_repins {
        violations.push(format!(
            "excessive HOLD_REPIN count: {hold_repin_count} > allowed {max_repins}"
        ));
    }
    if !failed_ops.is_empty() {
        violations.push(format!("{} native trace op(s) reported ok=false", failed_ops.len()));
    }

    SceneTraceVerifyReport {
        scene_id: scene_id.to_string(),
        passed: violations.is_empty(),
        total_entries: entries.len(),
        prop_attach_ok,
        prop_attach_failed,
        hold_settle_count,
        hold_repin_count,
        max_repins_allowed: max_repins,
        failed_ops,
        violations,
    }
}

fn cmd_live_verify_scene(
    port: u16,
    args: &[String],
    tail: &[&str],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(&scene_id) = tail.first() else {
        eprintln!(
            "usage: backlot-cli live verify-scene <scene_id> [--duration-sec 5] [--max-repins 3] [--require-prop-attach] [--port 7879] [--format human|json]"
        );
        return ExitCode::FAILURE;
    };
    let duration_sec = parse_str_flag(args, "--duration-sec")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(5)
        .clamp(1, 60);
    let max_repins = parse_str_flag(args, "--max-repins")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(3);
    let require_prop_attach = args.iter().any(|a| a == "--require-prop-attach");

    // 1. Capture baseline native trace sequence number before starting the scene.
    let baseline_seq = match send_ipc_request(port, &StudioIpcRequest::GetNativeTrace { limit: 64 }, timeout) {
        Ok(StudioIpcResponse::NativeTrace { entries }) => {
            entries.iter().map(|e| e.seq).max().unwrap_or(0)
        }
        Ok(other) => {
            eprintln!("unexpected baseline trace IPC response: {other:?}");
            return ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("failed to reach Backlot IPC on 127.0.0.1:{port}: {err}");
            return ExitCode::FAILURE;
        }
    };

    // 2. Start scene via Studio IPC.
    match send_ipc_request(
        port,
        &StudioIpcRequest::StartScene {
            scene_id: scene_id.to_string(),
            actor_handles: Vec::new(),
        },
        timeout,
    ) {
        Ok(StudioIpcResponse::ActionAck { ok: true, .. }) => {}
        Ok(StudioIpcResponse::ActionAck { ok: false, message }) => {
            eprintln!("failed to start scene `{scene_id}`: {message}");
            return ExitCode::FAILURE;
        }
        Ok(other) => {
            eprintln!("unexpected start-scene response: {other:?}");
            return ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("start-scene IPC error: {err}");
            return ExitCode::FAILURE;
        }
    }

    // 3. Let the scene play for the requested window, then stop cleanly.
    std::thread::sleep(Duration::from_secs(duration_sec));
    let _ = send_ipc_request(port, &StudioIpcRequest::StopScene { scene_id: None }, timeout);
    std::thread::sleep(Duration::from_millis(500));

    // 4. Fetch post-scene native trace and filter entries strictly newer than `baseline_seq`.
    let entries = match send_ipc_request(port, &StudioIpcRequest::GetNativeTrace { limit: 256 }, timeout) {
        Ok(StudioIpcResponse::NativeTrace { entries }) => entries
            .into_iter()
            .filter(|e| e.seq > baseline_seq)
            .collect::<Vec<_>>(),
        Ok(other) => {
            eprintln!("unexpected post-scene trace IPC response: {other:?}");
            return ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("post-scene trace IPC error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let report = evaluate_live_scene_trace(scene_id, &entries, max_repins, require_prop_attach);
    if matches!(format, OutputFormat::Json) {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
        );
    } else {
        println!(
            "verify-scene `{}`: {} (entries={} prop_attach_ok={} hold_settle={} hold_repin={}/{})",
            report.scene_id,
            if report.passed { "PASS" } else { "FAIL" },
            report.total_entries,
            report.prop_attach_ok,
            report.hold_settle_count,
            report.hold_repin_count,
            report.max_repins_allowed
        );
        for v in &report.violations {
            println!("  [FAIL] {v}");
        }
    }

    if report.passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_live_direct_touch(
    port: u16,
    args: &[String],
    tail: &[&str],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(&action) = tail.first() else {
        eprintln!("usage: backlot-cli live direct-touch <grab|release|impulse> --bone <name> [--actor <player|target|id>] [--target <x,y,z>] [--impulse <ix,iy,iz>] [--stiffness <f>] [--scene-id <id>]");
        return ExitCode::FAILURE;
    };
    let scene_id = match parse_optional_scene_id(args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("invalid `--scene-id`: {e}");
            return ExitCode::FAILURE;
        }
    };
    let actor_handle = match parse_str_flag(args, "--actor") {
        Some(raw) => match parse_actor_handle_token(&raw) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("invalid `--actor`: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => 1,
    };
    let Some(bone_name) = parse_str_flag(args, "--bone").filter(|b| !b.trim().is_empty()) else {
        eprintln!("missing `--bone <name>` (e.g. SKEL_R_Hand)");
        return ExitCode::FAILURE;
    };

    match action.to_ascii_lowercase().as_str() {
        "grab" => {
            let Some(raw_t) = parse_str_flag(args, "--target") else {
                eprintln!("grab requires `--target x,y,z`");
                return ExitCode::FAILURE;
            };
            let target_world = match parse_vec3_csv(&raw_t) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("invalid `--target`: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let stiffness_scale = match parse_str_flag(args, "--stiffness") {
                Some(raw_s) => match raw_s.trim().parse::<f32>() {
                    Ok(v) if v.is_finite() && v > 0.0 => Some(v),
                    _ => {
                        eprintln!("invalid `--stiffness`: {raw_s}");
                        return ExitCode::FAILURE;
                    }
                },
                None => None,
            };
            let req = StudioIpcRequest::DirectTouchGrab {
                scene_id,
                actor_handle,
                bone_name,
                target_world,
                stiffness_scale,
                release: false,
            };
            send_ipc_action_ack(port, &req, timeout, format, "direct-touch grab")
        }
        "release" => {
            let req = StudioIpcRequest::DirectTouchGrab {
                scene_id,
                actor_handle,
                bone_name,
                target_world: [0.0; 3],
                stiffness_scale: None,
                release: true,
            };
            send_ipc_action_ack(port, &req, timeout, format, "direct-touch release")
        }
        "impulse" => {
            let Some(raw_i) = parse_str_flag(args, "--impulse") else {
                eprintln!("impulse requires `--impulse ix,iy,iz`");
                return ExitCode::FAILURE;
            };
            let impulse_ns = match parse_vec3_csv(&raw_i) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("invalid `--impulse`: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let req = StudioIpcRequest::DirectTouchImpulse {
                scene_id,
                actor_handle,
                bone_name,
                impulse_ns,
            };
            send_ipc_action_ack(port, &req, timeout, format, "direct-touch impulse")
        }
        other => {
            eprintln!("unknown direct-touch action `{other}` (expected grab|release|impulse)");
            ExitCode::FAILURE
        }
    }
}

fn cmd_live_tether(
    port: u16,
    args: &[String],
    tail: &[&str],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(&action) = tail.first() else {
        eprintln!("usage: backlot-cli live tether <set|remove> --id <u64> [--actor <player|target|id> --bone <name> --anchor <x,y,z> --length <m>] [--compliance <f>] [--scene-id <id>]");
        return ExitCode::FAILURE;
    };
    let scene_id = match parse_optional_scene_id(args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("invalid `--scene-id`: {e}");
            return ExitCode::FAILURE;
        }
    };
    let Some(raw_id) = parse_str_flag(args, "--id") else {
        eprintln!("tether requires `--id <u64>`");
        return ExitCode::FAILURE;
    };
    let tether_id = match parse_u64_hex_or_dec(&raw_id) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("invalid `--id`: {e}");
            return ExitCode::FAILURE;
        }
    };

    match action.to_ascii_lowercase().as_str() {
        "remove" => {
            let req = StudioIpcRequest::XpbdTether {
                scene_id,
                tether_id,
                actor_handle: 0,
                bone_name: String::new(),
                anchor_world: [0.0; 3],
                max_length_m: 0.0,
                compliance: 0.0,
                remove: true,
            };
            send_ipc_action_ack(port, &req, timeout, format, "tether remove")
        }
        "set" => {
            let actor_handle = match parse_str_flag(args, "--actor") {
                Some(raw) => match parse_actor_handle_token(&raw) {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("invalid `--actor`: {e}");
                        return ExitCode::FAILURE;
                    }
                },
                None => 1,
            };
            let Some(bone_name) =
                parse_str_flag(args, "--bone").filter(|b| !b.trim().is_empty())
            else {
                eprintln!("tether set requires `--bone <name>`");
                return ExitCode::FAILURE;
            };
            let Some(raw_anchor) = parse_str_flag(args, "--anchor") else {
                eprintln!("tether set requires `--anchor x,y,z`");
                return ExitCode::FAILURE;
            };
            let anchor_world = match parse_vec3_csv(&raw_anchor) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("invalid `--anchor`: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let Some(raw_len) = parse_str_flag(args, "--length") else {
                eprintln!("tether set requires `--length <meters>`");
                return ExitCode::FAILURE;
            };
            let max_length_m = match raw_len.trim().parse::<f32>() {
                Ok(v) if v.is_finite() && v >= 0.0 => v,
                _ => {
                    eprintln!("invalid `--length`: {raw_len}");
                    return ExitCode::FAILURE;
                }
            };
            let compliance = match parse_str_flag(args, "--compliance") {
                Some(raw_c) => match raw_c.trim().parse::<f32>() {
                    Ok(v) if v.is_finite() && v >= 0.0 => v,
                    _ => {
                        eprintln!("invalid `--compliance`: {raw_c}");
                        return ExitCode::FAILURE;
                    }
                },
                None => 0.0,
            };
            let req = StudioIpcRequest::XpbdTether {
                scene_id,
                tether_id,
                actor_handle,
                bone_name,
                anchor_world,
                max_length_m,
                compliance,
                remove: false,
            };
            send_ipc_action_ack(port, &req, timeout, format, "tether set")
        }
        other => {
            eprintln!("unknown tether action `{other}` (expected set|remove)");
            ExitCode::FAILURE
        }
    }
}

fn cmd_live_compose(
    port: u16,
    args: &[String],
    tail: &[&str],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let Some(&action_raw) = tail.first() else {
        eprintln!("usage: backlot-cli live compose <start|keyframe|delete-keyframe|scrub|export|stop> [--clip-id <id>] [--pack-id <id>] [--fps <n>] [--loop] [--time <sec>] [--out-dir <dir>] [--roles <r1,r2>]");
        return ExitCode::FAILURE;
    };
    let action = match action_raw.trim().to_ascii_lowercase().as_str() {
        "delete-keyframe" => "delete_keyframe".to_string(),
        other if matches!(other, "start" | "stop" | "keyframe" | "delete_keyframe" | "scrub" | "export") => {
            other.to_string()
        }
        other => {
            eprintln!("unknown compose action `{other}` (expected start|keyframe|delete-keyframe|scrub|export|stop)");
            return ExitCode::FAILURE;
        }
    };

    let clip_id = parse_str_flag(args, "--clip-id");
    let pack_id = parse_str_flag(args, "--pack-id");
    let fps = match parse_str_flag(args, "--fps") {
        Some(raw) => match raw.trim().parse::<u16>() {
            Ok(v) if (1..=240).contains(&v) => Some(v),
            _ => {
                eprintln!("invalid `--fps`: {raw} (expected 1..=240)");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let looping = if args.iter().any(|a| a == "--loop" || a == "--looping") {
        Some(true)
    } else {
        None
    };
    let time_sec = match parse_str_flag(args, "--time") {
        Some(raw) => match raw.trim().parse::<f32>() {
            Ok(v) if v.is_finite() && v >= 0.0 => Some(v),
            _ => {
                eprintln!("invalid `--time`: {raw}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let out_dir = parse_str_flag(args, "--out-dir");
    let roles = parse_str_flag(args, "--roles")
        .map(|s| {
            s.split(',')
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let req = StudioIpcRequest::PoseComposer {
        action: action.clone(),
        clip_id,
        pack_id,
        fps,
        looping,
        time_sec,
        out_dir,
        roles,
    };
    send_ipc_action_ack(port, &req, timeout, format, &format!("compose {action}"))
}

fn cmd_live_pre_expr_test(
    port: u16,
    args: &[String],
    timeout: Duration,
    format: OutputFormat,
) -> ExitCode {
    let mut actor_raw: u32 = 0;
    let mut bones: Vec<PreExprTestBone> = Vec::new();
    let mut additive = false;
    let mut clear = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--actor" if i + 1 < args.len() => {
                actor_raw = args[i + 1].parse::<u32>().unwrap_or(0);
                i += 2;
            }
            "--bone" if i + 1 < args.len() => {
                let spec = &args[i + 1];
                let Some((name, vals)) = spec.split_once(':') else {
                    eprintln!("invalid --bone `{spec}` (expected NAME:rx,ry,rz)");
                    return ExitCode::FAILURE;
                };
                let parts: Vec<&str> = vals.split(',').collect();
                if parts.len() != 3 {
                    eprintln!("invalid --bone `{spec}` (expected 3 comma-separated degrees)");
                    return ExitCode::FAILURE;
                }
                let Ok(rx) = parts[0].trim().parse::<f32>() else {
                    eprintln!("invalid rx in `{spec}`");
                    return ExitCode::FAILURE;
                };
                let Ok(ry) = parts[1].trim().parse::<f32>() else {
                    eprintln!("invalid ry in `{spec}`");
                    return ExitCode::FAILURE;
                };
                let Ok(rz) = parts[2].trim().parse::<f32>() else {
                    eprintln!("invalid rz in `{spec}`");
                    return ExitCode::FAILURE;
                };
                bones.push(PreExprTestBone {
                    bone_name: name.trim().to_string(),
                    euler_xyz_deg: [rx, ry, rz],
                });
                i += 2;
            }
            "--additive" => {
                additive = true;
                i += 1;
            }
            "--clear" => {
                clear = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    let req = StudioIpcRequest::SetPreExprTestPose {
        actor_raw,
        bones,
        additive,
        clear,
    };
    send_ipc_action_ack(port, &req, timeout, format, "pre-expr-test")
}

fn parse_u64_hex_or_dec(raw: &str) -> Result<u64, String> {
    let t = raw.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        let clean: String = hex.chars().filter(|&c| c != '_').collect();
        u64::from_str_radix(&clean, 16).map_err(|_| format!("invalid hex `{raw}`"))
    } else {
        t.parse::<u64>().map_err(|_| format!("invalid integer `{raw}`"))
    }
}

/// Offline x64 PE disassembler for native handlers & arbitrary RVAs (reusable for RDR2 & GTA VI).
pub fn cmd_disasm_pe(args: &[String]) -> ExitCode {
    let mut pe_path: Option<String> = None;
    let mut native_query: Option<String> = None;
    let mut rva_query: Option<u64> = None;
    let mut max_insns: usize = 60;
    let mut follow_calls = false;
    let mut verify_cr_skeleton = false;
    let mut verify_cr_frame = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                println!(
                    "usage: backlot-cli disasm-pe <pe_image.bin> [--native <NAME|0xHASH> | --rva <0xRVA> | --verify-cr-skeleton | --verify-cr-frame] [--insns 60] [--follow-calls]"
                );
                return ExitCode::SUCCESS;
            }
            "--native" if i + 1 < args.len() => {
                native_query = Some(args[i + 1].clone());
                i += 2;
            }
            "--rva" if i + 1 < args.len() => {
                match parse_u64_hex_or_dec(&args[i + 1]) {
                    Ok(v) => rva_query = Some(v),
                    Err(e) => {
                        eprintln!("{e}");
                        return ExitCode::FAILURE;
                    }
                }
                i += 2;
            }
            "--insns" if i + 1 < args.len() => {
                max_insns = args[i + 1].parse::<usize>().unwrap_or(60).clamp(1, 512);
                i += 2;
            }
            "--follow-calls" => {
                follow_calls = true;
                i += 1;
            }
            "--verify-cr-skeleton" => {
                verify_cr_skeleton = true;
                i += 1;
            }
            "--verify-cr-frame" => {
                verify_cr_frame = true;
                i += 1;
            }
            other if !other.starts_with("--") && pe_path.is_none() => {
                pe_path = Some(other.to_string());
                i += 1;
            }
            _ => i += 1,
        }
    }

    let Some(path) = pe_path else {
        eprintln!("usage: backlot-cli disasm-pe <pe_image.bin> [--native <NAME|0xHASH> | --rva <0xRVA>] [--insns 60] [--follow-calls] [--verify-cr-skeleton] [--verify-cr-frame]");
        return ExitCode::FAILURE;
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("failed to read `{path}`: {e}");
            return ExitCode::FAILURE;
        }
    };
    let pe = match backlot_scan::PeImageView::parse(&bytes, true)
        .or_else(|_| backlot_scan::PeImageView::parse(&bytes, false))
    {
        Ok(p) => p,
        Err(e) => {
            eprintln!("failed to parse PE `{path}`: {e}");
            return ExitCode::FAILURE;
        }
    };

    if verify_cr_skeleton || verify_cr_frame {
        let mut all_ok = true;
        if verify_cr_skeleton {
            match backlot_native::discover_cr_skeleton_symbols_from_pe(&pe) {
                Ok(syms) => {
                    println!(
                        "OK crSkeleton symbols discovered uniquely:\n  crSkeleton::Update        RVA = 0x{:08x}\n  crFrame::FastPoseAndUpdate RVA = 0x{:08x}\n  handle_to_entity          RVA = 0x{:08x}",
                        syms.cr_skeleton_update_rva,
                        syms.cr_frame_fast_pose_rva,
                        syms.handle_to_entity_rva
                    );
                }
                Err(e) => {
                    eprintln!("crSkeleton symbol discovery FAILED: {e}");
                    all_ok = false;
                }
            }
        }
        if verify_cr_frame {
            match backlot_native::discover_cr_frame_symbols_from_pe(&pe) {
                Ok(syms) => {
                    println!(
                        "OK crFrame Stage-1 symbols discovered uniquely:\n  crmtNodeExpressions::Task RVA = 0x{:08x}\n  crmtNodeExpression::Task  RVA = 0x{:08x}\n  crmtMotionTree::PoseTask  RVA = 0x{:08x}",
                        syms.exprs_task_rva,
                        syms.expr_task_rva,
                        syms.pose_task_rva
                    );
                }
                Err(e) => {
                    eprintln!("crFrame symbol discovery FAILED: {e}");
                    all_ok = false;
                }
            }
        }
        return if all_ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    let target_rva = if let Some(rva) = rva_query {
        rva
    } else if let Some(q) = native_query {
        let Some((hash, name)) = backlot_native::rdr2_natives::resolve_native_name_or_hash(&q)
        else {
            eprintln!("unknown native `{q}`");
            return ExitCode::FAILURE;
        };
        let entries = backlot_native::extract_canonical_native_handlers_from_pe(&pe);
        let Some(entry) = entries.iter().find(|e| e.hash == hash) else {
            eprintln!(
                "native `{name}` (0x{hash:016X}) not found in {} extracted PE handlers",
                entries.len()
            );
            return ExitCode::FAILURE;
        };
        println!(
            "=== Native `{name}` (0x{hash:016X}) @ RVA 0x{:x} (extracted {} handlers) ===",
            entry.handler_rva,
            entries.len()
        );
        entry.handler_rva
    } else {
        eprintln!(
            "specify one of --native <NAME|0xHASH>, --rva <0xRVA>, --verify-cr-skeleton, or --verify-cr-frame"
        );
        return ExitCode::FAILURE;
    };

    let slice_at_rva = |rva: u64| -> Option<&[u8]> {
        for sec in &pe.sections {
            if let Some((base_rva, slice)) = pe.section_slice(sec) {
                let start = u64::from(base_rva);
                let end = start + slice.len() as u64;
                if rva >= start && rva < end {
                    return Some(&slice[(rva - start) as usize..]);
                }
            }
        }
        None
    };

    let Some(code) = slice_at_rva(target_rva) else {
        eprintln!("RVA 0x{target_rva:x} is outside all PE sections");
        return ExitCode::FAILURE;
    };
    let lines = backlot_native::disassemble_x64_slice(code, target_rva, max_insns);
    let mut callees = Vec::new();
    for line in &lines {
        println!("  0x{:08x}: {}", line.rva, line.text);
        if let Some(t) = line.call_target {
            if !callees.contains(&t) {
                callees.push(t);
            }
        }
        if line.is_ret {
            break;
        }
    }

    if follow_calls {
        for callee in callees.into_iter().take(6) {
            if let Some(c_code) = slice_at_rva(callee) {
                println!("\n--- Callee @ RVA 0x{callee:08x} ---");
                let c_lines = backlot_native::disassemble_x64_slice(c_code, callee, max_insns);
                for line in &c_lines {
                    println!("  0x{:08x}: {}", line.rva, line.text);
                    if line.is_ret {
                        break;
                    }
                }
            }
        }
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_live_native_arg_handles_all_types() {
        assert_eq!(parse_live_native_arg("42").unwrap(), LiveNativeArg::Int(42));
        assert_eq!(parse_live_native_arg("-1").unwrap(), LiveNativeArg::Int(-1));
        assert_eq!(
            parse_live_native_arg("0x2FA79502").unwrap(),
            LiveNativeArg::Int(0x2FA7_9502)
        );
        assert_eq!(
            parse_live_native_arg("4.5").unwrap(),
            LiveNativeArg::Float(4.5)
        );
        assert_eq!(
            parse_live_native_arg("f:-8").unwrap(),
            LiveNativeArg::Float(-8.0)
        );
        assert_eq!(
            parse_live_native_arg("true").unwrap(),
            LiveNativeArg::Bool(true)
        );
        assert_eq!(
            parse_live_native_arg("b:false").unwrap(),
            LiveNativeArg::Bool(false)
        );
        assert_eq!(
            parse_live_native_arg("amb_misc@test").unwrap(),
            LiveNativeArg::Str("amb_misc@test".into())
        );
        assert_eq!(
            parse_live_native_arg("s:123").unwrap(),
            LiveNativeArg::Str("123".into())
        );
    }

    #[test]
    fn parse_vk_name_maps_function_and_hex_keys() {
        assert_eq!(parse_vk_name("f2").unwrap(), 0x71);
        assert_eq!(parse_vk_name("F7").unwrap(), 0x76);
        assert_eq!(parse_vk_name("F8").unwrap(), 0x77);
        assert_eq!(parse_vk_name("ESC").unwrap(), 0x1B);
        assert_eq!(parse_vk_name("0x78").unwrap(), 0x78);
    }

    #[test]
    fn strip_flags_preserves_capture_subcommand_and_strips_capture_options() {
        let args: Vec<String> = [
            "capture",
            "--out-dir",
            "C:/tmp/frames",
            "--frames",
            "45",
            "--fps",
            "15",
            "--max-width",
            "960",
            "--timeout-sec",
            "25",
            "--no-wait",
            "--port",
            "7879",
            "--format",
            "json",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(strip_flags(&args), vec!["capture"]);
        assert_eq!(parse_str_flag(&args, "--out-dir").as_deref(), Some("C:/tmp/frames"));
        assert_eq!(parse_u32_flag(&args, "--frames", 60), 45);
        assert_eq!(parse_u32_flag(&args, "--fps", 15), 15);
        assert_eq!(parse_u32_flag(&args, "--max-width", 960), 960);
        assert_eq!(parse_u32_flag(&args, "--timeout-sec", 20), 25);
    }

    const RIG_CALIBRATION_FIXTURE: &str =
        include_str!("../../../schemas/fixtures/rdr2_human_calibration.json");

    #[test]
    fn strip_flags_strips_export_rig_calibration_options() {
        let args: Vec<String> = [
            "export-rig-calibration",
            "--actor",
            "118018",
            "--out",
            "C:/tmp/rig_calibration.json",
            "--props",
            "model_a,model_b",
            "--port",
            "7879",
            "--format",
            "json",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(strip_flags(&args), vec!["export-rig-calibration"]);
        assert_eq!(
            parse_str_flag(&args, "--out").as_deref(),
            Some("C:/tmp/rig_calibration.json")
        );
        assert_eq!(parse_u32_flag(&args, "--actor", 0), 118018);
        assert_eq!(
            parse_prop_models(&parse_str_flag(&args, "--props").unwrap()),
            vec!["model_a".to_string(), "model_b".to_string()]
        );
        assert!(parse_prop_models(" , ,").is_empty());
    }

    #[test]
    fn summarize_rig_calibration_reports_fixture_counts() {
        let calib: RigCalibration = serde_json::from_str(RIG_CALIBRATION_FIXTURE).unwrap();
        let s = summarize_rig_calibration(&calib, "out.json");
        assert_eq!(s["bone_count"], calib.bones.len());
        assert_eq!(s["sub_skeleton_count"], 2);
        assert_eq!(s["prop_sockets"], serde_json::json!(["PH_L_Hand", "PH_R_Hand"]));
        assert_eq!(s["landmarks"].as_array().unwrap().len(), 4);
        assert_eq!(s["prop_geometries"].as_array().unwrap().len(), 1);
        assert_eq!(s["out"], "out.json");
    }

    #[test]
    fn export_rig_calibration_roundtrips_over_ipc_and_writes_atomically() {
        use std::io::{BufRead, BufReader, ErrorKind, Write};
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };

        let calib: RigCalibration = serde_json::from_str(RIG_CALIBRATION_FIXTURE).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = calib.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            let stream = loop {
                if stop_srv.load(Ordering::Relaxed) {
                    return;
                }
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => panic!("accept failed: {e}"),
                }
            };
            let _ = stream.set_nonblocking(false);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: StudioIpcRequest = backlot_bridge::decode_ipc_line(&line).unwrap();
            assert_eq!(
                req,
                StudioIpcRequest::ExportRigCalibration {
                    actor_raw: 77,
                    prop_models: vec!["model_a".into()],
                }
            );
            let resp = StudioIpcResponse::RigCalibration(Box::new(served));
            let mut out = stream;
            out.write_all(&backlot_bridge::encode_ipc_line(&resp).unwrap())
                .unwrap();
        });

        let dir = std::env::temp_dir().join(format!("backlot_rigcal_{}", std::process::id()));
        let out_path = dir.join("nested").join("rig_calibration.json");
        let args: Vec<String> = [
            "export-rig-calibration",
            "--actor",
            "77",
            "--out",
            out_path.to_str().unwrap(),
            "--props",
            "model_a",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let code = cmd_live_export_rig_calibration(
            port,
            &args,
            Duration::from_secs(5),
            OutputFormat::Json,
        );
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let written: RigCalibration =
            serde_json::from_str(&std::fs::read_to_string(&out_path).unwrap()).unwrap();
        assert_eq!(written, calib);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_body_cli_parses_flags_and_roundtrips_ipc() {
        let args_set: Vec<String> = [
            "custom-body",
            "--actor",
            "218882",
            "--bmesh",
            "showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/body.bmesh",
            "--hide-vanilla",
            "--cutaway",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(strip_flags(&args_set), vec!["custom-body"]);
        assert_eq!(
            parse_custom_body_request(&args_set).unwrap(),
            StudioIpcRequest::SetActorCustomBody {
                actor_handle: 218882,
                bmesh_path: Some(
                    "showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/body.bmesh".into()
                ),
                hide_vanilla: true,
                cutaway_mode: true,
            }
        );

        let args_clear: Vec<String> = ["custom-body", "--actor", "target", "--clear"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            parse_custom_body_request(&args_clear).unwrap(),
            StudioIpcRequest::SetActorCustomBody {
                actor_handle: 0,
                bmesh_path: None,
                hide_vanilla: false,
                cutaway_mode: false,
            }
        );
    }

    #[test]
    fn live_smoke_passes_against_mock_ipc_server() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_ops = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_ops_srv = Arc::clone(&seen_ops);
        let cam_alive = Arc::new(AtomicBool::new(false));
        let cam_alive_srv = Arc::clone(&cam_alive);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);

        let server = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let req: StudioIpcRequest = backlot_bridge::decode_ipc_line(&line).unwrap();
                let resp = match req {
                    StudioIpcRequest::GetStatus => {
                        StudioIpcResponse::Status(backlot_bridge::LiveSessionStatus {
                            attached: true,
                            single_player_safe: true,
                            game_build: "1491.50".into(),
                            tick: 420,
                            active_scenes: 0,
                            loaded_packs: 1,
                            loaded_plugins: 1,
                            ..Default::default()
                        })
                    }
                    StudioIpcRequest::GetLiveSnapshot => {
                        StudioIpcResponse::LiveSnapshot(backlot_bridge::LiveWorldSummary {
                            tick: 420,
                            player_handle_raw: 263_426,
                            camera_pos: Some([1.0, 2.0, 3.0]),
                            camera_fov_deg: 50.0,
                            ..Default::default()
                        })
                    }
                    StudioIpcRequest::GetLiveLogs { .. } => StudioIpcResponse::LiveLogs {
                        entries: Vec::new(),
                        latest_seq: 10,
                    },
                    StudioIpcRequest::CallNative { name_or_hash, .. } => {
                        seen_ops_srv.lock().unwrap().push(name_or_hash.clone());
                        let mut res = backlot_bridge::LiveNativeCallResult {
                            ok: true,
                            native_name: name_or_hash.clone(),
                            ..Default::default()
                        };
                        match name_or_hash.as_str() {
                            "HAS_ANIM_DICT_LOADED" | "IS_ENTITY_PLAYING_ANIM" => {
                                res.ret_bool = true;
                                res.ret_i32 = 1;
                            }
                            "CREATE_CAM_WITH_PARAMS" => {
                                cam_alive_srv.store(true, Ordering::SeqCst);
                                res.ret_i32 = 777;
                            }
                            "DOES_CAM_EXIST" => {
                                let alive = cam_alive_srv.load(Ordering::SeqCst);
                                res.ret_bool = alive;
                                res.ret_i32 = i32::from(alive);
                            }
                            "DESTROY_CAM" => {
                                cam_alive_srv.store(false, Ordering::SeqCst);
                            }
                            _ => {}
                        }
                        StudioIpcResponse::NativeCallResult(res)
                    }
                    other => StudioIpcResponse::Error {
                        message: format!("unexpected request: {other:?}"),
                    },
                };
                let mut out = stream;
                out.write_all(&backlot_bridge::encode_ipc_line(&resp).unwrap())
                    .unwrap();
            }
        });

        let args: Vec<String> = ["smoke", "--timeout-sec", "3"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let code = cmd_live_smoke(port, &args, Duration::from_secs(2), OutputFormat::Json);
        stop.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        server.join().unwrap();

        assert_eq!(code, ExitCode::SUCCESS);
        let ops = seen_ops.lock().unwrap();
        assert!(ops.contains(&"STOP_ANIM_TASK".to_string()));
        assert!(ops.contains(&"DESTROY_CAM".to_string()));
    }

    #[test]
    fn live_smoke_fails_when_camera_or_plugin_logs_fail() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);

        let server = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let req: StudioIpcRequest = backlot_bridge::decode_ipc_line(&line).unwrap();
                let resp = match req {
                    StudioIpcRequest::GetStatus => {
                        StudioIpcResponse::Status(backlot_bridge::LiveSessionStatus {
                            attached: true,
                            single_player_safe: true,
                            game_build: "1491.50".into(),
                            tick: 420,
                            active_scenes: 0,
                            loaded_packs: 1,
                            loaded_plugins: 1,
                            ..Default::default()
                        })
                    }
                    StudioIpcRequest::GetLiveSnapshot => {
                        StudioIpcResponse::LiveSnapshot(backlot_bridge::LiveWorldSummary {
                            tick: 420,
                            player_handle_raw: 263_426,
                            camera_pos: Some([1.0, 2.0, 3.0]),
                            ..Default::default()
                        })
                    }
                    StudioIpcRequest::GetLiveLogs { .. } => StudioIpcResponse::LiveLogs {
                        entries: vec![backlot_bridge::LiveLogEntry {
                            seq: 1,
                            ts_ms: 100,
                            level: "ERROR".into(),
                            target: "lua".into(),
                            msg: "plugin_load failed".into(),
                        }],
                        latest_seq: 1,
                    },
                    StudioIpcRequest::CallNative { name_or_hash, .. } => {
                        let mut res = backlot_bridge::LiveNativeCallResult {
                            ok: true,
                            native_name: name_or_hash.clone(),
                            ..Default::default()
                        };
                        match name_or_hash.as_str() {
                            "HAS_ANIM_DICT_LOADED" | "IS_ENTITY_PLAYING_ANIM" => {
                                res.ret_bool = true;
                                res.ret_i32 = 1;
                            }
                            "CREATE_CAM_WITH_PARAMS" => res.ret_i32 = 55,
                            "DOES_CAM_EXIST" => {
                                res.ret_bool = false;
                                res.ret_i32 = 0;
                            }
                            _ => {}
                        }
                        StudioIpcResponse::NativeCallResult(res)
                    }
                    other => StudioIpcResponse::Error {
                        message: format!("unexpected request: {other:?}"),
                    },
                };
                let mut out = stream;
                out.write_all(&backlot_bridge::encode_ipc_line(&resp).unwrap())
                    .unwrap();
            }
        });

        let args: Vec<String> = ["smoke"].iter().map(|s| s.to_string()).collect();
        let code = cmd_live_smoke(port, &args, Duration::from_secs(2), OutputFormat::Human);
        stop.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        server.join().unwrap();

        assert_eq!(code, ExitCode::FAILURE);
    }

    #[test]
    fn live_screenshot_requests_single_frame_capture_over_mock_ipc() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicU32, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_frames = Arc::new(AtomicU32::new(0));
        let seen_frames_srv = Arc::clone(&seen_frames);

        let server = std::thread::spawn(move || {
            for stream in listener.incoming().take(1) {
                let stream = stream.unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: StudioIpcRequest = backlot_bridge::decode_ipc_line(&line).unwrap();
                let resp = match req {
                    StudioIpcRequest::StartFrameCapture {
                        frame_count,
                        out_dir,
                        ..
                    } => {
                        seen_frames_srv.store(frame_count, Ordering::SeqCst);
                        StudioIpcResponse::FrameCaptureStatus(
                            backlot_bridge::LiveFrameCaptureStatus {
                                active: false,
                                done: true,
                                out_dir,
                                target_frames: frame_count,
                                captured_frames: frame_count,
                                written_frames: frame_count,
                                dropped_frames: 0,
                                width: 1280,
                                height: 720,
                                backend: "dx12".into(),
                                error: None,
                                ..Default::default()
                            },
                        )
                    }
                    other => StudioIpcResponse::Error {
                        message: format!("unexpected request: {other:?}"),
                    },
                };
                let mut out = stream;
                out.write_all(&backlot_bridge::encode_ipc_line(&resp).unwrap())
                    .unwrap();
            }
        });

        let args: Vec<String> = ["screenshot", "--out-dir", "target/test-shot"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let code = cmd_live_screenshot(port, &args, Duration::from_secs(2), OutputFormat::Json);
        server.join().unwrap();

        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(seen_frames.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn verify_scene_trace_evaluator_passes_clean_showcase_and_flags_regressions() {
        use backlot_bridge::LiveNativeTraceEntry;
        let mk = |seq: u64, op: &str, ok: bool, detail: &str| LiveNativeTraceEntry {
            seq,
            tick: seq * 10,
            op: op.to_string(),
            detail: detail.to_string(),
            ok,
        };

        let clean = vec![
            mk(1, "PROP_ATTACH", true, "ped=10 obj=20 sock_bone=28422"),
            mk(2, "HOLD_SETTLE", true, "ped=11 anchor=[1.0,2.0,3.0]"),
            mk(3, "PROP_REATTACH", true, "ped=10 obj=20 seated"),
            mk(4, "HOLD_REPIN", true, "ped=11 drift=0.07m"),
            mk(5, "STOP_ANIM_TASK", true, "ped=10 clean"),
        ];
        let pass_rep = evaluate_live_scene_trace("tonic_care", &clean, 3, true);
        assert!(pass_rep.passed, "clean showcase trace must pass: {pass_rep:?}");
        assert_eq!(pass_rep.prop_attach_ok, 2);
        assert_eq!(pass_rep.hold_settle_count, 1);
        assert_eq!(pass_rep.hold_repin_count, 1);

        let bad_repins = vec![
            mk(1, "HOLD_REPIN", true, "rep1"),
            mk(2, "HOLD_REPIN", true, "rep2"),
            mk(3, "HOLD_REPIN", true, "rep3"),
            mk(4, "HOLD_REPIN", true, "rep4"),
            mk(5, "PROP_ATTACH", false, "failed spawn"),
        ];
        let fail_rep = evaluate_live_scene_trace("tonic_care", &bad_repins, 3, true);
        assert!(!fail_rep.passed, "excessive repins + failed prop attach must fail");
        assert!(fail_rep.violations.len() >= 3);
    }

    #[test]
    fn live_reload_core_deploys_and_succeeds_when_generation_increments() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, AtomicU32, Ordering},
            Arc,
        };

        let dir = std::env::temp_dir().join(format!("backlot_reload_cli_ok_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let game_root = dir.join("game");
        let data_root = dir.join("data");
        std::fs::create_dir_all(&game_root).unwrap();
        let src_dll = dir.join("backlot_core.dll");
        std::fs::write(&src_dll, b"MZ-fake-core-dll").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let gen_counter = Arc::new(AtomicU32::new(1));
        let stop = Arc::new(AtomicBool::new(false));
        let gen_srv = Arc::clone(&gen_counter);
        let stop_srv = Arc::clone(&stop);

        let server = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let req: StudioIpcRequest = backlot_bridge::decode_ipc_line(&line).unwrap();
                let resp = match req {
                    StudioIpcRequest::GetStatus => {
                        let gen = gen_srv.load(Ordering::SeqCst);
                        StudioIpcResponse::Status(backlot_bridge::LiveSessionStatus {
                            attached: true,
                            single_player_safe: true,
                            game_build: "rdr2_testbed:rage8".into(),
                            core_generation: gen,
                            core_loaded_unix_ms: u64::from(gen) * 1000,
                            ..Default::default()
                        })
                    }
                    StudioIpcRequest::ReloadCore { .. } => {
                        gen_srv.store(2, Ordering::SeqCst);
                        StudioIpcResponse::ActionAck {
                            ok: true,
                            message: "queued".into(),
                        }
                    }
                    other => StudioIpcResponse::Error {
                        message: format!("unexpected request: {other:?}"),
                    },
                };
                let mut out = stream;
                out.write_all(&backlot_bridge::encode_ipc_line(&resp).unwrap())
                    .unwrap();
            }
        });

        let args: Vec<String> = [
            "reload-core",
            "--no-build",
            "--game-root",
            game_root.to_str().unwrap(),
            "--core-dll",
            src_dll.to_str().unwrap(),
            "--data-root",
            data_root.to_str().unwrap(),
            "--timeout-sec",
            "3",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        let code = cmd_live_reload_core(port, &args, OutputFormat::Json);
        stop.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        server.join().unwrap();

        assert_eq!(code, ExitCode::SUCCESS);
        assert!(game_root.join("Backlot/BacklotCore.dll").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_reload_core_reports_rollback_and_writes_trigger_on_ipc_failure() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, AtomicU64, Ordering},
            Arc,
        };

        let dir = std::env::temp_dir().join(format!("backlot_reload_cli_rb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data_root = dir.join("data");
        std::fs::create_dir_all(&data_root).unwrap();

        // 1. Rollback test
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stamped = Arc::new(AtomicU64::new(100));
        let has_err = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let stamped_srv = Arc::clone(&stamped);
        let err_srv = Arc::clone(&has_err);
        let stop_srv = Arc::clone(&stop);

        let server = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let req: StudioIpcRequest = backlot_bridge::decode_ipc_line(&line).unwrap();
                let resp = match req {
                    StudioIpcRequest::GetStatus => {
                        StudioIpcResponse::Status(backlot_bridge::LiveSessionStatus {
                            attached: true,
                            single_player_safe: true,
                            game_build: "rdr2_testbed:rage8".into(),
                            core_generation: 1,
                            core_loaded_unix_ms: stamped_srv.load(Ordering::SeqCst),
                            last_core_reload_error: err_srv
                                .load(Ordering::SeqCst)
                                .then(|| "ABI mismatch".to_string()),
                            ..Default::default()
                        })
                    }
                    StudioIpcRequest::ReloadCore { .. } => {
                        stamped_srv.store(200, Ordering::SeqCst);
                        err_srv.store(true, Ordering::SeqCst);
                        StudioIpcResponse::ActionAck {
                            ok: true,
                            message: "queued".into(),
                        }
                    }
                    other => StudioIpcResponse::Error {
                        message: format!("unexpected request: {other:?}"),
                    },
                };
                let mut out = stream;
                out.write_all(&backlot_bridge::encode_ipc_line(&resp).unwrap())
                    .unwrap();
            }
        });

        let args: Vec<String> = [
            "reload-core",
            "--no-build",
            "--data-root",
            data_root.to_str().unwrap(),
            "--timeout-sec",
            "2",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        let rb_code = cmd_live_reload_core(port, &args, OutputFormat::Json);
        stop.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        server.join().unwrap();
        assert_eq!(rb_code, ExitCode::FAILURE);

        // 2. Fallback trigger file when IPC is unreachable (bind & drop listener to get dead port).
        let dead_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let args_dead: Vec<String> = [
            "reload-core",
            "--no-build",
            "--data-root",
            data_root.to_str().unwrap(),
            "--timeout-sec",
            "1",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        let dead_code = cmd_live_reload_core(dead_port, &args_dead, OutputFormat::Json);
        assert_eq!(dead_code, ExitCode::FAILURE);
        assert!(data_root.join("tmp/reload_core.trigger").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_test_actor_and_reset_stage_cli_roundtrip_and_wait_polling() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, AtomicU32, Ordering},
            Arc,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let poll_count = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let polls_srv = Arc::clone(&poll_count);
        let stop_srv = Arc::clone(&stop);

        let server = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let req: StudioIpcRequest = backlot_bridge::decode_ipc_line(&line).unwrap();
                let resp = match req {
                    StudioIpcRequest::TestActor {
                        action,
                        preset,
                        outfit_preset,
                        distance_m,
                    } => match action.as_str() {
                        "spawn" => {
                            assert_eq!(preset.as_deref(), Some("male_heavy"));
                            assert_eq!(outfit_preset, Some(2));
                            assert_eq!(distance_m, Some(2.1));
                            polls_srv.store(0, Ordering::SeqCst);
                            StudioIpcResponse::TestActorStatus {
                                ok: true,
                                state: "loading".into(),
                                handle_raw: None,
                                handle_gen: None,
                                preset,
                                message: "loading".into(),
                            }
                        }
                        "poll" => {
                            let n = polls_srv.fetch_add(1, Ordering::SeqCst);
                            if n < 2 {
                                StudioIpcResponse::TestActorStatus {
                                    ok: true,
                                    state: "loading".into(),
                                    handle_raw: None,
                                    handle_gen: None,
                                    preset: Some("male_heavy".into()),
                                    message: "still loading".into(),
                                }
                            } else {
                                StudioIpcResponse::TestActorStatus {
                                    ok: true,
                                    state: "ready".into(),
                                    handle_raw: Some(88),
                                    handle_gen: Some(1),
                                    preset: Some("male_heavy".into()),
                                    message: "ready".into(),
                                }
                            }
                        }
                        "status" => StudioIpcResponse::TestActorStatus {
                            ok: true,
                            state: "ready".into(),
                            handle_raw: Some(88),
                            handle_gen: Some(1),
                            preset: Some("male_heavy".into()),
                            message: "ready".into(),
                        },
                        "remove" => StudioIpcResponse::TestActorStatus {
                            ok: true,
                            state: "empty".into(),
                            handle_raw: None,
                            handle_gen: None,
                            preset: None,
                            message: "removed".into(),
                        },
                        other => StudioIpcResponse::Error {
                            message: format!("unexpected action {other}"),
                        },
                    },
                    StudioIpcRequest::ResetBenchStage {
                        anchor_pos,
                        anchor_heading_deg,
                    } => StudioIpcResponse::BenchStageStatus {
                        ok: true,
                        anchor_pos: anchor_pos.or(Some([12.0, 24.0, 3.0])),
                        anchor_heading_deg: anchor_heading_deg.or(Some(90.0)),
                        message: "anchored".into(),
                    },
                    other => StudioIpcResponse::Error {
                        message: format!("unexpected request: {other:?}"),
                    },
                };
                let mut out = stream;
                out.write_all(&backlot_bridge::encode_ipc_line(&resp).unwrap())
                    .unwrap();
            }
        });

        let to_args = |slice: &[&str]| -> Vec<String> {
            slice.iter().map(|s| (*s).to_string()).collect()
        };
        let port_str = port.to_string();

        // 1. reset-stage with explicit pos + heading
        let rs_args = to_args(&[
            "reset-stage",
            "--pos",
            "12.5,-4.0,3.2",
            "--heading",
            "135",
            "--port",
            &port_str,
        ]);
        assert_eq!(cmd_live(&rs_args, OutputFormat::Json), ExitCode::SUCCESS);

        // 2. test-actor spawn with --wait-sec polls Loading -> Ready
        let spawn_args = to_args(&[
            "test-actor",
            "spawn",
            "--preset",
            "male_heavy",
            "--outfit",
            "2",
            "--distance",
            "2.1",
            "--wait-sec",
            "3",
            "--port",
            &port_str,
        ]);
        assert_eq!(cmd_live(&spawn_args, OutputFormat::Json), ExitCode::SUCCESS);
        assert!(poll_count.load(Ordering::SeqCst) >= 3);

        // 3. test-actor status & remove
        let status_args = to_args(&["test-actor", "status", "--port", &port_str]);
        assert_eq!(
            cmd_live(&status_args, OutputFormat::Json),
            ExitCode::SUCCESS
        );
        let remove_args = to_args(&["test-actor", "remove", "--port", &port_str]);
        assert_eq!(
            cmd_live(&remove_args, OutputFormat::Json),
            ExitCode::SUCCESS
        );

        // 4. invalid action & invalid --pos rejected cleanly before IPC
        let bad_action = to_args(&["test-actor", "bogus", "--port", &port_str]);
        assert_eq!(
            cmd_live(&bad_action, OutputFormat::Json),
            ExitCode::FAILURE
        );
        let bad_pos = to_args(&["reset-stage", "--pos", "1,2", "--port", &port_str]);
        assert_eq!(cmd_live(&bad_pos, OutputFormat::Json), ExitCode::FAILURE);

        stop.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        server.join().unwrap();
    }
}
