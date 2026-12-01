use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, SystemTime},
};

use backlot_bridge::{
    write_file_atomic, BacklotPaths, MockBridge, SkeletonMetrics, StudioIpcRequest,
    StudioIpcResponse, TransformPod, DEFAULT_STUDIO_IPC_PORT,
};
use backlot_runtime::{
    load_safe_mode_state, safe_mode_path, save_safe_mode_state_atomic, send_ipc_request,
    BisectStepResult, ModBisectSession, RuntimeHost,
};
use backlot_sdk::{
    load_plugin_manifest_bounded, LuaPluginSandbox, DEFAULT_LUA_INSTRUCTION_BUDGET,
    DEFAULT_LUA_MEMORY_BYTES,
};
use backlot_stage::{lint_manifest, parse_manifest_toml, LintSeverity};

use crate::diagnostics::{
    extract_source_span_from_offset, find_source_span_for_needle, Diagnostic, DiagnosticReport,
    OutputFormat, Severity,
};

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Write an uncompressed (`STORE`) ZIP archive atomically (zero unsafe code, pure Rust).
pub fn write_zip_archive(dest: &Path, entries: &[(&str, Vec<u8>)]) -> io::Result<()> {
    struct CdRecord<'a> {
        name: &'a str,
        crc: u32,
        len: u32,
        offset: u32,
    }

    let mut out = Vec::<u8>::new();
    let mut records = Vec::with_capacity(entries.len());

    for (raw_name, data) in entries {
        let name = raw_name.replace('\\', "/");
        if name.is_empty()
            || name.starts_with('/')
            || name.contains("..")
            || name.contains('\0')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unsafe zip entry name `{raw_name}`"),
            ));
        }
        let len = u32::try_from(data.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "zip entry exceeds 4 GiB")
        })?;
        let offset = u32::try_from(out.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "zip archive exceeds 4 GiB")
        })?;
        let crc = crc32_ieee(data);
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "zip entry name too long")
        })?;

        // Local file header (30 bytes + name)
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // STORE
        out.extend_from_slice(&0x5421u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0x5200u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        records.push((name, crc, len, offset));
    }

    let cd_offset = u32::try_from(out.len()).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidInput, "zip central dir exceeds 4 GiB")
    })?;
    let mut cd_records = Vec::with_capacity(records.len());
    for (name, crc, len, offset) in &records {
        cd_records.push(CdRecord {
            name: name.as_str(),
            crc: *crc,
            len: *len,
            offset: *offset,
        });
    }
    for rec in &cd_records {
        let name_bytes = rec.name.as_bytes();
        let name_len = name_bytes.len() as u16;
        out.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version made by
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // STORE
        out.extend_from_slice(&0x5421u16.to_le_bytes());
        out.extend_from_slice(&0x5200u16.to_le_bytes());
        out.extend_from_slice(&rec.crc.to_le_bytes());
        out.extend_from_slice(&rec.len.to_le_bytes());
        out.extend_from_slice(&rec.len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(&0u16.to_le_bytes()); // comment len
        out.extend_from_slice(&0u16.to_le_bytes()); // disk number
        out.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        out.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        out.extend_from_slice(&rec.offset.to_le_bytes());
        out.extend_from_slice(name_bytes);
    }
    let cd_size = u32::try_from(out.len() - cd_offset as usize).unwrap_or(u32::MAX);
    let count = u16::try_from(cd_records.len()).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidInput, "too many zip entries")
    })?;

    // End of central directory (22 bytes)
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    write_file_atomic(dest, &out)
}

