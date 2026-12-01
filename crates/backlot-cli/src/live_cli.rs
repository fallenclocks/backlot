use std::{process::ExitCode, time::Duration};

use backlot_bridge::{
    LiveNativeArg, StudioIpcRequest, StudioIpcResponse, DEFAULT_STUDIO_IPC_PORT,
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
            "--port" | "--limit" | "--format" => {
                i += 2;
            }
            "--no-color" => {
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
            message: "usage: backlot-cli live <status|trace|call-native|reload|key> [args...] [--port 7879] [--format human|json]".into(),
            hint: Some("Examples: `backlot-cli live status`, `backlot-cli live trace`, `backlot-cli live call-native PLAYER_PED_ID`.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    match sub {
        "status" => cmd_live_status(port, timeout, format),
        "trace" => cmd_live_trace(port, parse_limit(args, 32), timeout, format),
        "call-native" | "native" => cmd_live_call_native(port, &positional[1..], timeout, format),
        "reload" => cmd_live_reload(port, timeout, format),
        "key" | "trigger-key" => cmd_live_key(port, &positional[1..], timeout, format),
        other => {
            let mut report = DiagnosticReport::new("live");
            report.push(Diagnostic {
                code: "E0901".into(),
                severity: Severity::Error,
                path: None,
                field: None,
                message: format!("unknown `live` subcommand `{other}`"),
                hint: Some("Valid subcommands: status, trace, call-native, reload, key.".into()),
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
        "Backlot Live Session (127.0.0.1:{port}) | backend={} | build={} | tick={}",
        if snapshot.backend_mode.is_empty() {
            "unknown"
        } else {
            &snapshot.backend_mode
        },
        status.game_build,
        status.tick
    );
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
}
