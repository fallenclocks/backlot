//! `backlot-cli live cycle` — unattended build -> deploy -> launch -> wait -> check -> quit loop.
//!
//! `Backlot.asi` is pinned inside the game process, so every runtime code change needs a full
//! game restart. This module automates that loop for **Story Mode only**:
//!
//! 1. `cargo build --release -p backlot-asi` (skippable),
//! 2. copy the built DLL into the game root as `Backlot.asi` (atomic replace + `.bak`),
//! 3. run the launch command the user supplied (never guessed, never an online flag),
//! 4. wait for the game process, then the Studio IPC port, then `single_player_safe`,
//! 5. run the `live smoke` suite and take a `live screenshot`,
//! 6. stop the game it launched and confirm it is gone,
//! 7. write a JSON report per cycle.
//!
//! Every side effect (process spawning, file copies, the Studio IPC client, the clock) goes
//! through [`CycleEnv`], so the state machine in [`run_cycle`] is unit-tested end to end against
//! fakes. Those fakes are the only thing the harness has been exercised against: nothing in this
//! module has been verified against a real game process.

use std::{
    fs,
    path::{Component, Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use backlot_bridge::{
    backup_path_for, write_file_atomic, write_file_atomic_with_backup, BacklotPaths,
    LiveFrameCaptureStatus, LiveSessionStatus, StudioIpcRequest, StudioIpcResponse,
    DEFAULT_STUDIO_IPC_PORT,
};
use backlot_runtime::send_ipc_request;
use serde::{Deserialize, Serialize};

use crate::{
    diagnostics::{Diagnostic, OutputFormat, Severity},
    live_cli::{
        execute_frame_capture, run_live_smoke, screenshot_request, SmokeOptions, SmokeOutcome,
        DEFAULT_SCREENSHOT_MAX_WIDTH, DEFAULT_SCREENSHOT_TIMEOUT_SEC, DEFAULT_SMOKE_CLIP,
        DEFAULT_SMOKE_DICT, DEFAULT_SMOKE_TIMEOUT_SEC,
    },
};

/// Launch flags that select an online / multiplayer session.
///
/// Mirrors the command-line list in `backlot_runtime::win32_sp_gate` (private there). The cycle
/// refuses these before anything is built, copied or spawned; [`token_is_online_flag`] is
/// deliberately stricter than an exact match.
pub(crate) const FORBIDDEN_ONLINE_FLAGS: [&str; 7] = [
    "-online",
    "--online",
    "-multiplayer",
    "--multiplayer",
    "-gtaonline",
    "-rdronline",
    "-sconlineonly",
];

pub(crate) const REPORT_SCHEMA: &str = "backlot.live_cycle.v1";
const DEFAULT_ASI_DEST: &str = "Backlot/Backlot.asi";
const DEFAULT_ARTIFACT_NAME: &str = "backlot_asi.dll";
const DEFAULT_CORE_ARTIFACT_NAME: &str = "backlot_core.dll";
const DEFAULT_CORE_FILENAME: &str = "BacklotCore.dll";
const DEFAULT_CONFIG_NAME: &str = "live-cycle.toml";
const BUILD_COMMAND: [&str; 7] = [
    "cargo",
    "build",
    "--release",
    "-p",
    "backlot-asi",
    "-p",
    "backlot-core",
];
const IPC_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
/// A tracked game process must be missing for this long before a wait gives up early. Launchers
/// commonly restart the game executable once, so a single missed poll is not a crash.
const PROCESS_GONE_GRACE_MS: u64 = 10_000;

const USAGE: &str = "usage: backlot-cli live cycle --game-root <GAME_DIR> --launch <PROGRAM> [--launch-arg <ARG>]... [options]

Unattended Story Mode loop: build Backlot.asi, deploy it, launch the game, wait for the
single-player safety gate, run `live smoke` + `live screenshot`, stop the game, write a JSON report.

Required (flag or config file):
  --game-root <DIR>            Game install directory (deploy target; nothing outside it is written)
  --launch <PROGRAM>           Program that starts the game in Story Mode (spawned directly, no shell)

Launch and process tracking:
  --launch-arg <ARG>           Extra argument for the launch command (repeatable, appended in order)
  --launch-cwd <DIR>           Working directory for the launch command
  --process-name <IMAGE.exe>   Game process image name to wait for and to stop (recommended whenever
                               the launch command is a launcher or stub that hands off)
  --config <FILE.toml>         Config file (default: <data-root>/user/live-cycle.toml when present)

Build and deploy:
  --no-build                   Skip `cargo build --release -p backlot-asi -p backlot-core`
  --repo-root <DIR>            Backlot workspace root (default: current directory)
  --artifact <FILE>            Built shim module (default: <repo-root>/target/release/backlot_asi.dll)
  --core-artifact <FILE>       Built core module (default: <repo-root>/target/release/backlot_core.dll)
  --asi-dest <REL_PATH>        Destination inside the game root (default: Backlot/Backlot.asi)

Waits (seconds unless noted):
  --process-timeout-sec <N>    Game process must appear (default 120)
  --ipc-timeout-sec <N>        Studio IPC must answer (default 300)
  --gate-timeout-sec <N>       `single_player_safe` must become true (default 120)
  --settle-sec <N>             Extra wait after the gate confirms, before the checks (default 0)
  --quit-timeout-sec <N>       Game must be gone after termination (default 30)
  --poll-ms <N>                Poll interval in milliseconds (default 1000)

Checks and report:
  --smoke-timeout-sec <N>      `live smoke` latency budget (default 3)
  --dict <ANIM_DICT>           `live smoke` animation dictionary
  --clip <ANIM_CLIP>           `live smoke` animation clip
  --screenshot-timeout-sec <N> `live screenshot` timeout (default 10)
  --report-dir <DIR>           Report root (default: <repo-root>/target/live-cycle)
  --log-tail-lines <N>         Last lines logs/backlot.log gained this cycle, copied into the
                               report (default 40)
  --data-root <DIR>            Backlot data root override (default: %LOCALAPPDATA%\\Backlot)
  --port <N>                   Studio IPC port (default 7879)

Run control:
  --repeat <N>                 Run N cycles (default 1); stops at the first failed cycle
  --keep-going                 With --repeat, continue after a failed cycle
  --dry-run                    Validate inputs and print the plan; touches nothing
  --format human|json          Output format";

// ---------------------------------------------------------------------------------------------
// Arguments, config file, plan
// ---------------------------------------------------------------------------------------------

/// Raw `live cycle` flags before defaults and the config file are applied.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct CycleArgs {
    pub(crate) help: bool,
    pub(crate) dry_run: bool,
    pub(crate) no_build: bool,
    pub(crate) keep_going: bool,
    pub(crate) launch: Option<String>,
    pub(crate) launch_args: Vec<String>,
    pub(crate) launch_cwd: Option<PathBuf>,
    pub(crate) process_name: Option<String>,
    pub(crate) game_root: Option<PathBuf>,
    pub(crate) data_root: Option<PathBuf>,
    pub(crate) config: Option<PathBuf>,
    pub(crate) repo_root: Option<PathBuf>,
    pub(crate) artifact: Option<PathBuf>,
    pub(crate) core_artifact: Option<PathBuf>,
    pub(crate) asi_dest: Option<PathBuf>,
    pub(crate) report_dir: Option<PathBuf>,
    pub(crate) port: Option<u16>,
    pub(crate) repeat: Option<u32>,
    pub(crate) process_timeout_sec: Option<u64>,
    pub(crate) ipc_timeout_sec: Option<u64>,
    pub(crate) gate_timeout_sec: Option<u64>,
    pub(crate) quit_timeout_sec: Option<u64>,
    pub(crate) settle_sec: Option<u64>,
    pub(crate) poll_ms: Option<u64>,
    pub(crate) smoke_timeout_sec: Option<u32>,
    pub(crate) screenshot_timeout_sec: Option<u32>,
    pub(crate) dict: Option<String>,
    pub(crate) clip: Option<String>,
    pub(crate) log_tail_lines: Option<usize>,
}

/// Parse the tokens after `backlot-cli live`. Unknown flags are errors: an unattended tool must
/// not silently ignore a typo such as `--no-biuld`.
pub(crate) fn parse_cycle_args(args: &[String]) -> Result<CycleArgs, String> {
    fn num<T: std::str::FromStr>(flag: &str, raw: &str) -> Result<T, String> {
        raw.parse::<T>()
            .map_err(|_| format!("flag `{flag}` expects a non-negative integer, got `{raw}`"))
    }

    let mut out = CycleArgs::default();
    let mut it = args.iter().map(String::as_str).peekable();
    if it.peek() == Some(&"cycle") {
        it.next();
    }
    while let Some(flag) = it.next() {
        match flag {
            "--help" | "-h" => out.help = true,
            "--dry-run" => out.dry_run = true,
            "--no-build" => out.no_build = true,
            "--keep-going" => out.keep_going = true,
            "--no-color" => {}
            "--format" | "--launch" | "--launch-arg" | "--launch-cwd" | "--process-name"
            | "--game-root" | "--data-root" | "--config" | "--repo-root" | "--artifact"
            | "--core-artifact" | "--asi-dest" | "--report-dir" | "--port" | "--repeat"
            | "--process-timeout-sec" | "--ipc-timeout-sec" | "--gate-timeout-sec"
            | "--quit-timeout-sec" | "--settle-sec" | "--poll-ms" | "--smoke-timeout-sec"
            | "--screenshot-timeout-sec" | "--dict" | "--clip" | "--log-tail-lines" => {
                let Some(value) = it.next() else {
                    return Err(format!("flag `{flag}` requires a value"));
                };
                match flag {
                    // Already resolved by the caller (`--format` is a global flag).
                    "--format" => {}
                    "--launch" => out.launch = Some(value.to_string()),
                    "--launch-arg" => out.launch_args.push(value.to_string()),
                    "--launch-cwd" => out.launch_cwd = Some(PathBuf::from(value)),
                    "--process-name" => out.process_name = Some(value.to_string()),
                    "--game-root" => out.game_root = Some(PathBuf::from(value)),
                    "--data-root" => out.data_root = Some(PathBuf::from(value)),
                    "--config" => out.config = Some(PathBuf::from(value)),
                    "--repo-root" => out.repo_root = Some(PathBuf::from(value)),
                    "--artifact" => out.artifact = Some(PathBuf::from(value)),
                    "--core-artifact" => out.core_artifact = Some(PathBuf::from(value)),
                    "--asi-dest" => out.asi_dest = Some(PathBuf::from(value)),
                    "--report-dir" => out.report_dir = Some(PathBuf::from(value)),
                    "--port" => out.port = Some(num(flag, value)?),
                    "--repeat" => out.repeat = Some(num(flag, value)?),
                    "--process-timeout-sec" => out.process_timeout_sec = Some(num(flag, value)?),
                    "--ipc-timeout-sec" => out.ipc_timeout_sec = Some(num(flag, value)?),
                    "--gate-timeout-sec" => out.gate_timeout_sec = Some(num(flag, value)?),
                    "--quit-timeout-sec" => out.quit_timeout_sec = Some(num(flag, value)?),
                    "--settle-sec" => out.settle_sec = Some(num(flag, value)?),
                    "--poll-ms" => out.poll_ms = Some(num(flag, value)?),
                    "--smoke-timeout-sec" => out.smoke_timeout_sec = Some(num(flag, value)?),
                    "--screenshot-timeout-sec" => {
                        out.screenshot_timeout_sec = Some(num(flag, value)?);
                    }
                    "--dict" => out.dict = Some(value.to_string()),
                    "--clip" => out.clip = Some(value.to_string()),
                    "--log-tail-lines" => out.log_tail_lines = Some(num(flag, value)?),
                    _ => unreachable!("value flag list and its handlers are kept in sync"),
                }
            }
            other => return Err(format!("unknown `live cycle` argument `{other}`")),
        }
    }
    Ok(out)
}

/// Optional `live-cycle.toml`. Flags win over the file; the file wins over built-in defaults.
/// Relative paths are resolved against the current directory, like the flags.
#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CycleConfigFile {
    pub(crate) game_root: Option<PathBuf>,
    pub(crate) data_root: Option<PathBuf>,
    /// Launch command as an argv array: `["<program>", "<arg>", ...]`.
    pub(crate) launch: Option<Vec<String>>,
    pub(crate) launch_cwd: Option<PathBuf>,
    pub(crate) process_name: Option<String>,
    pub(crate) repo_root: Option<PathBuf>,
    pub(crate) artifact: Option<PathBuf>,
    pub(crate) core_artifact: Option<PathBuf>,
    pub(crate) asi_dest: Option<PathBuf>,
    pub(crate) report_dir: Option<PathBuf>,
    pub(crate) port: Option<u16>,
    pub(crate) process_timeout_sec: Option<u64>,
    pub(crate) ipc_timeout_sec: Option<u64>,
    pub(crate) gate_timeout_sec: Option<u64>,
    pub(crate) quit_timeout_sec: Option<u64>,
    pub(crate) settle_sec: Option<u64>,
    pub(crate) poll_ms: Option<u64>,
    pub(crate) smoke_timeout_sec: Option<u32>,
    pub(crate) screenshot_timeout_sec: Option<u32>,
    pub(crate) log_tail_lines: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LoadedConfig {
    pub(crate) path: PathBuf,
    pub(crate) file: CycleConfigFile,
}

/// Load `--config`, or the default `<data-root>/user/live-cycle.toml` when it exists.
/// An explicit `--config` that cannot be read is an error; a missing default file is not.
fn load_config(args: &CycleArgs, cwd: &Path) -> Result<Option<LoadedConfig>, String> {
    let (path, explicit) = match &args.config {
        Some(p) => (absolutize(cwd, p), true),
        None => {
            let data_root = args.data_root.as_ref().map(|p| absolutize(cwd, p));
            let paths = BacklotPaths::resolve(cwd.to_path_buf(), data_root);
            (paths.user_dir.join(DEFAULT_CONFIG_NAME), false)
        }
    };
    if !explicit && !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("failed to read config `{}`: {e}", path.display()))?;
    let file = toml::from_str::<CycleConfigFile>(&raw)
        .map_err(|e| format!("invalid config `{}`: {e}", path.display()))?;
    Ok(Some(LoadedConfig { path, file }))
}