/// Redact local OS username path segments (`C:\Users\<name>\`, `/Users/<name>/`, `/home/<name>/`)
/// before sharing diagnostics bundles publicly.
pub fn redact_user_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(prefix) = ["/Users/", "/home/"].iter().find(|p| input[i..].starts_with(*p)) {
            out.push_str(prefix);
            i += prefix.len();
            let rest = &input[i..];
            let seg_len = rest
                .find(['/', '\\', '"', '\'', '\n', '\r', ' ', ';', ')'])
                .unwrap_or(rest.len());
            if seg_len > 0 {
                out.push_str("<USER>");
                i += seg_len;
            }
            continue;
        }

        // Handle Windows `\Users\<name>` regardless of JSON backslash escaping depth (`\`, `\\`, `\\\\`, ...).
        if bytes[i] == b'\\' {
            let mut bs1 = i;
            while bs1 < bytes.len() && bytes[bs1] == b'\\' {
                bs1 += 1;
            }
            let after_bs1 = &input[bs1..];
            let key_len = if after_bs1.len() >= 5 && after_bs1[..5].eq_ignore_ascii_case("users") {
                5
            } else {
                0
            };
            if key_len == 5 && bs1 + 5 < bytes.len() && bytes[bs1 + 5] == b'\\' {
                let mut bs2 = bs1 + 5;
                while bs2 < bytes.len() && bytes[bs2] == b'\\' {
                    bs2 += 1;
                }
                out.push_str(&input[i..bs2]);
                let rest = &input[bs2..];
                let seg_len = rest
                    .find(['/', '\\', '"', '\'', '\n', '\r', ' ', ';', ')'])
                    .unwrap_or(rest.len());
                if seg_len > 0 {
                    out.push_str("<USER>");
                    i = bs2 + seg_len;
                } else {
                    i = bs2;
                }
                continue;
            }
        }

        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn collect_watched_mtimes(root: &Path, out: &mut BTreeMap<PathBuf, SystemTime>) {
    if root.is_file() {
        if let Ok(meta) = fs::metadata(root) {
            if let Ok(m) = meta.modified() {
                out.insert(root.to_path_buf(), m);
            }
        }
        return;
    }
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !matches!(name, "target" | ".git" | "build" | "node_modules") {
                collect_watched_mtimes(&p, out);
            }
        } else if p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toml") || e.eq_ignore_ascii_case("lua"))
        {
            if let Ok(meta) = fs::metadata(&p) {
                if let Ok(m) = meta.modified() {
                    out.insert(p, m);
                }
            }
        }
    }
}