/// The user-supplied launch command. Spawned directly (no shell), so there is no quoting layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct LaunchSpec {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    pub(crate) cwd: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct CycleTimeouts {
    pub(crate) process_sec: u64,
    pub(crate) ipc_sec: u64,
    pub(crate) gate_sec: u64,
    pub(crate) settle_sec: u64,
    pub(crate) quit_sec: u64,
    pub(crate) poll_ms: u64,
}

/// Fully validated, absolute description of what a run will do. `--dry-run` prints exactly this.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct CyclePlan {
    pub(crate) dry_run: bool,
    pub(crate) repeat: u32,
    pub(crate) keep_going: bool,
    pub(crate) config_path: Option<PathBuf>,
    pub(crate) build: bool,
    pub(crate) build_command: Vec<String>,
    pub(crate) repo_root: PathBuf,
    pub(crate) artifact: PathBuf,
    pub(crate) core_artifact: PathBuf,
    pub(crate) game_root: PathBuf,
    pub(crate) asi_dest: PathBuf,
    pub(crate) asi_backup: PathBuf,
    pub(crate) core_dest: PathBuf,
    pub(crate) launch: LaunchSpec,
    pub(crate) process_name: Option<String>,
    pub(crate) port: u16,
    pub(crate) timeouts: CycleTimeouts,
    pub(crate) smoke: SmokeOptions,
    pub(crate) screenshot_timeout_sec: u32,
    pub(crate) data_root: PathBuf,
    pub(crate) backlot_log: PathBuf,
    pub(crate) loader_log: PathBuf,
    pub(crate) log_tail_lines: usize,
    pub(crate) run_dir: PathBuf,
    pub(crate) warnings: Vec<String>,
}

/// Ambient inputs of [`build_plan`], passed explicitly so tests do not depend on the process.
#[derive(Debug, Clone)]
pub(crate) struct PlanContext {
    pub(crate) cwd: PathBuf,
    pub(crate) cargo_target_dir: Option<PathBuf>,
    pub(crate) run_id: String,
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn absolutize(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        normalize_lexically(path)
    } else {
        normalize_lexically(&base.join(path))
    }
}

/// True when one whitespace-separated token of a launch command selects online / multiplayer.
///
/// Stricter than the runtime's exact-match list on purpose: any `-flag` whose name contains
/// `online` or `multiplayer` is refused (which covers every entry of [`FORBIDDEN_ONLINE_FLAGS`]),
/// `/flag` spellings of the listed names are refused, and so is a URL-style launch target that
/// mentions either word.
pub(crate) fn token_is_online_flag(token: &str) -> bool {
    let t = token
        .trim_matches(|c| c == '"' || c == '\'')
        .to_ascii_lowercase();
    let mentions_online = |s: &str| s.contains("online") || s.contains("multiplayer");
    if t.contains("://") {
        return mentions_online(&t);
    }
    let name = t
        .trim_start_matches(['-', '/'])
        .split(['=', ':'])
        .next()
        .unwrap_or("");
    if t.starts_with('-') {
        mentions_online(name)
    } else if t.starts_with('/') {
        FORBIDDEN_ONLINE_FLAGS
            .iter()
            .any(|f| f.trim_start_matches('-') == name)
    } else {
        false
    }
}

/// First launch token (program or argument, split on whitespace) that selects online play.
pub(crate) fn find_forbidden_online_flag(launch: &LaunchSpec) -> Option<String> {
    std::iter::once(&launch.program)
        .chain(launch.args.iter())
        .flat_map(|arg| arg.split_whitespace())
        .find(|tok| token_is_online_flag(tok))
        .map(str::to_string)
}

/// Refuse any deploy destination that is not a file path strictly inside `game_root`.
///
/// Checked lexically (no `..`, must be under the root) and again through the filesystem: the
/// nearest existing ancestor of `dest` must canonicalize inside the canonical game root, so a
/// symlinked or junctioned sub-directory cannot redirect the write elsewhere.
pub(crate) fn check_deploy_target(game_root: &Path, dest: &Path) -> Result<(), String> {
    let outside = || {
        format!(
            "deploy target `{}` is outside the game root `{}`",
            dest.display(),
            game_root.display()
        )
    };
    let rel = dest.strip_prefix(game_root).map_err(|_| outside())?;
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(outside());
    }
    let canon_root = fs::canonicalize(game_root)
        .map_err(|e| format!("game root `{}` is not accessible: {e}", game_root.display()))?;
    let mut probe = dest.parent();
    while let Some(dir) = probe {
        if dir.exists() {
            let canon = fs::canonicalize(dir)
                .map_err(|e| format!("cannot resolve `{}`: {e}", dir.display()))?;
            if !canon.starts_with(&canon_root) {
                return Err(format!(
                    "deploy target `{}` resolves to `{}`, outside the game root (symlink or junction?)",
                    dest.display(),
                    canon.display()
                ));
            }
            break;
        }
        probe = dir.parent();
    }
    if dest.is_dir() {
        return Err(format!("deploy target `{}` is a directory", dest.display()));
    }
    Ok(())
}

fn plan_error(code: &str, field: &str, message: String, hint: Option<&str>) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        severity: Severity::Error,
        path: None,
        field: Some(field.into()),
        message,
        hint: hint.map(Into::into),
    }
}

/// Merge flags, config file and defaults into a validated [`CyclePlan`].
///
/// Read-only: it inspects the filesystem (does the game root exist, is the artifact there) but
/// creates, writes, spawns and contacts nothing. Every problem is reported, not just the first.
pub(crate) fn build_plan(
    args: &CycleArgs,
    config: Option<&LoadedConfig>,
    ctx: &PlanContext,
) -> Result<CyclePlan, Vec<Diagnostic>> {
    let empty = CycleConfigFile::default();
    let cfg = config.map_or(&empty, |c| &c.file);
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    // Launch command: explicit only. `--launch` replaces the config command; `--launch-arg`
    // always appends.
    let base_command: Option<(String, Vec<String>)> = match (&args.launch, &cfg.launch) {
        (Some(program), _) => Some((program.clone(), Vec::new())),
        (None, Some(argv)) => argv
            .split_first()
            .map(|(program, rest)| (program.clone(), rest.to_vec())),
        (None, None) => None,
    };
    if !base_command
        .as_ref()
        .is_some_and(|(program, _)| !program.trim().is_empty())
    {
        errors.push(plan_error(
            "E0982",
            "launch",
            "no launch command: `live cycle` never guesses how to start the game".into(),
            Some("Pass `--launch <program>` (plus `--launch-arg <arg>` as needed) or set `launch = [\"<program>\", \"<arg>\"]` in the config file. It must start Story Mode."),
        ));
    }
    let (program, mut launch_args) = base_command.unwrap_or_default();
    launch_args.extend(args.launch_args.iter().cloned());
    let launch = LaunchSpec {
        program,
        args: launch_args,
        cwd: args
            .launch_cwd
            .as_ref()
            .or(cfg.launch_cwd.as_ref())
            .map(|p| absolutize(&ctx.cwd, p)),
    };
    if let Some(token) = find_forbidden_online_flag(&launch) {
        errors.push(plan_error(
            "E0983",
            "launch",
            format!("refused launch command: `{token}` selects an online / multiplayer session"),
            Some("`live cycle` is for Story Mode only. Remove the flag; there is no override."),
        ));
    }
    if let Some(dir) = &launch.cwd {
        if !dir.is_dir() {
            errors.push(plan_error(
                "E0982",
                "launch_cwd",
                format!("launch working directory `{}` does not exist", dir.display()),
                None,
            ));
        }
    }

    let process_name = args
        .process_name
        .clone()
        .or_else(|| cfg.process_name.clone());
    match &process_name {
        Some(name) => {
            let valid = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '));
            if !valid {
                errors.push(plan_error(
                    "E0982",
                    "process_name",
                    format!("invalid process image name `{name}`"),
                    Some("Use the bare image name as shown by Task Manager, for example `RDR2.exe`."),
                ));
            }
        }
        None => warnings.push(
            "no --process-name: only the launched process itself is tracked. If the launch command is a launcher or stub that hands off to another process, the cycle cannot see or stop the game; pass --process-name <IMAGE.exe>.".into(),
        ),
    }

    // Game root and deploy target.
    let game_root = args
        .game_root
        .as_ref()
        .or(cfg.game_root.as_ref())
        .map(|p| absolutize(&ctx.cwd, p));
    let game_root_ok = match &game_root {
        None => {
            errors.push(plan_error(
                "E0982",
                "game_root",
                "no game root: the deploy target is never guessed".into(),
                Some("Pass `--game-root <GAME_DIR>` or set `game_root` in the config file."),
            ));
            false
        }
        Some(dir) if !dir.is_dir() => {
            errors.push(plan_error(
                "E0982",
                "game_root",
                format!("game root `{}` is not an existing directory", dir.display()),
                None,
            ));
            false
        }
        Some(_) => true,
    };
    let game_root = game_root.unwrap_or_default();

    let asi_rel = args
        .asi_dest
        .clone()
        .or_else(|| cfg.asi_dest.clone())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ASI_DEST));
    let asi_rel_ok = !asi_rel.as_os_str().is_empty()
        && asi_rel.components().all(|c| matches!(c, Component::Normal(_)))
        && asi_rel
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("asi"));
    if !asi_rel_ok {
        errors.push(plan_error(
            "E0982",
            "asi_dest",
            format!(
                "`--asi-dest {}` must be a relative `.asi` path inside the game root (no drive, no `..`)",
                asi_rel.display()
            ),
            Some("Default is `Backlot/Backlot.asi`."),
        ));
    }
    let asi_dest = normalize_lexically(&game_root.join(&asi_rel));
    if game_root_ok && asi_rel_ok {
        if let Err(message) = check_deploy_target(&game_root, &asi_dest) {
            errors.push(plan_error("E0982", "asi_dest", message, None));
        }
        // The stock loader scans `.`, `Backlot` and `scripts`; a second copy would be loaded too
        // (or instead), so the cycle would be testing a stale module.
        for other in ["Backlot.asi", "Backlot/Backlot.asi", "scripts/Backlot.asi"] {
            let other_path = game_root.join(other);
            if other_path != asi_dest && other_path.is_file() {
                warnings.push(format!(
                    "another copy exists at `{}`; it is not updated by this cycle and an ASI loader may load it as well",
                    other_path.display()
                ));
            }
        }
    }

    // Build inputs.
    let build = !args.no_build;
    let repo_root = absolutize(
        &ctx.cwd,
        args.repo_root
            .as_deref()
            .or(cfg.repo_root.as_deref())
            .unwrap_or(Path::new(".")),
    );
    if build && !repo_root.join("Cargo.toml").is_file() {
        errors.push(plan_error(
            "E0982",
            "repo_root",
            format!(
                "`{}` has no Cargo.toml, so `{}` cannot run there",
                repo_root.display(),
                BUILD_COMMAND.join(" ")
            ),
            Some("Run from the Backlot workspace root, pass `--repo-root <DIR>`, or use `--no-build` with `--artifact <FILE>`."),
        ));
    }
    let target_dir = match &ctx.cargo_target_dir {
        Some(dir) => absolutize(&repo_root, dir),
        None => repo_root.join("target"),
    };
    let artifact = match args.artifact.as_ref().or(cfg.artifact.as_ref()) {
        Some(p) => absolutize(&ctx.cwd, p),
        None => target_dir.join("release").join(DEFAULT_ARTIFACT_NAME),
    };
    let explicit_core_artifact = args.core_artifact.as_ref().or(cfg.core_artifact.as_ref());
    let core_artifact = match explicit_core_artifact {
        Some(p) => absolutize(&ctx.cwd, p),
        None => target_dir.join("release").join(DEFAULT_CORE_ARTIFACT_NAME),
    };
    if !build && !artifact.is_file() {
        errors.push(plan_error(
            "E0982",
            "artifact",
            format!("`--no-build` given but `{}` does not exist", artifact.display()),
            Some("Drop `--no-build`, or point `--artifact` at an already built module."),
        ));
    }
    if !build && explicit_core_artifact.is_some() && !core_artifact.is_file() {
        errors.push(plan_error(
            "E0982",
            "core_artifact",
            format!(
                "`--no-build` given with `--core-artifact`, but `{}` does not exist",
                core_artifact.display()
            ),
            Some("Drop `--no-build`, or point `--core-artifact` at an already built backlot_core.dll."),
        ));
    }
    let core_dest = asi_dest
        .parent()
        .unwrap_or(&game_root)
        .join(DEFAULT_CORE_FILENAME);

    let repeat = args.repeat.unwrap_or(1);
    if repeat == 0 {
        errors.push(plan_error(
            "E0982",
            "repeat",
            "`--repeat` must be at least 1".into(),
            None,
        ));
    }

    let data_root_override = args
        .data_root
        .as_ref()
        .or(cfg.data_root.as_ref())
        .map(|p| absolutize(&ctx.cwd, p));
    let paths = BacklotPaths::resolve(game_root.clone(), data_root_override);
    let report_dir = match args.report_dir.as_ref().or(cfg.report_dir.as_ref()) {
        Some(p) => absolutize(&ctx.cwd, p),
        None => repo_root.join("target").join("live-cycle"),
    };

    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(CyclePlan {
        dry_run: args.dry_run,
        repeat,
        keep_going: args.keep_going,
        config_path: config.map(|c| c.path.clone()),
        build,
        build_command: BUILD_COMMAND.iter().map(ToString::to_string).collect(),
        repo_root,
        artifact,
        core_artifact,
        asi_backup: backup_path_for(&asi_dest),
        asi_dest,
        core_dest,
        loader_log: game_root.join("BacklotLoader.log"),
        game_root,
        launch,
        process_name,
        port: args.port.or(cfg.port).unwrap_or(DEFAULT_STUDIO_IPC_PORT),
        timeouts: CycleTimeouts {
            process_sec: args
                .process_timeout_sec
                .or(cfg.process_timeout_sec)
                .unwrap_or(120),
            ipc_sec: args.ipc_timeout_sec.or(cfg.ipc_timeout_sec).unwrap_or(300),
            gate_sec: args.gate_timeout_sec.or(cfg.gate_timeout_sec).unwrap_or(120),
            settle_sec: args.settle_sec.or(cfg.settle_sec).unwrap_or(0),
            quit_sec: args.quit_timeout_sec.or(cfg.quit_timeout_sec).unwrap_or(30),
            poll_ms: args.poll_ms.or(cfg.poll_ms).unwrap_or(1000).max(50),
        },
        smoke: SmokeOptions {
            dict: args
                .dict
                .clone()
                .unwrap_or_else(|| DEFAULT_SMOKE_DICT.to_string()),
            clip: args
                .clip
                .clone()
                .unwrap_or_else(|| DEFAULT_SMOKE_CLIP.to_string()),
            timeout_sec: args
                .smoke_timeout_sec
                .or(cfg.smoke_timeout_sec)
                .unwrap_or(DEFAULT_SMOKE_TIMEOUT_SEC),
        },
        screenshot_timeout_sec: args
            .screenshot_timeout_sec
            .or(cfg.screenshot_timeout_sec)
            .unwrap_or(DEFAULT_SCREENSHOT_TIMEOUT_SEC),
        data_root: paths.data_root.clone(),
        backlot_log: paths.logs_dir.join("backlot.log"),
        log_tail_lines: args.log_tail_lines.or(cfg.log_tail_lines).unwrap_or(40),
        run_dir: report_dir.join(format!("run-{}", ctx.run_id)),
        warnings,
    })
}

// ---------------------------------------------------------------------------------------------
// Side-effect boundary
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DeployOutcome {
    pub(crate) bytes: u64,
    /// The destination already held identical bytes, so nothing was written.
    pub(crate) unchanged: bool,
    /// Where the previous `Backlot.asi` was kept, when one was replaced.
    pub(crate) backup: Option<PathBuf>,
}

/// Everything a cycle does to the outside world. The driver holds no other I/O, so a fake
/// implementation can run a complete cycle (including every timeout) in memory.
pub(crate) trait CycleEnv {
    fn approved_game(&mut self, plan: &CyclePlan) -> bool;