fn validate_watched_target(target: &Path) -> DiagnosticReport {
    let mut report = DiagnosticReport::new("watch");
    let mut files = BTreeMap::new();
    collect_watched_mtimes(target, &mut files);
    if files.is_empty() {
        report.push(Diagnostic {
            code: "W0920".into(),
            severity: Severity::Warning,
            path: Some(target.display().to_string()),
            field: None,
            message: "no `.toml` or `.lua` files found under watch path".into(),
            hint: None,
        });
        return report;
    }

    for path in files.keys() {
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let pstr = path.display().to_string();
        if fname == "manifest.toml" {
            match fs::read_to_string(path) {
                Ok(raw) => match parse_manifest_toml(&raw) {
                    Ok(m) => {
                        let issues = lint_manifest(&m);
                        if issues.is_empty() {
                            report.push(Diagnostic {
                                code: "I0200".into(),
                                severity: Severity::Info,
                                path: Some(pstr),
                                field: None,
                                message: format!(
                                    "pack `{}@{}` clean ({} scene(s))",
                                    m.pack.id,
                                    m.pack.version,
                                    m.scenes.len()
                                ),
                                hint: None,
                            });
                        } else {
                            for issue in issues {
                                let span = find_source_span_for_needle(&raw, &issue.field);
                                report.push_with_span(
                                    Diagnostic {
                                        code: issue.code.into(),
                                        severity: match issue.severity {
                                            LintSeverity::Error => Severity::Error,
                                            LintSeverity::Warning => Severity::Warning,
                                        },
                                        path: Some(pstr.clone()),
                                        field: Some(issue.field),
                                        message: issue.message,
                                        hint: issue.hint,
                                    },
                                    span,
                                );
                            }
                        }
                    }
                    Err(e) => {
                        let span = toml::from_str::<toml::Value>(&raw)
                            .err()
                            .and_then(|te| te.span())
                            .and_then(|s| {
                                extract_source_span_from_offset(
                                    &raw,
                                    s.start,
                                    s.end.saturating_sub(s.start).max(1),
                                )
                            });
                        report.push_with_span(
                            Diagnostic {
                                code: "E0200".into(),
                                severity: Severity::Error,
                                path: Some(pstr),
                                field: None,
                                message: e.to_string(),
                                hint: None,
                            },
                            span,
                        );
                    }
                },
                Err(e) => report.push(Diagnostic {
                    code: "E0003".into(),
                    severity: Severity::Error,
                    path: Some(pstr),
                    field: None,
                    message: e.to_string(),
                    hint: None,
                }),
            }
        } else if fname == "plugin.toml" {
            match load_plugin_manifest_bounded(path) {
                Ok(pm) => report.push(Diagnostic {
                    code: "I0921".into(),
                    severity: Severity::Info,
                    path: Some(pstr),
                    field: None,
                    message: format!("plugin manifest `{}@{}` valid", pm.id, pm.version),
                    hint: None,
                }),
                Err(e) => report.push(Diagnostic {
                    code: "E0921".into(),
                    severity: Severity::Error,
                    path: Some(pstr),
                    field: None,
                    message: e.to_string(),
                    hint: None,
                }),
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
        {
            match fs::read_to_string(path) {
                Ok(src) => {
                    let plugin_dir = path.parent().map(Path::to_path_buf);
                    let res = LuaPluginSandbox::with_plugin_dir_and_config(
                        pstr.clone(),
                        DEFAULT_LUA_MEMORY_BYTES,
                        DEFAULT_LUA_INSTRUCTION_BUDGET,
                        plugin_dir,
                        BTreeMap::new(),
                    )
                    .and_then(|sb| sb.load_script(&src));
                    match res {
                        Ok(()) => report.push(Diagnostic {
                            code: "I0922".into(),
                            severity: Severity::Info,
                            path: Some(pstr),
                            field: None,
                            message: "Lua script dry-loaded cleanly".into(),
                            hint: None,
                        }),
                        Err(e) => report.push(Diagnostic {
                            code: "E0922".into(),
                            severity: Severity::Error,
                            path: Some(pstr),
                            field: None,
                            message: format!("Lua sandbox check failed: {e}"),
                            hint: None,
                        }),
                    }
                }
                Err(e) => report.push(Diagnostic {
                    code: "E0003".into(),
                    severity: Severity::Error,
                    path: Some(pstr),
                    field: None,
                    message: e.to_string(),
                    hint: None,
                }),
            }
        }
    }

    report
}

pub fn cmd_watch(
    target: &Path,
    port: u16,
    interval_ms: u64,
    once: bool,
    format: OutputFormat,
) -> ExitCode {
    let mut prev = BTreeMap::new();
    collect_watched_mtimes(target, &mut prev);

    let run_once_pass = |notify_ipc: bool| -> DiagnosticReport {
        let mut rep = validate_watched_target(target);
        if notify_ipc && rep.ok {
            match send_ipc_request(
                port,
                &StudioIpcRequest::HotReloadPacks,
                Duration::from_millis(400),
            ) {
                Ok(StudioIpcResponse::ActionAck { ok: true, message }) => rep.push(Diagnostic {
                    code: "I0925".into(),
                    severity: Severity::Info,
                    path: None,
                    field: Some("ipc".into()),
                    message: format!("live game reloaded: {message}"),
                    hint: None,
                }),
                Ok(other) => rep.push(Diagnostic {
                    code: "W0925".into(),
                    severity: Severity::Warning,
                    path: None,
                    field: Some("ipc".into()),
                    message: format!("live IPC returned: {other:?}"),
                    hint: None,
                }),
                Err(_) => {}
            }
        }
        rep
    };

    let first = run_once_pass(!once);
    println!("{}", first.render(format));
    if once {
        return if first.ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    let sleep_dur = Duration::from_millis(interval_ms.clamp(100, 5000));
    loop {
        thread::sleep(sleep_dur);
        let mut next = BTreeMap::new();
        collect_watched_mtimes(target, &mut next);
        if next != prev {
            prev = next;
            let rep = run_once_pass(true);
            println!("{}", rep.render(format));
        }
    }
}

fn log_level_rank(level: &str) -> u8 {
    match level.trim().to_ascii_uppercase().as_str() {
        "DEBUG" | "TRACE" => 1,
        "INFO" => 2,
        "WARN" | "WARNING" => 3,
        "ERROR" => 4,
        _ => 0,
    }
}

pub fn collect_offline_logs(
    game_root: &Path,
    data_root_override: Option<PathBuf>,
    min_level: Option<&str>,
    lines: usize,
) -> Vec<String> {
    let paths = BacklotPaths::resolve(game_root, data_root_override);
    let min_rank = min_level.map_or(0, log_level_rank);
    let mut collected = Vec::new();

    for (label, file_path) in [
        ("loader", paths.game_root.join("BacklotLoader.log")),
        ("runtime", paths.logs_dir.join("backlot.log")),
    ] {
        let Ok(file) = fs::File::open(&file_path) else {
            continue;
        };
        let reader = BufReader::new(file);
        for raw_line in reader.lines().map_while(Result::ok) {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
                let lvl = v["level"].as_str().unwrap_or("INFO");
                if log_level_rank(lvl) < min_rank {
                    continue;
                }
                let tgt = v["target"].as_str().unwrap_or(label);
                let msg = v["msg"].as_str().unwrap_or(trimmed);
                let ts = v["ts_ms"].as_u64().unwrap_or(0);
                collected.push(format!("[{ts}] [{lvl}] [{tgt}] {msg}"));
            } else {
                let inferred_rank = if trimmed.contains("[ERROR]") {
                    4
                } else if trimmed.contains("[WARN]") {
                    3
                } else if trimmed.contains("[DEBUG]") {
                    1
                } else {
                    2
                };
                if inferred_rank >= min_rank {
                    collected.push(format!("[{label}] {trimmed}"));
                }
            }
        }
    }

    let keep = lines.max(1);
    if collected.len() > keep {
        collected.split_off(collected.len() - keep)
    } else {
        collected
    }
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_logs(
    game_root: &Path,
    data_root_override: Option<&Path>,
    port: Option<u16>,
    level: Option<&str>,
    lines: usize,
    follow: bool,
    offline: bool,
    format: OutputFormat,
) -> ExitCode {
    let ipc_port = port.unwrap_or(DEFAULT_STUDIO_IPC_PORT);
    let min_level = level
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty() && s != "ALL");

    let mut report = DiagnosticReport::new("logs");

    if !offline {
        if let Ok(StudioIpcResponse::LiveLogs {
            entries,
            latest_seq,
        }) = send_ipc_request(
            ipc_port,
            &StudioIpcRequest::GetLiveLogs {
                after_seq: 0,
                min_level: min_level.clone(),
                limit: lines.clamp(1, 512),
            },
            Duration::from_millis(350),
        ) {
            let mut printed_seq = latest_seq;
            for e in entries {
                let sev = match e.level.to_ascii_uppercase().as_str() {
                    "ERROR" => Severity::Error,
                    "WARN" => Severity::Warning,
                    _ => Severity::Info,
                };
                report.push(Diagnostic {
                    code: "I0930".into(),
                    severity: sev,
                    path: None,
                    field: Some(e.target),
                    message: format!("[#{} @{}ms] {}", e.seq, e.ts_ms, e.msg),
                    hint: None,
                });
            }
            println!("{}", report.render(format));
            if !follow {
                return ExitCode::SUCCESS;
            }
            loop {
                thread::sleep(Duration::from_millis(500));
                if let Ok(StudioIpcResponse::LiveLogs {
                    entries,
                    latest_seq,
                }) = send_ipc_request(
                    ipc_port,
                    &StudioIpcRequest::GetLiveLogs {
                        after_seq: printed_seq,
                        min_level: min_level.clone(),
                        limit: 100,
                    },
                    Duration::from_millis(350),
                ) {
                    printed_seq = latest_seq.max(printed_seq);
                    for e in entries {
                        println!("[{}] [{}] [{}] {}", e.ts_ms, e.level, e.target, e.msg);
                    }
                }
            }
        }
    }

    let entries = collect_offline_logs(
        game_root,
        data_root_override.map(Path::to_path_buf),
        min_level.as_deref(),
        lines,
    );
    if entries.is_empty() {
        report.push(Diagnostic {
            code: "I0931".into(),
            severity: Severity::Info,
            path: Some(game_root.display().to_string()),
            field: None,
            message: "no matching log entries found offline (or game offline)".into(),
            hint: Some("Pass `--game-root` / `--data-root`, or run while the game is active.".into()),
        });
    } else {
        for line in entries {
            let sev = if line.contains("[ERROR]") {
                Severity::Error
            } else if line.contains("[WARN]") {
                Severity::Warning
            } else {
                Severity::Info
            };
            report.push(Diagnostic {
                code: "I0932".into(),
                severity: sev,
                path: None,
                field: None,
                message: line,
                hint: None,
            });
        }
    }
    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

/// Execute a plugin inside an in-memory `RuntimeHost<MockBridge>` harness without launching a game.
pub fn run_sim_plugin(target: &Path, ticks: u64) -> DiagnosticReport {
    let mut report = DiagnosticReport::new("sim-plugin");
    let pid = std::process::id();
    let scratch_root = std::env::temp_dir().join(format!("backlot_sim_plugin_harness_{pid}"));
    let _ = fs::remove_dir_all(&scratch_root);

    let (plugins_dir, cleanup_scratch): (PathBuf, bool) = if target.is_file()
        && target
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
    {
        let plug = scratch_root.join("single_lua");
        if let Err(e) = fs::create_dir_all(&plug) {
            report.push(Diagnostic {
                code: "E0940".into(),
                severity: Severity::Error,
                path: Some(target.display().to_string()),
                field: None,
                message: format!("failed to prepare temp harness dir: {e}"),
                hint: None,
            });
            return report;
        }
        let stem = target
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("sim_lua")
            .to_ascii_lowercase()
            .replace(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_', "_");
        let _ = fs::write(
            plug.join("plugin.toml"),
            format!(
                "id = \"sim.{stem}\"\nname = \"{stem}\"\nversion = \"0.1.0\"\nentry = \"plugin.lua\"\nkind = \"lua\"\nenabled = true\n"
            ),
        );
        if let Err(e) = fs::copy(target, plug.join("plugin.lua")) {
            report.push(Diagnostic {
                code: "E0940".into(),
                severity: Severity::Error,
                path: Some(target.display().to_string()),
                field: None,
                message: format!("failed to stage Lua plugin: {e}"),
                hint: None,
            });
            let _ = fs::remove_dir_all(&scratch_root);
            return report;
        }
        (scratch_root.clone(), true)
    } else if target.is_dir() && target.join("plugin.toml").is_file() {
        let plug = scratch_root.join("staged_plugin");
        let mut ok = fs::create_dir_all(&plug).is_ok();
        if ok {
            if let Ok(rd) = fs::read_dir(target) {
                for entry in rd.flatten() {
                    let src = entry.path();
                    if src.is_file() {
                        if let Some(fname) = src.file_name() {
                            if fs::copy(&src, plug.join(fname)).is_err() {
                                ok = false;
                            }
                        }
                    }
                }
            }
        }
        if !ok {
            report.push(Diagnostic {
                code: "E0940".into(),
                severity: Severity::Error,
                path: Some(target.display().to_string()),
                field: None,
                message: "failed to stage plugin directory into harness".into(),
                hint: None,
            });
            let _ = fs::remove_dir_all(&scratch_root);
            return report;
        }
        (scratch_root.clone(), true)
    } else if target.is_dir() {
        (target.to_path_buf(), false)
    } else {
        report.push(Diagnostic {
            code: "E0941".into(),
            severity: Severity::Error,
            path: Some(target.display().to_string()),
            field: None,
            message: "expected a `.lua` file or plugin directory containing `plugin.toml`".into(),
            hint: None,
        });
        return report;
    };

    let mut bridge = MockBridge::default();
    bridge.spawn_actor(
        101,
        TransformPod::IDENTITY,
        SkeletonMetrics::preset_average(),
        true,
    );
    bridge.spawn_actor(
        102,
        TransformPod {
            position: [0.0, 1.5, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        SkeletonMetrics::preset_average(),
        false,
    );

    let mut host = RuntimeHost::new(bridge, &[]);
    if let Err(e) = host.load_plugins_from_dir(&plugins_dir) {
        report.push(Diagnostic {
            code: "E0942".into(),
            severity: Severity::Error,
            path: Some(target.display().to_string()),
            field: None,
            message: format!("failed to load plugins: {e}"),
            hint: None,
        });
        if cleanup_scratch {
            let _ = fs::remove_dir_all(&scratch_root);
        }
        return report;
    }

    for set_err in host
        .loaded_plugin_count()
        .checked_sub(0)
        .map(|_| Vec::<String>::new())
        .into_iter()
        .flatten()
    {
        let _ = set_err;
    }

    let step_count = ticks.clamp(1, 3600);
    for t in 1..=step_count {
        if !host.guarded_tick(t) {
            report.push(Diagnostic {
                code: "E0943".into(),
                severity: Severity::Error,
                path: Some(target.display().to_string()),
                field: Some("guarded_tick".into()),
                message: format!("guarded_tick trapped panic at tick {t}"),
                hint: None,
            });
            break;
        }
    }

    let prof = host.hooks.profiler_snapshot();
    for entry in &prof {
        if entry.error_count > 0 || entry.disabled_hooks > 0 {
            report.push(Diagnostic {
                code: "E0944".into(),
                severity: Severity::Error,
                path: Some(target.display().to_string()),
                field: Some(entry.plugin_id.clone()),
                message: format!(
                    "plugin hook errors={} disabled={} last_error={}",
                    entry.error_count,
                    entry.disabled_hooks,
                    entry.last_error.as_deref().unwrap_or("<unknown>")
                ),
                hint: None,
            });
        }
    }

    report.push(Diagnostic {
        code: "I0940".into(),
        severity: Severity::Info,
        path: Some(target.display().to_string()),
        field: None,
        message: format!(
            "simulated {} tick(s): plugins={} menu_tabs={} menu_items={} hotkeys={} console_cmds={} profiled_hooks={}",
            step_count,
            host.loaded_plugin_count(),
            host.menu_host.tab_count(),
            host.menu_host.item_count(),
            host.hotkeys.len(),
            host.dev_console.custom_commands().count(),
            prof.iter().map(|p| p.call_count).sum::<u64>(),
        ),
        hint: None,
    });

    if cleanup_scratch {
        let _ = fs::remove_dir_all(&scratch_root);
    }
    report
}

pub fn cmd_sim_plugin(target: &Path, ticks: u64, format: OutputFormat) -> ExitCode {
    let report = run_sim_plugin(target, ticks);
    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn discover_installed_mod_ids(paths: &BacklotPaths) -> Vec<String> {
    let mut ids = BTreeSet::new();
    if let Ok(rd) = fs::read_dir(&paths.packs_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let mp = p.join("manifest.toml");
            if mp.is_file() {
                if let Ok(raw) = fs::read_to_string(&mp) {
                    if let Ok(m) = parse_manifest_toml(&raw) {
                        ids.insert(m.pack.id);
                        continue;
                    }
                }
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    ids.insert(name.to_string());
                }
            }
        }
    }
    if let Ok(rd) = fs::read_dir(&paths.plugins_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let pt = p.join("plugin.toml");
            if pt.is_file() {
                if let Ok(m) = load_plugin_manifest_bounded(&pt) {
                    ids.insert(m.id);
                    continue;
                }
            }
            if p.is_dir() || p.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "lua" || e == "dll") {
                if let Some(stem) = p.file_stem().and_then(|n| n.to_str()) {
                    ids.insert(stem.to_string());
                }
            }
        }
    }
    ids.into_iter().collect()
}

pub fn cmd_safe_mode(
    action: &str,
    game_root: &Path,
    data_root_override: Option<&Path>,
    format: OutputFormat,
) -> ExitCode {
    let paths = BacklotPaths::resolve(game_root, data_root_override.map(Path::to_path_buf));
    let sm_path = safe_mode_path(&paths.data_root);
    let mut state = load_safe_mode_state(&sm_path);
    let mut report = DiagnosticReport::new("safe-mode");

    let op = action.trim().to_ascii_lowercase();
    match op.as_str() {
        "status" => {
            report.push(Diagnostic {
                code: "I0970".into(),
                severity: Severity::Info,
                path: Some(sm_path.display().to_string()),
                field: None,
                message: format!(
                    "forced_enabled={} auto_triggered={} unclean_streak={}/{} active_bisect={}",
                    state.forced_enabled,
                    state.auto_triggered,
                    state.unclean_boot_streak,
                    state.crash_threshold,
                    state.bisect.is_some()
                ),
                hint: state
                    .bisect
                    .as_ref()
                    .map(|b| format!("bisect step {}: test active subset {:?}", b.step, b.active_subset())),
            });
        }
        "on" => {
            state.forced_enabled = true;
            if let Err(e) = save_safe_mode_state_atomic(&sm_path, &state) {
                report.push(Diagnostic {
                    code: "E0971".into(),
                    severity: Severity::Error,
                    path: Some(sm_path.display().to_string()),
                    field: None,
                    message: format!("failed to write safe_mode.toml: {e}"),
                    hint: None,
                });
            } else {
                report.push(Diagnostic {
                    code: "I0971".into(),
                    severity: Severity::Info,
                    path: Some(sm_path.display().to_string()),
                    field: None,
                    message: "Safe Mode enabled for next boot".into(),
                    hint: Some("Run `backlot-cli safe-mode off` once diagnosis completes.".into()),
                });
            }
        }
        "off" => {
            state.forced_enabled = false;
            state.auto_triggered = false;
            state.unclean_boot_streak = 0;
            if let Err(e) = save_safe_mode_state_atomic(&sm_path, &state) {
                report.push(Diagnostic {
                    code: "E0971".into(),
                    severity: Severity::Error,
                    path: Some(sm_path.display().to_string()),
                    field: None,
                    message: format!("failed to write safe_mode.toml: {e}"),
                    hint: None,
                });
            } else {
                report.push(Diagnostic {
                    code: "I0972".into(),
                    severity: Severity::Info,
                    path: Some(sm_path.display().to_string()),
                    field: None,
                    message: "Safe Mode cleared; next boot loads all enabled packs/plugins".into(),
                    hint: None,
                });
            }
        }
        "bisect-start" => {
            let candidates = discover_installed_mod_ids(&paths);
            if candidates.is_empty() {
                report.push(Diagnostic {
                    code: "E0973".into(),
                    severity: Severity::Error,
                    path: Some(paths.backlot_root.display().to_string()),
                    field: None,
                    message: "no installed packs or plugins found to bisect".into(),
                    hint: Some("Pass `--game-root <GAME_DIR>`.".into()),
                });
            } else {
                let bisect = ModBisectSession::start(candidates);
                let active = bisect.active_subset().to_vec();
                state.forced_enabled = true;
                state.bisect = Some(bisect);
                let _ = save_safe_mode_state_atomic(&sm_path, &state);
                report.push(Diagnostic {
                    code: "I0973".into(),
                    severity: Severity::Info,
                    path: Some(sm_path.display().to_string()),
                    field: None,
                    message: format!("started mod bisection step 1: test active subset {:?}", active),
                    hint: Some("Launch game, then run `backlot-cli safe-mode bisect-good` or `bisect-bad`.".into()),
                });
            }
        }
        "bisect-good" | "bisect-bad" => {
            let crashed = op == "bisect-bad";
            let Some(bisect) = state.bisect.as_mut() else {
                report.push(Diagnostic {
                    code: "E0974".into(),
                    severity: Severity::Error,
                    path: Some(sm_path.display().to_string()),
                    field: None,
                    message: "no active bisection session; run `bisect-start` first".into(),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            };
            let res = bisect.record_outcome(crashed);
            match res {
                BisectStepResult::Continue {
                    step,
                    remaining,
                    active_count,
                } => {
                    let active = bisect.active_subset().to_vec();
                    let _ = save_safe_mode_state_atomic(&sm_path, &state);
                    report.push(Diagnostic {
                        code: "I0974".into(),
                        severity: Severity::Info,
                        path: Some(sm_path.display().to_string()),
                        field: None,
                        message: format!(
                            "bisect step {step}: {remaining} candidates remain, testing {active_count} active {:?}",
                            active
                        ),
                        hint: None,
                    });
                }
                BisectStepResult::FoundCulprit(culprit) => {
                    state.last_culprit = Some(culprit.clone());
                    state.bisect = None;
                    state.forced_enabled = false;
                    let _ = save_safe_mode_state_atomic(&sm_path, &state);
                    report.push(Diagnostic {
                        code: "I0975".into(),
                        severity: Severity::Info,
                        path: Some(sm_path.display().to_string()),
                        field: Some(culprit.clone()),
                        message: format!("bisection isolated culprit `{culprit}` (cleared bisect state)"),
                        hint: Some(format!("Disable or remove `{culprit}`.")),
                    });
                }
                BisectStepResult::Inconclusive => {
                    state.bisect = None;
                    let _ = save_safe_mode_state_atomic(&sm_path, &state);
                    report.push(Diagnostic {
                        code: "W0975".into(),
                        severity: Severity::Warning,
                        path: Some(sm_path.display().to_string()),
                        field: None,
                        message: "bisection ended inconclusively".into(),
                        hint: None,
                    });
                }
            }
        }
        "bisect-reset" => {
            state.bisect = None;
            state.forced_enabled = false;
            let _ = save_safe_mode_state_atomic(&sm_path, &state);
            report.push(Diagnostic {
                code: "I0976".into(),
                severity: Severity::Info,
                path: Some(sm_path.display().to_string()),
                field: None,
                message: "reset active mod bisection session".into(),
                hint: None,
            });
        }
        other => {
            report.push(Diagnostic {
                code: "E0970".into(),
                severity: Severity::Error,
                path: None,
                field: None,
                message: format!("unknown safe-mode action `{other}`"),
                hint: Some(
                    "Use: status | on | off | bisect-start | bisect-good | bisect-bad | bisect-reset."
                        .into(),
                ),
            });
        }
    }

    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_zip_writer_and_user_path_redaction_produce_valid_archive() {
        let dir = std::env::temp_dir().join(format!("backlot_zip_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("bundle.zip");

        let sample = redact_user_paths(
            "Win=C:\\Users\\Alice\\AppData\\Local\\Backlot Mac=/Users/alice/Games Lin=/home/bob/data",
        );
        assert!(sample.contains("C:\\Users\\<USER>\\AppData"));
        assert!(sample.contains("/Users/<USER>/Games"));
        assert!(sample.contains("/home/<USER>/data"));

        write_zip_archive(
            &zip_path,
            &[
                ("doctor_report.json", sample.as_bytes().to_vec()),
                ("logs/backlot.log", b"line1\n".to_vec()),
            ],
        )
        .unwrap();

        let bytes = fs::read(&zip_path).unwrap();
        // Local File Header signature `PK\x03\x04` at start; End of Central Directory `PK\x05\x06` at end-22.
        assert_eq!(&bytes[0..4], b"PK\x03\x04");
        assert!(bytes.len() > 40);
        let eocd_off = bytes.len() - 22;
        assert_eq!(&bytes[eocd_off..eocd_off + 4], b"PK\x05\x06");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn watch_once_logs_offline_sim_plugin_and_safe_mode_bisect_work() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();

        // 1) sim-plugin on templates/sample-plugin-lua runs 10 ticks cleanly
        let sim_rep = run_sim_plugin(&repo_root.join("templates/sample-plugin-lua/plugin.lua"), 10);
        assert!(sim_rep.ok, "sim-plugin failed: {:?}", sim_rep.diagnostics);

        // 2) watch --once on sample-anim-pack passes
        let watch_rep = validate_watched_target(&repo_root.join("templates/sample-anim-pack"));
        assert!(watch_rep.ok, "watch failed: {:?}", watch_rep.diagnostics);

        // 3) offline logs + safe-mode bisect CLI flow
        let dir = std::env::temp_dir().join(format!("backlot_devtools_cli_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let game = dir.join("game");
        let data = dir.join("data");
        fs::create_dir_all(game.join("Backlot/packs/pack_a")).unwrap();
        fs::create_dir_all(game.join("Backlot/packs/pack_b")).unwrap();
        fs::create_dir_all(data.join("logs")).unwrap();
        fs::write(
            game.join("Backlot/packs/pack_a/manifest.toml"),
            include_str!("../../../templates/sample-anim-pack/manifest.toml"),
        )
        .unwrap();
        fs::write(
            game.join("Backlot/packs/pack_b/manifest.toml"),
            include_str!("../../../templates/sample-anim-pack/manifest.toml")
                .replace("acme.grappling-core", "acme.second-pack"),
        )
        .unwrap();
        fs::write(
            data.join("logs/backlot.log"),
            "{\"ts_ms\":1,\"level\":\"WARN\",\"target\":\"test\",\"msg\":\"warn_line\"}\n",
        )
        .unwrap();

        let logs = collect_offline_logs(&game, Some(data.clone()), Some("WARN"), 10);
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("warn_line"));

        assert_eq!(
            cmd_safe_mode("on", &game, Some(&data), OutputFormat::Json),
            ExitCode::SUCCESS
        );
        assert!(load_safe_mode_state(&safe_mode_path(&data)).forced_enabled);

        assert_eq!(
            cmd_safe_mode("bisect-start", &game, Some(&data), OutputFormat::Json),
            ExitCode::SUCCESS
        );
        assert_eq!(
            cmd_safe_mode("bisect-bad", &game, Some(&data), OutputFormat::Json),
            ExitCode::SUCCESS
        );
        let final_state = load_safe_mode_state(&safe_mode_path(&data));
        assert_eq!(final_state.last_culprit.as_deref(), Some("acme.grappling-core"));

        let _ = fs::remove_dir_all(&dir);
    }
}