    /// Monotonic milliseconds; only differences are used.
    fn now_ms(&mut self) -> u64;
    fn unix_ms(&mut self) -> u64;
    fn sleep_ms(&mut self, ms: u64);
    fn build(&mut self, repo_root: &Path, command: &[String]) -> Result<(), String>;
    fn deploy(
        &mut self,
        game_root: &Path,
        artifact: &Path,
        dest: &Path,
    ) -> Result<DeployOutcome, String>;
    fn deploy_core(
        &mut self,
        game_root: &Path,
        artifact: &Path,
        dest: &Path,
    ) -> Result<DeployOutcome, String> {
        let _ = (game_root, artifact, dest);
        Ok(DeployOutcome {
            bytes: 0,
            unchanged: true,
            backup: None,
        })
    }
    fn spawn(&mut self, launch: &LaunchSpec) -> Result<u32, String>;
    /// PIDs of running processes with this image name.
    fn pids_by_image(&mut self, image: &str) -> Result<Vec<u32>, String>;
    fn pid_alive(&mut self, pid: u32) -> Result<bool, String>;
    /// Force-terminate `pid` and its descendants.
    fn kill_tree(&mut self, pid: u32) -> Result<(), String>;
    fn ipc_status(&mut self, port: u16) -> Result<LiveSessionStatus, String>;
    fn smoke(&mut self, port: u16, opts: &SmokeOptions) -> SmokeOutcome;
    fn screenshot(
        &mut self,
        port: u16,
        out_dir: &Path,
        timeout_sec: u32,
    ) -> Result<LiveFrameCaptureStatus, String>;
    fn list_png_files(&mut self, dir: &Path) -> Vec<PathBuf>;
    /// Current size of the log in bytes (0 when it does not exist yet).
    fn log_len(&mut self, path: &Path) -> u64;
    /// Last `max_lines` lines written at or after byte `from_offset` (the whole file when it is
    /// now shorter than that, i.e. it was rotated). `None` when the log cannot be read.
    fn read_log_tail(
        &mut self,
        path: &Path,
        from_offset: u64,
        max_lines: usize,
    ) -> Option<Vec<String>>;
    fn write_report(&mut self, path: &Path, json: &str) -> Result<(), String>;
    /// One line of human progress for a run that can take minutes (stderr in production, so
    /// the `--format json` document on stdout stays intact).
    fn progress(&mut self, line: &str);
}

// ---------------------------------------------------------------------------------------------
// Report types
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CycleStep {
    Preflight,
    Build,
    Deploy,
    Launch,
    WaitProcess,
    WaitIpc,
    WaitGate,
    Smoke,
    Screenshot,
    Quit,
}

impl CycleStep {
    pub(crate) const ALL: [CycleStep; 10] = [
        CycleStep::Preflight,
        CycleStep::Build,
        CycleStep::Deploy,
        CycleStep::Launch,
        CycleStep::WaitProcess,
        CycleStep::WaitIpc,
        CycleStep::WaitGate,
        CycleStep::Smoke,
        CycleStep::Screenshot,
        CycleStep::Quit,
    ];

    fn label(self) -> &'static str {
        match self {
            CycleStep::Preflight => "preflight",
            CycleStep::Build => "build",
            CycleStep::Deploy => "deploy",
            CycleStep::Launch => "launch",
            CycleStep::WaitProcess => "wait_process",
            CycleStep::WaitIpc => "wait_ipc",
            CycleStep::WaitGate => "wait_gate",
            CycleStep::Smoke => "smoke",
            CycleStep::Screenshot => "screenshot",
            CycleStep::Quit => "quit",
        }
    }
}

/// The state machine's transition table. Before the launch a failure ends the cycle (there is
/// nothing to stop). After it, every path — pass or fail — ends in [`CycleStep::Quit`], and a
/// failed smoke run still takes the screenshot because that is the evidence one wants then.
pub(crate) fn next_step(step: CycleStep, passed: bool) -> Option<CycleStep> {
    match (step, passed) {
        (CycleStep::Preflight, true) => Some(CycleStep::Build),
        (CycleStep::Build, true) => Some(CycleStep::Deploy),
        (CycleStep::Deploy, true) => Some(CycleStep::Launch),
        (CycleStep::Launch, true) => Some(CycleStep::WaitProcess),
        (
            CycleStep::Preflight | CycleStep::Build | CycleStep::Deploy | CycleStep::Launch,
            false,
        ) => None,
        (CycleStep::WaitProcess, true) => Some(CycleStep::WaitIpc),
        (CycleStep::WaitIpc, true) => Some(CycleStep::WaitGate),
        (CycleStep::WaitGate, true) => Some(CycleStep::Smoke),
        (CycleStep::WaitProcess | CycleStep::WaitIpc | CycleStep::WaitGate, false) => {
            Some(CycleStep::Quit)
        }
        (CycleStep::Smoke, _) => Some(CycleStep::Screenshot),
        (CycleStep::Screenshot, _) => Some(CycleStep::Quit),
        (CycleStep::Quit, _) => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StepStatus {
    Passed,
    Failed,
    Skipped,
    NotRun,
}

impl StepStatus {
    fn tag(self) -> &'static str {
        match self {
            StepStatus::Passed => "PASS",
            StepStatus::Failed => "FAIL",
            StepStatus::Skipped => "SKIP",
            StepStatus::NotRun => " -- ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FailureKind {
    UnsupportedGameBuild,
    /// A game process with the tracked image name was already running.
    GameAlreadyRunning,
    /// Something already answers on the Studio IPC port before the launch.
    IpcPortBusy,
    ProcessQueryFailed,
    BuildFailed,
    DeployFailed,
    ForbiddenOnlineFlag,
    LaunchFailed,
    /// The game process never appeared.
    ProcessTimeout,
    /// The game process disappeared while the cycle was waiting on it.
    ProcessExited,
    /// The process is up but the Studio IPC port never answered.
    IpcTimeout,
    /// IPC answers but the safety gate never confirmed single-player: Backlot stayed inert.
    GateTimeout,
    SmokeFailed,
    ScreenshotFailed,
    /// The game this cycle launched could not be confirmed stopped.
    QuitFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct StepReport {
    pub(crate) step: CycleStep,
    pub(crate) status: StepStatus,
    pub(crate) elapsed_ms: u64,
    pub(crate) detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) failure: Option<FailureKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CycleFailure {
    pub(crate) step: CycleStep,
    pub(crate) kind: FailureKind,
    pub(crate) message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ScreenshotReport {
    pub(crate) ok: bool,
    pub(crate) dir: PathBuf,
    pub(crate) files: Vec<PathBuf>,
    pub(crate) written_frames: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) backend: String,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CycleChecks {
    pub(crate) smoke: Option<SmokeOutcome>,
    pub(crate) screenshot: Option<ScreenshotReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct GameReport {
    /// `process_name` or `launched_pid`.
    pub(crate) tracking: &'static str,
    pub(crate) process_name: Option<String>,
    pub(crate) launched_pid: Option<u32>,
    /// Every PID this cycle attributed to the game.
    pub(crate) pids: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CyclePaths {
    pub(crate) report: PathBuf,
    pub(crate) cycle_dir: PathBuf,
    pub(crate) screenshot_dir: PathBuf,
    pub(crate) screenshots: Vec<PathBuf>,
    pub(crate) backlot_log: PathBuf,
    pub(crate) loader_log: PathBuf,
    pub(crate) artifact: PathBuf,
    pub(crate) deployed_asi: PathBuf,
}

/// One `report.json`. `steps` always lists all ten steps in order (`not_run` for unreached ones).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct CycleReport {
    pub(crate) schema: &'static str,
    pub(crate) cycle: u32,
    pub(crate) of: u32,
    pub(crate) ok: bool,
    pub(crate) started_unix_ms: u64,
    pub(crate) elapsed_ms: u64,
    pub(crate) failure: Option<CycleFailure>,
    /// True when the quit step failed: the game may still be running and holding `Backlot.asi`.
    pub(crate) game_left_running: bool,
    pub(crate) steps: Vec<StepReport>,
    pub(crate) checks: CycleChecks,
    /// Last Studio IPC status seen during the waits.
    pub(crate) session: Option<LiveSessionStatus>,
    pub(crate) game: GameReport,
    pub(crate) deploy: Option<DeployOutcome>,
    pub(crate) paths: CyclePaths,
    /// Last lines `logs/backlot.log` gained during this cycle, read after the game stopped. Empty
    /// when Backlot wrote nothing (it was never loaded); `null` when the log is unreadable or the
    /// game was never launched.
    pub(crate) log_tail: Option<Vec<String>>,
}

#[cfg(test)]
impl CycleReport {
    pub(crate) fn step(&self, step: CycleStep) -> &StepReport {
        self.steps
            .iter()
            .find(|s| s.step == step)
            .expect("report lists every step")
    }
}

/// What `live cycle` prints with `--format json`, and what `summary.json` holds.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RunOutcome {
    pub(crate) command: &'static str,
    pub(crate) ok: bool,
    pub(crate) dry_run: bool,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) plan: Option<CyclePlan>,
    pub(crate) cycles_requested: u32,
    pub(crate) cycles_passed: u32,
    pub(crate) cycles: Vec<CycleReport>,
    /// Why fewer cycles ran than requested, when that happened.
    pub(crate) aborted: Option<String>,
    pub(crate) summary_path: Option<PathBuf>,
}

impl RunOutcome {
    fn rejected(dry_run: bool, diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            command: "live cycle",
            ok: false,
            dry_run,
            diagnostics,
            plan: None,
            cycles_requested: 0,
            cycles_passed: 0,
            cycles: Vec::new(),
            aborted: None,
            summary_path: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
struct StepOutcome {
    status: StepStatus,
    detail: String,
    failure: Option<FailureKind>,
}

impl StepOutcome {
    fn pass(detail: impl Into<String>) -> Self {
        Self {
            status: StepStatus::Passed,
            detail: detail.into(),
            failure: None,
        }
    }

    fn skip(detail: impl Into<String>) -> Self {
        Self {
            status: StepStatus::Skipped,
            detail: detail.into(),
            failure: None,
        }
    }

    fn fail(kind: FailureKind, detail: impl Into<String>) -> Self {
        Self {
            status: StepStatus::Failed,
            detail: detail.into(),
            failure: Some(kind),
        }
    }
}

/// Mutable facts gathered while one cycle runs.
#[derive(Debug)]
struct CycleState {
    screenshot_dir: PathBuf,
    launched_pid: Option<u32>,
    game_pids: Vec<u32>,
    first_tick: Option<u64>,
    last_status: Option<LiveSessionStatus>,
    /// Size of `backlot.log` just before the launch.
    log_offset: u64,
    deploy: Option<DeployOutcome>,
    smoke: Option<SmokeOutcome>,
    screenshot: Option<ScreenshotReport>,
}

impl CycleState {
    fn note_status(&mut self, status: LiveSessionStatus) {
        self.first_tick.get_or_insert(status.tick);
        self.last_status = Some(status);
    }
}

/// PIDs currently alive that this cycle is allowed to treat as "the game it launched".
///
/// With a process name: every process of that image (the launch step refuses to start while one
/// already exists, so they all postdate the launch). Without: only the spawned process itself.
fn tracked_live_pids(
    env: &mut dyn CycleEnv,
    plan: &CyclePlan,
    st: &mut CycleState,
) -> Result<Vec<u32>, String> {
    match &plan.process_name {
        Some(name) => {
            let live = env.pids_by_image(name)?;
            for pid in &live {
                if !st.game_pids.contains(pid) {
                    st.game_pids.push(*pid);
                }
            }
            Ok(live)
        }
        None => match st.launched_pid {
            Some(pid) if env.pid_alive(pid)? => Ok(vec![pid]),
            _ => Ok(Vec::new()),
        },
    }
}

fn handoff_hint(plan: &CyclePlan) -> &'static str {
    if plan.process_name.is_none() {
        " If the launch command is a launcher or stub that hands off to another process, pass --process-name <IMAGE.exe>."
    } else {
        ""
    }
}

fn step_preflight(env: &mut dyn CycleEnv, plan: &CyclePlan) -> StepOutcome {
    if !env.approved_game(plan) {
        return StepOutcome::fail(
            FailureKind::UnsupportedGameBuild,
            backlot_bridge::game_build::REFUSAL.to_owned(),
        );
    }
    if let Some(name) = &plan.process_name {
        match env.pids_by_image(name) {
            Err(e) => {
                return StepOutcome::fail(
                    FailureKind::ProcessQueryFailed,
                    format!("cannot list `{name}` processes: {e}"),
                )
            }
            Ok(pids) if !pids.is_empty() => {
                return StepOutcome::fail(
                    FailureKind::GameAlreadyRunning,
                    format!(
                        "`{name}` is already running (pid {pids:?}). `live cycle` must start the game itself and never stops a process it did not launch; close the game and retry."
                    ),
                )
            }
            Ok(_) => {}
        }
    }
    if let Ok(status) = env.ipc_status(plan.port) {
        return StepOutcome::fail(
            FailureKind::IpcPortBusy,
            format!(
                "a Backlot session already answers on 127.0.0.1:{} (build={}, tick={}); the cycle could not tell it apart from the game it is about to launch. Close that game and retry.",
                plan.port, status.game_build, status.tick
            ),
        );
    }
    StepOutcome::pass(format!(
        "no tracked game process running; 127.0.0.1:{} is silent",
        plan.port
    ))
}

fn step_build(env: &mut dyn CycleEnv, plan: &CyclePlan) -> StepOutcome {
    if !plan.build {
        return StepOutcome::skip("--no-build");
    }
    match env.build(&plan.repo_root, &plan.build_command) {
        Ok(()) => StepOutcome::pass(plan.build_command.join(" ")),
        Err(e) => StepOutcome::fail(FailureKind::BuildFailed, e),
    }
}

fn step_deploy(env: &mut dyn CycleEnv, plan: &CyclePlan, st: &mut CycleState) -> StepOutcome {
    match env.deploy(&plan.game_root, &plan.artifact, &plan.asi_dest) {
        Ok(outcome) => {
            let mut detail = if outcome.unchanged {
                format!(
                    "`{}` already identical ({} bytes); not rewritten",
                    plan.asi_dest.display(),
                    outcome.bytes
                )
            } else {
                format!(
                    "copied {} bytes to `{}`{}",
                    outcome.bytes,
                    plan.asi_dest.display(),
                    outcome
                        .backup
                        .as_ref()
                        .map(|b| format!(" (previous kept as `{}`)", b.display()))
                        .unwrap_or_default()
                )
            };
            if plan.build || plan.core_artifact.is_file() {
                match env.deploy_core(&plan.game_root, &plan.core_artifact, &plan.core_dest) {
                    Ok(core_out) if core_out.bytes > 0 => {
                        detail.push_str(&format!(
                            "; core: {} bytes -> `{}`",
                            core_out.bytes,
                            plan.core_dest.display()
                        ));
                    }
                    Ok(_) => {}
                    Err(e) => return StepOutcome::fail(FailureKind::DeployFailed, e),
                }
            }
            st.deploy = Some(outcome);
            StepOutcome::pass(detail)
        }
        Err(e) => StepOutcome::fail(FailureKind::DeployFailed, e),
    }
}

fn step_launch(env: &mut dyn CycleEnv, plan: &CyclePlan, st: &mut CycleState) -> StepOutcome {
    // Checked again here so no caller can reach `spawn` with an online flag.
    if let Some(token) = find_forbidden_online_flag(&plan.launch) {
        return StepOutcome::fail(
            FailureKind::ForbiddenOnlineFlag,
            format!("refused launch command: `{token}` selects an online / multiplayer session"),
        );
    }
    // Re-check right before spawning: the build may have taken minutes since the preflight, and
    // every process of this image seen after this point is treated as ours to stop.
    if let Some(name) = &plan.process_name {
        match env.pids_by_image(name) {
            Err(e) => {
                return StepOutcome::fail(
                    FailureKind::ProcessQueryFailed,
                    format!("cannot list `{name}` processes: {e}"),
                )
            }
            Ok(pids) if !pids.is_empty() => {
                return StepOutcome::fail(
                    FailureKind::GameAlreadyRunning,
                    format!("`{name}` started running (pid {pids:?}) before the launch; not launching a second copy and not stopping that one"),
                )
            }
            Ok(_) => {}
        }
    }
    // Everything the log gains from here on belongs to this cycle.
    st.log_offset = env.log_len(&plan.backlot_log);
    match env.spawn(&plan.launch) {
        Ok(pid) => {
            st.launched_pid = Some(pid);
            if plan.process_name.is_none() {
                st.game_pids.push(pid);
            }
            StepOutcome::pass(format!("spawned `{}` as pid {pid}", plan.launch.program))
        }
        Err(e) => StepOutcome::fail(FailureKind::LaunchFailed, e),
    }
}

fn step_wait_process(
    env: &mut dyn CycleEnv,
    plan: &CyclePlan,
    st: &mut CycleState,
) -> StepOutcome {
    let Some(name) = &plan.process_name else {
        let pid = st.launched_pid.unwrap_or_default();
        return match env.pid_alive(pid) {
            Ok(true) => StepOutcome::pass(format!(
                "tracking launched pid {pid} (no --process-name)"
            )),
            Ok(false) => StepOutcome::fail(
                FailureKind::ProcessExited,
                format!(
                    "the launch command (pid {pid}) exited immediately, so there is no game process to track.{}",
                    handoff_hint(plan)
                ),
            ),
            Err(e) => StepOutcome::fail(
                FailureKind::ProcessQueryFailed,
                format!("cannot query pid {pid}: {e}"),
            ),
        };
    };
    let deadline = env.now_ms() + plan.timeouts.process_sec * 1000;
    let mut last_error = None;
    loop {
        match tracked_live_pids(env, plan, st) {
            Ok(pids) if !pids.is_empty() => {
                return StepOutcome::pass(format!("`{name}` is running (pid {pids:?})"))
            }
            Ok(_) => {}
            Err(e) => last_error = Some(e),
        }
        if env.now_ms() >= deadline {
            return StepOutcome::fail(
                FailureKind::ProcessTimeout,
                format!(
                    "process not up: no `{name}` process appeared within {}s of running the launch command{}",
                    plan.timeouts.process_sec,
                    last_error
                        .map(|e| format!(" (last process query error: {e})"))
                        .unwrap_or_default()
                ),
            );
        }
        env.sleep_ms(plan.timeouts.poll_ms);
    }
}

enum SessionWait {
    Ready(LiveSessionStatus),
    TimedOut,
    ProcessGone,
}

/// Poll Studio IPC until `ready(status)`, the timeout, or the tracked game process having been
/// gone for [`PROCESS_GONE_GRACE_MS`]. Always probes at least once.
fn wait_for_session(
    env: &mut dyn CycleEnv,
    plan: &CyclePlan,
    st: &mut CycleState,
    timeout_sec: u64,
    ready: fn(&LiveSessionStatus) -> bool,
) -> SessionWait {
    let deadline = env.now_ms() + timeout_sec * 1000;
    let mut gone_since: Option<u64> = None;
    loop {
        if let Ok(status) = env.ipc_status(plan.port) {
            let is_ready = ready(&status);
            st.note_status(status.clone());
            if is_ready {
                return SessionWait::Ready(status);
            }
        }
        let now = env.now_ms();
        match tracked_live_pids(env, plan, st) {
            Ok(pids) if pids.is_empty() => {
                let since = *gone_since.get_or_insert(now);
                if now - since >= PROCESS_GONE_GRACE_MS {
                    return SessionWait::ProcessGone;
                }
            }
            Ok(_) => gone_since = None,
            // A failed process query is not evidence that the game died.
            Err(_) => {}
        }
        if now >= deadline {
            return SessionWait::TimedOut;
        }
        env.sleep_ms(plan.timeouts.poll_ms);
    }
}

fn step_wait_ipc(env: &mut dyn CycleEnv, plan: &CyclePlan, st: &mut CycleState) -> StepOutcome {
    match wait_for_session(env, plan, st, plan.timeouts.ipc_sec, |_| true) {
        SessionWait::Ready(status) => StepOutcome::pass(format!(
            "Studio IPC answered on 127.0.0.1:{} (attached={}, build={}, tick={})",
            plan.port, status.attached, status.game_build, status.tick
        )),
        SessionWait::TimedOut => StepOutcome::fail(
            FailureKind::IpcTimeout,
            format!(
                "IPC not up: the game process is running (pid {:?}) but Studio IPC on 127.0.0.1:{} never answered within {}s. Backlot.asi was not loaded or did not finish bootstrapping; see `{}` and the log tail.",
                st.game_pids,
                plan.port,
                plan.timeouts.ipc_sec,
                plan.loader_log.display()
            ),
        ),
        SessionWait::ProcessGone => StepOutcome::fail(
            FailureKind::ProcessExited,
            format!(
                "the game process exited before Studio IPC came up (crash during startup?).{}",
                handoff_hint(plan)
            ),
        ),
    }
}

fn step_wait_gate(env: &mut dyn CycleEnv, plan: &CyclePlan, st: &mut CycleState) -> StepOutcome {
    match wait_for_session(env, plan, st, plan.timeouts.gate_sec, |s| s.single_player_safe) {
        SessionWait::Ready(status) => {
            let settle = plan.timeouts.settle_sec;
            if settle > 0 {
                env.sleep_ms(settle * 1000);
            }
            StepOutcome::pass(format!(
                "safety gate confirmed single-player at tick {}{}",
                status.tick,
                if settle > 0 {
                    format!("; settled {settle}s")
                } else {
                    String::new()
                }
            ))
        }
        SessionWait::TimedOut => {
            let (attached, last_tick) = st
                .last_status
                .as_ref()
                .map_or((false, 0), |s| (s.attached, s.tick));
            StepOutcome::fail(
                FailureKind::GateTimeout,
                format!(
                    "gate never confirmed: Studio IPC answers but `single_player_safe` stayed false for {}s (attached={attached}, tick {} -> {last_tick}). The safety gate did not prove single-player, so Backlot stayed inert. This is a failed cycle, not a hang.",
                    plan.timeouts.gate_sec,
                    st.first_tick.unwrap_or(last_tick),
                ),
            )
        }
        SessionWait::ProcessGone => StepOutcome::fail(
            FailureKind::ProcessExited,
            "the game process exited while waiting for the safety gate".to_string(),
        ),
    }
}

fn step_smoke(env: &mut dyn CycleEnv, plan: &CyclePlan, st: &mut CycleState) -> StepOutcome {
    let outcome = env.smoke(plan.port, &plan.smoke);
    let total = outcome.checks.len();
    let failed: Vec<&str> = outcome
        .checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| c.name)
        .collect();
    let result = if outcome.ok {
        StepOutcome::pass(format!("{total}/{total} smoke checks passed"))
    } else {
        StepOutcome::fail(
            FailureKind::SmokeFailed,
            format!(
                "{}/{total} smoke checks failed: {}",
                failed.len(),
                failed.join(", ")
            ),
        )
    };
    st.smoke = Some(outcome);
    result
}

fn step_screenshot(
    env: &mut dyn CycleEnv,
    plan: &CyclePlan,
    st: &mut CycleState,
) -> StepOutcome {
    let dir = st.screenshot_dir.clone();
    let (report, result) = match env.screenshot(plan.port, &dir, plan.screenshot_timeout_sec) {
        Ok(status) => {
            let files = env.list_png_files(&dir);
            let ok = status.written_frames > 0 && status.error.is_none();
            let result = if ok {
                StepOutcome::pass(format!(
                    "{}x{} via {} -> `{}`",
                    status.width,
                    status.height,
                    if status.backend.is_empty() {
                        "unknown backend"
                    } else {
                        &status.backend
                    },
                    files.first().unwrap_or(&dir).display()
                ))
            } else {
                StepOutcome::fail(
                    FailureKind::ScreenshotFailed,
                    status
                        .error
                        .clone()
                        .unwrap_or_else(|| "capture finished with 0 written frames".into()),
                )
            };
            let report = ScreenshotReport {
                ok,
                dir,
                files,
                written_frames: status.written_frames,
                width: status.width,
                height: status.height,
                backend: status.backend,
                error: status.error,
            };
            (report, result)
        }
        Err(e) => (
            ScreenshotReport {
                ok: false,
                dir,
                files: Vec::new(),
                written_frames: 0,
                width: 0,
                height: 0,
                backend: String::new(),
                error: Some(e.clone()),
            },
            StepOutcome::fail(FailureKind::ScreenshotFailed, e),
        ),
    };
    st.screenshot = Some(report);
    result
}

/// Stop the game this cycle launched and confirm it is gone.
///
/// The Studio IPC protocol has no quit request, so this is a forced termination of the tracked
/// process tree. "Gone" means two things: none of the tracked PIDs is alive, and the IPC port has
/// gone silent — the second catches a game running in a process the cycle never tracked.
fn step_quit(env: &mut dyn CycleEnv, plan: &CyclePlan, st: &mut CycleState) -> StepOutcome {
    let deadline = env.now_ms() + plan.timeouts.quit_sec * 1000;
    let mut targets = match tracked_live_pids(env, plan, st) {
        Ok(pids) => pids,
        Err(e) => {
            return StepOutcome::fail(
                FailureKind::QuitFailed,
                format!("cannot tell whether the game is still running: {e}"),
            )
        }
    };
    let mut note = String::new();
    if let (Some(name), Some(pid)) = (&plan.process_name, st.launched_pid) {
        if !targets.contains(&pid) && env.pid_alive(pid).unwrap_or(false) {
            if st.game_pids.is_empty() {
                // The game never appeared: stop what was started so it cannot show up later.
                targets.push(pid);
            } else {
                note = format!("; launch command pid {pid} left running (it is not `{name}`)");
            }
        }
    }

    let mut kill_errors = Vec::new();
    for pid in &targets {
        if let Err(e) = env.kill_tree(*pid) {
            kill_errors.push(format!("pid {pid}: {e}"));
        }
    }

    loop {
        let mut alive = match tracked_live_pids(env, plan, st) {
            Ok(pids) => pids,
            Err(e) => {
                return StepOutcome::fail(
                    FailureKind::QuitFailed,
                    format!("cannot confirm the game exited: {e}"),
                )
            }
        };
        for pid in &targets {
            if !alive.contains(pid) && env.pid_alive(*pid).unwrap_or(false) {
                alive.push(*pid);
            }
        }
        if alive.is_empty() {
            break;
        }
        if env.now_ms() >= deadline {
            return StepOutcome::fail(
                FailureKind::QuitFailed,
                format!(
                    "process will not exit: pid {alive:?} still running {}s after forced termination{}. The game is still up and holds Backlot.asi; stop it manually.",
                    plan.timeouts.quit_sec,
                    if kill_errors.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", kill_errors.join("; "))
                    }
                ),
            );
        }
        env.sleep_ms(plan.timeouts.poll_ms);
    }

    loop {
        if env.ipc_status(plan.port).is_err() {
            break;
        }
        if env.now_ms() >= deadline {
            return StepOutcome::fail(
                FailureKind::QuitFailed,
                format!(
                    "every tracked process exited but a Backlot session still answers on 127.0.0.1:{}: the game runs in a process this cycle did not track, so it was not stopped.{}",
                    plan.port,
                    handoff_hint(plan)
                ),
            );
        }
        env.sleep_ms(plan.timeouts.poll_ms);
    }

    if targets.is_empty() {
        StepOutcome::pass(format!(
            "no tracked game process was running; IPC silent{note}"
        ))
    } else {
        StepOutcome::pass(format!(
            "terminated process tree of pid {targets:?}; confirmed exited and IPC silent{note}"
        ))
    }
}

/// Run one full cycle. Never panics on a step failure: the report says what happened.
pub(crate) fn run_cycle(env: &mut dyn CycleEnv, plan: &CyclePlan, index: u32) -> CycleReport {
    let started_unix_ms = env.unix_ms();
    let cycle_start = env.now_ms();
    let cycle_dir = plan.run_dir.join(format!("cycle-{index:03}"));
    let mut st = CycleState {
        screenshot_dir: cycle_dir.join("screenshot"),
        launched_pid: None,
        game_pids: Vec::new(),
        first_tick: None,
        last_status: None,
        log_offset: 0,
        deploy: None,
        smoke: None,
        screenshot: None,
    };

    let mut ran: Vec<StepReport> = Vec::new();
    let mut next = Some(CycleStep::Preflight);
    while let Some(step) = next {
        env.progress(&format!(
            "cycle {index}/{}: {} ...",
            plan.repeat,
            step.label()
        ));
        let step_start = env.now_ms();
        let outcome = match step {
            CycleStep::Preflight => step_preflight(env, plan),
            CycleStep::Build => step_build(env, plan),
            CycleStep::Deploy => step_deploy(env, plan, &mut st),
            CycleStep::Launch => step_launch(env, plan, &mut st),
            CycleStep::WaitProcess => step_wait_process(env, plan, &mut st),
            CycleStep::WaitIpc => step_wait_ipc(env, plan, &mut st),
            CycleStep::WaitGate => step_wait_gate(env, plan, &mut st),
            CycleStep::Smoke => step_smoke(env, plan, &mut st),
            CycleStep::Screenshot => step_screenshot(env, plan, &mut st),
            CycleStep::Quit => step_quit(env, plan, &mut st),
        };
        let passed = outcome.status != StepStatus::Failed;
        let elapsed_ms = env.now_ms().saturating_sub(step_start);
        env.progress(&format!(
            "cycle {index}/{}: {} {} in {:.1}s: {}",
            plan.repeat,
            step.label(),
            outcome.status.tag().trim(),
            elapsed_ms as f64 / 1000.0,
            outcome.detail
        ));
        ran.push(StepReport {
            step,
            status: outcome.status,
            elapsed_ms,
            detail: outcome.detail,
            failure: outcome.failure,
        });
        next = next_step(step, passed);
    }

    let steps: Vec<StepReport> = CycleStep::ALL
        .iter()
        .map(|&step| {
            ran.iter()
                .find(|r| r.step == step)
                .cloned()
                .unwrap_or(StepReport {
                    step,
                    status: StepStatus::NotRun,
                    elapsed_ms: 0,
                    detail: String::new(),
                    failure: None,
                })
        })
        .collect();
    // The first failed step is the cycle's verdict; later failures (say, a quit that also
    // failed) stay visible in `steps`.
    let failure = steps.iter().find_map(|s| {
        s.failure.map(|kind| CycleFailure {
            step: s.step,
            kind,
            message: s.detail.clone(),
        })
    });
    let game_left_running = steps
        .iter()
        .any(|s| s.step == CycleStep::Quit && s.status == StepStatus::Failed);
    let log_tail = if st.launched_pid.is_some() {
        env.read_log_tail(&plan.backlot_log, st.log_offset, plan.log_tail_lines)
    } else {
        None
    };
    let screenshots = st
        .screenshot
        .as_ref()
        .map(|s| s.files.clone())
        .unwrap_or_default();

    CycleReport {
        schema: REPORT_SCHEMA,
        cycle: index,
        of: plan.repeat,
        ok: failure.is_none(),
        started_unix_ms,
        elapsed_ms: env.now_ms().saturating_sub(cycle_start),
        failure,
        game_left_running,
        steps,
        checks: CycleChecks {
            smoke: st.smoke,
            screenshot: st.screenshot,
        },
        session: st.last_status,
        game: GameReport {
            tracking: if plan.process_name.is_some() {
                "process_name"
            } else {
                "launched_pid"
            },
            process_name: plan.process_name.clone(),
            launched_pid: st.launched_pid,
            pids: st.game_pids,
        },
        deploy: st.deploy,
        paths: CyclePaths {
            report: cycle_dir.join("report.json"),
            screenshot_dir: st.screenshot_dir,
            cycle_dir,
            screenshots,
            backlot_log: plan.backlot_log.clone(),
            loader_log: plan.loader_log.clone(),
            artifact: plan.artifact.clone(),
            deployed_asi: plan.asi_dest.clone(),
        },
        log_tail,
    }
}

fn report_write_error(path: &Path, error: &str) -> Diagnostic {
    Diagnostic {
        code: "E0985".into(),
        severity: Severity::Error,
        path: Some(path.display().to_string()),
        field: None,
        message: format!("failed to write cycle report: {error}"),
        hint: None,
    }
}

/// Run `plan.repeat` cycles (or none for a dry run), writing `report.json` per cycle and a
/// `summary.json` for the run.
pub(crate) fn run_cycles(env: &mut dyn CycleEnv, plan: &CyclePlan) -> RunOutcome {
    let mut out = RunOutcome {
        command: "live cycle",
        ok: true,
        dry_run: plan.dry_run,
        diagnostics: Vec::new(),
        plan: Some(plan.clone()),
        cycles_requested: plan.repeat,
        cycles_passed: 0,
        cycles: Vec::new(),
        aborted: None,
        summary_path: None,
    };
    if plan.dry_run {
        return out;
    }

    for index in 1..=plan.repeat {
        let report = run_cycle(env, plan, index);
        if report
            .failure
            .as_ref()
            .is_some_and(|f| f.kind == FailureKind::UnsupportedGameBuild)
        {
            // Preserve the console/JSON verdict without touching the deployment or report tree.
            out.ok = false;
            out.cycles.push(report);
            return out;
        }
        let json = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into());
        if let Err(e) = env.write_report(&report.paths.report, &json) {
            out.diagnostics
                .push(report_write_error(&report.paths.report, &e));
        }
        let failed = !report.ok;
        let game_left_running = report.game_left_running;
        out.cycles.push(report);
        if !failed {
            out.cycles_passed += 1;
            continue;
        }
        if game_left_running {
            // Not negotiable, even with --keep-going: the module is still pinned.
            if index < plan.repeat {
                out.aborted = Some(format!(
                    "cycle {index}: the game could not be confirmed stopped, so no further cycle can deploy or launch"
                ));
            }
            break;
        }
        if !plan.keep_going {
            if index < plan.repeat {
                out.aborted = Some(format!(
                    "cycle {index} failed; stopping (pass --keep-going to run the remaining cycles)"
                ));
            }
            break;
        }
    }

    out.ok = out.diagnostics.is_empty() && out.cycles_passed == plan.repeat;
    let summary_path = plan.run_dir.join("summary.json");
    out.summary_path = Some(summary_path.clone());
    let json = serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".into());
    if let Err(e) = env.write_report(&summary_path, &json) {
        out.diagnostics.push(report_write_error(&summary_path, &e));
        out.ok = false;
        out.summary_path = None;
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Real environment
// ---------------------------------------------------------------------------------------------

/// Extract the PID column from `tasklist /FO CSV /NH` output. Lines that are not CSV rows (the
/// localized "no tasks" notice) are ignored.
pub(crate) fn parse_tasklist_csv_pids(stdout: &str) -> Vec<u32> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut cols = line.trim().split("\",\"");
            let _image = cols.next()?;
            cols.next()?.trim_matches('"').trim().parse::<u32>().ok()
        })
        .collect()
}

/// The production [`CycleEnv`]: `cargo`, `tasklist` / `taskkill`, the filesystem and Studio IPC.
#[derive(Debug)]
struct RealEnv {
    // Pin the validated executable through deployment and launch.
    build_lease: Option<backlot_bridge::game_build::ApprovedBuild>,
    epoch: Instant,
    children: Vec<Child>,
}

impl RealEnv {
    fn new() -> Self {
        Self {
            build_lease: None,
            epoch: Instant::now(),
            children: Vec::new(),
        }
    }

    fn tasklist(filter: &str) -> Result<Vec<u32>, String> {
        let output = Command::new("tasklist")
            .args(["/FI", filter, "/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("failed to run `tasklist` (process tracking needs Windows): {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "`tasklist /FI \"{filter}\"` exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(parse_tasklist_csv_pids(&String::from_utf8_lossy(
            &output.stdout,
        )))
    }
}

impl CycleEnv for RealEnv {
    fn approved_game(&mut self, plan: &CyclePlan) -> bool {
        use backlot_bridge::game_build;
        let launch = Path::new(&plan.launch.program);
        let direct = launch
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(game_build::IMAGE));
        if !plan
            .process_name
            .as_deref()
            .map_or(direct, |n| n.eq_ignore_ascii_case(game_build::IMAGE))
        {
            return false;
        }
        let expected = plan.game_root.join(game_build::IMAGE);
        // External launchers require an explicit tracked image. Direct launches
        // must resolve to the same installation that will receive the deployment.
        if direct {
            let actual = plan
                .launch
                .cwd
                .as_deref()
                .unwrap_or(Path::new("."))
                .join(launch);
            let (Ok(actual), Ok(expected)) = (actual.canonicalize(), expected.canonicalize())
            else {
                return false;
            };
            if actual != expected {
                return false;
            }
        }
        self.build_lease = game_build::check(game_build::PROFILE, &expected).ok();
        self.build_lease.is_some()
    }

    fn now_ms(&mut self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    fn unix_ms(&mut self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    fn sleep_ms(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    fn build(&mut self, repo_root: &Path, command: &[String]) -> Result<(), String> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| "empty build command".to_string())?;
        // Cargo reports progress on stderr; stdout stays clean for `--format json`.
        let status = Command::new(program)
            .args(args)
            .current_dir(repo_root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .status()
            .map_err(|e| format!("failed to run `{}`: {e}", command.join(" ")))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("`{}` exited with {status}", command.join(" ")))
        }
    }

    fn deploy(
        &mut self,
        game_root: &Path,
        artifact: &Path,
        dest: &Path,
    ) -> Result<DeployOutcome, String> {
        check_deploy_target(game_root, dest)?;
        let bytes = fs::read(artifact)
            .map_err(|e| format!("cannot read built module `{}`: {e}", artifact.display()))?;
        if bytes.is_empty() {
            return Err(format!("built module `{}` is empty", artifact.display()));
        }
        let existed = dest.is_file();
        if existed && fs::read(dest).is_ok_and(|current| current == bytes) {
            return Ok(DeployOutcome {
                bytes: bytes.len() as u64,
                unchanged: true,
                backup: None,
            });
        }
        // Temp file + rename, with the previous module rotated into `<name>.bak` first.
        write_file_atomic_with_backup(dest, &bytes).map_err(|e| {
            format!(
                "cannot replace `{}`: {e} (is the game still running and holding the module?)",
                dest.display()
            )
        })?;
        Ok(DeployOutcome {
            bytes: bytes.len() as u64,
            unchanged: false,
            backup: existed.then(|| backup_path_for(dest)),
        })
    }

    fn deploy_core(
        &mut self,
        game_root: &Path,
        artifact: &Path,
        dest: &Path,
    ) -> Result<DeployOutcome, String> {
        self.deploy(game_root, artifact, dest)
    }

    fn spawn(&mut self, launch: &LaunchSpec) -> Result<u32, String> {
        let mut command = Command::new(&launch.program);
        command
            .args(&launch.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(cwd) = &launch.cwd {
            command.current_dir(cwd);
        }
        let child = command
            .spawn()
            .map_err(|e| format!("failed to start launch command `{}`: {e}", launch.program))?;
        let pid = child.id();
        // Keeping the handle lets `pid_alive` ask the OS about exactly this process.
        self.children.push(child);
        Ok(pid)
    }

    fn pids_by_image(&mut self, image: &str) -> Result<Vec<u32>, String> {
        Self::tasklist(&format!("IMAGENAME eq {image}"))
    }

    fn pid_alive(&mut self, pid: u32) -> Result<bool, String> {
        if let Some(child) = self.children.iter_mut().find(|c| c.id() == pid) {
            return child
                .try_wait()
                .map(|status| status.is_none())
                .map_err(|e| format!("cannot query launched pid {pid}: {e}"));
        }
        Ok(!Self::tasklist(&format!("PID eq {pid}"))?.is_empty())
    }

    fn kill_tree(&mut self, pid: u32) -> Result<(), String> {
        let output = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("failed to run `taskkill`: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "`taskkill /PID {pid} /T /F` exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }

    fn ipc_status(&mut self, port: u16) -> Result<LiveSessionStatus, String> {
        match send_ipc_request(port, &StudioIpcRequest::GetStatus, IPC_REQUEST_TIMEOUT) {
            Ok(StudioIpcResponse::Status(status)) => Ok(status),
            Ok(StudioIpcResponse::Error { message }) => Err(format!("IPC error: {message}")),
            Ok(other) => Err(format!("unexpected IPC response: {other:?}")),
            Err(e) => Err(e),
        }
    }

    fn smoke(&mut self, port: u16, opts: &SmokeOptions) -> SmokeOutcome {
        run_live_smoke(port, opts, IPC_REQUEST_TIMEOUT)
    }

    fn screenshot(
        &mut self,
        port: u16,
        out_dir: &Path,
        timeout_sec: u32,
    ) -> Result<LiveFrameCaptureStatus, String> {
        fs::create_dir_all(out_dir)
            .map_err(|e| format!("cannot create `{}`: {e}", out_dir.display()))?;
        let out_dir_raw = out_dir.to_string_lossy();
        execute_frame_capture(&screenshot_request(
            port,
            &out_dir_raw,
            DEFAULT_SCREENSHOT_MAX_WIDTH,
            timeout_sec,
            false,
            IPC_REQUEST_TIMEOUT,
        ))
    }

    fn list_png_files(&mut self, dir: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
    }

    fn log_len(&mut self, path: &Path) -> u64 {
        fs::metadata(path).map_or(0, |m| m.len())
    }

    fn read_log_tail(
        &mut self,
        path: &Path,
        from_offset: u64,
        max_lines: usize,
    ) -> Option<Vec<String>> {
        let bytes = fs::read(path).ok()?;
        let start = usize::try_from(from_offset)
            .ok()
            .filter(|&offset| offset <= bytes.len())
            .unwrap_or(0);
        let text = String::from_utf8_lossy(&bytes[start..]);
        let lines: Vec<&str> = text.lines().collect();
        let skip = lines.len().saturating_sub(max_lines);
        Some(lines[skip..].iter().map(ToString::to_string).collect())
    }

    fn write_report(&mut self, path: &Path, json: &str) -> Result<(), String> {
        write_file_atomic(path, json.as_bytes()).map_err(|e| e.to_string())
    }

    fn progress(&mut self, line: &str) {
        eprintln!("[live cycle] {line}");
    }
}

// ---------------------------------------------------------------------------------------------
// Rendering and entry point
// ---------------------------------------------------------------------------------------------

fn quote_arg(arg: &str) -> String {
    if arg.is_empty() || arg.contains(char::is_whitespace) {
        format!("\"{arg}\"")
    } else {
        arg.to_string()
    }
}

fn render_plan_human(plan: &CyclePlan, out: &mut String) {
    let t = &plan.timeouts;
    let mut argv = vec![quote_arg(&plan.launch.program)];
    argv.extend(plan.launch.args.iter().map(|a| quote_arg(a)));
    let tracked = match &plan.process_name {
        Some(name) => format!("`{name}` process tree"),
        None => "launched process tree".to_string(),
    };

    // (step label, what will happen); an empty label continues the previous row.
    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(config) = &plan.config_path {
        rows.push(("config", config.display().to_string()));
    }
    rows.push((
        "cycles",
        format!(
            "{} ({})",
            plan.repeat,
            if plan.keep_going {
                "keep going after a failed cycle"
            } else {
                "stop at the first failed cycle"
            }
        ),
    ));
    rows.push((
        "preflight",
        format!(
            "no tracked game process running; 127.0.0.1:{} silent",
            plan.port
        ),
    ));
    rows.push((
        "build",
        if plan.build {
            format!(
                "{}  (in {})",
                plan.build_command.join(" "),
                plan.repo_root.display()
            )
        } else {
            "skipped (--no-build)".to_string()
        },
    ));
    rows.push((
        "deploy",
        format!("{} -> {}", plan.artifact.display(), plan.asi_dest.display()),
    ));
    rows.push((
        "",
        format!(
            "atomic replace; previous module kept as {}",
            plan.asi_backup.display()
        ),
    ));
    rows.push(("launch", argv.join(" ")));
    if let Some(cwd) = &plan.launch.cwd {
        rows.push(("", format!("cwd {}", cwd.display())));
    }
    rows.push((
        "wait_process",
        match &plan.process_name {
            Some(name) => format!("`{name}` appears, within {}s", t.process_sec),
            None => "launched process stays alive (no --process-name)".to_string(),
        },
    ));
    rows.push((
        "wait_ipc",
        format!(
            "Studio IPC on 127.0.0.1:{} answers, within {}s",
            plan.port, t.ipc_sec
        ),
    ));
    rows.push((
        "wait_gate",
        format!(
            "single_player_safe becomes true, within {}s{}",
            t.gate_sec,
            if t.settle_sec > 0 {
                format!("; then settle {}s", t.settle_sec)
            } else {
                String::new()
            }
        ),
    ));
    rows.push((
        "smoke",
        format!(
            "live smoke (dict `{}`, clip `{}`, budget {}s)",
            plan.smoke.dict, plan.smoke.clip, plan.smoke.timeout_sec
        ),
    ));
    rows.push((
        "screenshot",
        format!("live screenshot (timeout {}s)", plan.screenshot_timeout_sec),
    ));
    rows.push((
        "quit",
        format!(
            "terminate {tracked}, confirm exit within {}s",
            t.quit_sec
        ),
    ));
    rows.push((
        "report",
        plan.run_dir
            .join("cycle-NNN")
            .join("report.json")
            .display()
            .to_string(),
    ));
    rows.push(("log tail", plan.backlot_log.display().to_string()));

    for (label, text) in rows {
        out.push_str(&format!("  {label:<13} {text}\n"));
    }
    for warning in &plan.warnings {
        out.push_str(&format!("  warning: {warning}\n"));
    }
}

fn render_human(outcome: &RunOutcome) -> String {
    let mut out = String::new();
    for d in &outcome.diagnostics {
        out.push_str(&format!("error [{}] {}\n", d.code, d.message));
        if let Some(hint) = &d.hint {
            out.push_str(&format!("      hint: {hint}\n"));
        }
    }
    let Some(plan) = &outcome.plan else {
        out.push_str("Backlot Live Cycle — REJECTED (nothing was built, copied, launched or contacted)\n");
        return out;
    };
    if outcome.dry_run {
        out.push_str(
            "Backlot Live Cycle — DRY RUN (inputs valid; nothing was built, copied, launched or contacted)\n",
        );
        render_plan_human(plan, &mut out);
        return out;
    }
    out.push_str(&format!(
        "Backlot Live Cycle — {} ({}/{} cycles passed)\n",
        if outcome.ok { "PASS" } else { "FAIL" },
        outcome.cycles_passed,
        outcome.cycles_requested
    ));
    for warning in &plan.warnings {
        out.push_str(&format!("  warning: {warning}\n"));
    }
    for cycle in &outcome.cycles {
        out.push_str(&format!(
            "  cycle {}/{}: {} in {:.1}s\n",
            cycle.cycle,
            cycle.of,
            if cycle.ok { "PASS" } else { "FAIL" },
            cycle.elapsed_ms as f64 / 1000.0
        ));
        for step in &cycle.steps {
            out.push_str(&format!(
                "    [{}] {:<12} {:>7}ms  {}\n",
                step.status.tag(),
                step.step.label(),
                step.elapsed_ms,
                step.detail
            ));
        }
        if let Some(smoke) = &cycle.checks.smoke {
            for check in &smoke.checks {
                out.push_str(&format!(
                    "           smoke {} {:<26} {}\n",
                    if check.passed { "PASS" } else { "FAIL" },
                    check.name,
                    check.detail
                ));
            }
        }
        if !cycle.ok {
            if let Some(tail) = &cycle.log_tail {
                out.push_str(&format!(
                    "    last {} line(s) written this cycle to {}:\n",
                    tail.len(),
                    cycle.paths.backlot_log.display()
                ));
                for log_line in tail {
                    out.push_str(&format!("      {log_line}\n"));
                }
            }
        }
        if cycle
            .failure
            .as_ref()
            .is_none_or(|f| f.kind != FailureKind::UnsupportedGameBuild)
        {
            out.push_str(&format!("    report: {}\n", cycle.paths.report.display()));
        }
    }
    if let Some(reason) = &outcome.aborted {
        out.push_str(&format!("  aborted: {reason}\n"));
    }
    if let Some(summary) = &outcome.summary_path {
        out.push_str(&format!("  summary: {}\n", summary.display()));
    }
    out
}

fn emit(outcome: &RunOutcome, format: OutputFormat) -> ExitCode {
    match format {
        OutputFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(outcome).unwrap_or_else(|_| "{}".into())
        ),
        OutputFormat::Human => print!("{}", render_human(outcome)),
    }
    if outcome.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Entry point for `backlot-cli live cycle`.
pub fn cmd_live_cycle(args: &[String], format: OutputFormat) -> ExitCode {
    let usage_error = |message: String| Diagnostic {
        code: "E0980".into(),
        severity: Severity::Error,
        path: None,
        field: None,
        message,
        hint: Some("Run `backlot-cli live cycle --help` for the flag list.".into()),
    };
    let parsed = match parse_cycle_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            return emit(&RunOutcome::rejected(false, vec![usage_error(message)]), format)
        }
    };
    if parsed.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(e) => {
            let diag = usage_error(format!("cannot resolve the current directory: {e}"));
            return emit(&RunOutcome::rejected(parsed.dry_run, vec![diag]), format);
        }
    };
    let config = match load_config(&parsed, &cwd) {
        Ok(config) => config,
        Err(message) => {
            let diag = Diagnostic {
                code: "E0981".into(),
                severity: Severity::Error,
                path: None,
                field: Some("config".into()),
                message,
                hint: None,
            };
            return emit(&RunOutcome::rejected(parsed.dry_run, vec![diag]), format);
        }
    };
    let ctx = PlanContext {
        cwd,
        cargo_target_dir: std::env::var_os("CARGO_TARGET_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        run_id: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
            .to_string(),
    };
    let plan = match build_plan(&parsed, config.as_ref(), &ctx) {
        Ok(plan) => plan,
        Err(diagnostics) => {
            return emit(&RunOutcome::rejected(parsed.dry_run, diagnostics), format)
        }
    };
    let mut env = RealEnv::new();
    emit(&run_cycles(&mut env, &plan), format)
}

#[cfg(test)]
mod tests;
