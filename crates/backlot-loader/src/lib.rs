//! Standalone proxy DLL loader (`version.dll` / `dinput8.dll`) for Day-1 `.asi`
//! loading (`Backlot.asi`, `BacklotMenu.asi`, or third-party `.asi` modules) with
//! a fail-closed single-player / anti-cheat gate.

#[cfg(target_os = "windows")]
pub mod win32_proxy;

// Share the leaf implementation without linking bridge/runtime code into the proxy.
#[path = "../../backlot-bridge/src/game_build.rs"]
pub mod game_build;

use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_LOADER_CONFIG_BYTES: usize = 256 * 1024;
pub const DEFAULT_LOADER_MAX_LOG_BYTES: u64 = 1024 * 1024;
pub const DEFAULT_LOADER_MAX_LOG_FILES: usize = 3;

static LOADER_LOG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Error)]
pub enum LoaderError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("loader config parse error: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("loader config exceeds max size ({MAX_LOADER_CONFIG_BYTES} bytes)")]
    ConfigTooLarge,
    #[error("unsafe directory path in loader config: `{0}`")]
    UnsafePath(String),
}

/// Configuration loaded from `BacklotLoader.toml` (or defaults when absent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoaderConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_asi_dirs")]
    pub asi_dirs: Vec<String>,
    #[serde(default)]
    pub allow_list: Vec<String>,
    #[serde(default)]
    pub deny_list: Vec<String>,
    #[serde(default = "default_true")]
    pub require_single_player_gate: bool,
    #[serde(default = "default_gate_settle_delay_ms")]
    pub gate_settle_delay_ms: u64,
    #[serde(default)]
    pub log_file: Option<String>,
    #[serde(default)]
    pub safe_mode: bool,
}

const fn default_gate_settle_delay_ms() -> u64 {
    2500
}

fn default_true() -> bool {
    true
}

fn default_asi_dirs() -> Vec<String> {
    vec![".".into(), "Backlot".into(), "scripts".into()]
}

impl Default for LoaderConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            asi_dirs: default_asi_dirs(),
            allow_list: Vec::new(),
            deny_list: Vec::new(),
            require_single_player_gate: true,
            gate_settle_delay_ms: default_gate_settle_delay_ms(),
            log_file: Some("BacklotLoader.log".into()),
            safe_mode: false,
        }
    }
}

/// Load `LoaderConfig` from `path`, returning `LoaderConfig::default()` if the file does not exist.
pub fn load_loader_config(path: &Path) -> Result<LoaderConfig, LoaderError> {
    if !path.exists() {
        return Ok(LoaderConfig::default());
    }
    let meta = fs::metadata(path)?;
    if meta.len() as usize > MAX_LOADER_CONFIG_BYTES {
        return Err(LoaderError::ConfigTooLarge);
    }
    let raw = fs::read_to_string(path)?;
    Ok(toml::from_str(&raw)?)
}

/// Fail-closed verdict from inspecting loaded anti-cheat modules and process command-line flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SinglePlayerGateVerdict {
    pub allowed: bool,
    pub reason: Option<String>,
}

/// Known anti-cheat / online client DLL filenames probed dynamically via `GetModuleHandleA`.
pub const FORBIDDEN_ANTICHEAT_PROBE_DLLS: &[&str] = &[
    "BEClient_x64.dll",
    "BEClient2_x64.dll",
    "BEService_x64.dll",
    "EasyAntiCheat_x64.dll",
    "EasyAntiCheat_EOS_x64.dll",
    "EasyAntiCheat_EOS.dll",
    "EasyAntiCheat.dll",
    "EasyAntiCheat_WOW64.dll",
    "RockstarAntiCheat.dll",
];

const FORBIDDEN_ANTICHEAT_MODULES: &[&str] = &[
    "beclient",
    "beservice",
    "battleye",
    "easyanticheat",
    "eac_launcher",
    "rockstaranticheat",
    "vgk",
];

const FORBIDDEN_ONLINE_FLAGS: &[&str] = &[
    "-online",
    "--online",
    "-multiplayer",
    "--multiplayer",
    "-gtaonline",
    "-rdronline",
    "-sconlineonly",
];

/// Evaluate whether the current process is safe for single-player `.asi` loading.
pub fn evaluate_single_player_gate(
    loaded_modules: &[&str],
    cmdline_args: &[&str],
) -> SinglePlayerGateVerdict {
    for module in loaded_modules {
        let lower = module.to_ascii_lowercase();
        if let Some(hit) = FORBIDDEN_ANTICHEAT_MODULES
            .iter()
            .find(|&&m| lower.contains(m))
        {
            return SinglePlayerGateVerdict {
                allowed: false,
                reason: Some(format!("blocked: anti-cheat module `{hit}` detected")),
            };
        }
    }

    for arg in cmdline_args {
        let lower = arg.to_ascii_lowercase();
        if FORBIDDEN_ONLINE_FLAGS.iter().any(|&f| lower == f) {
            return SinglePlayerGateVerdict {
                allowed: false,
                reason: Some(format!("blocked: online flag `{arg}` detected")),
            };
        }
    }

    SinglePlayerGateVerdict {
        allowed: true,
        reason: None,
    }
}

fn validate_rel_dir(dir: &str) -> Result<&Path, LoaderError> {
    let p = Path::new(dir);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(LoaderError::UnsafePath(dir.to_string()));
    }
    Ok(p)
}

#[derive(Debug, Default, Deserialize)]
struct SafeModeSentinelToml {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    forced_enabled: bool,
    #[serde(default)]
    auto_triggered: bool,
}

/// Returns `true` if a Safe Mode sentinel (`Backlot/BacklotSafeMode.toml`, `BacklotSafeMode.toml`,
/// or portable `Backlot/user/safe_mode.toml`) requests Safe Mode on this boot.
pub fn is_safe_mode_sentinel_active(game_root: &Path) -> bool {
    let candidates = [
        game_root.join("Backlot").join("BacklotSafeMode.toml"),
        game_root.join("BacklotSafeMode.toml"),
        game_root.join("Backlot").join("user").join("safe_mode.toml"),
    ];
    for path in candidates {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(parsed) = toml::from_str::<SafeModeSentinelToml>(&raw) {
            if parsed.enabled || parsed.forced_enabled || parsed.auto_triggered {
                return true;
            }
        }
    }
    false
}

/// Deterministically discover `.asi` modules under `root` across `config.asi_dirs`,
/// rejecting parent-directory traversal and applying allow/deny filters.
/// In Safe Mode (`config.safe_mode` or active `BacklotSafeMode.toml`), only core
/// `backlot*.asi` modules are loaded.
pub fn discover_asi_modules(
    root: &Path,
    config: &LoaderConfig,
) -> Result<Vec<PathBuf>, LoaderError> {
    if !config.enabled {
        return Ok(Vec::new());
    }

    let safe_mode = config.safe_mode || is_safe_mode_sentinel_active(root);

    let allow_lower: Vec<String> = config
        .allow_list
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let deny_lower: Vec<String> = config
        .deny_list
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let mut found = Vec::new();
    for dir_str in &config.asi_dirs {
        let rel = validate_rel_dir(dir_str)?;
        let dir = root.join(rel);
        if !dir.is_dir() {
            continue;
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file() {
                continue;
            }
            let is_asi = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("asi"));
            if !is_asi {
                continue;
            }
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if safe_mode && !file_name.starts_with("backlot") {
                continue;
            }
            if deny_lower.iter().any(|d| d == &file_name) {
                continue;
            }
            if !allow_lower.is_empty() && !allow_lower.iter().any(|a| a == &file_name) {
                continue;
            }
            entries.push(path);
        }
        entries.sort();
        found.extend(entries);
    }

    Ok(found)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderReport {
    pub gate_passed: bool,
    pub loaded: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub errors: Vec<String>,
}

/// Resolve `config.log_file` safely inside `root`, rejecting traversal or absolute paths.
pub fn resolve_log_path(root: &Path, config: &LoaderConfig) -> Option<PathBuf> {
    let raw = config.log_file.as_deref()?.trim();
    if raw.is_empty() {
        return None;
    }
    let rel = validate_rel_dir(raw).ok()?;
    Some(root.join(rel))
}

fn rotated_loader_log_path(base: &Path, gen: usize) -> PathBuf {
    let name = base
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("BacklotLoader.log");
    base.with_file_name(format!("{name}.{gen}"))
}

/// Append a timestamped line to `log_path`, rotating up to `max_files` generations when size
/// exceeds `max_bytes` (with a 256-byte safety floor).
pub fn append_loader_log_rotating(
    log_path: &Path,
    level: &str,
    message: &str,
    max_bytes: u64,
    max_files: usize,
) -> std::io::Result<()> {
    use std::io::Write;
    let _guard = LOADER_LOG_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(parent) = log_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let cap = max_bytes.max(256);
    if max_files > 0 {
        if let Ok(meta) = fs::metadata(log_path) {
            if meta.len() >= cap {
                let oldest = rotated_loader_log_path(log_path, max_files);
                let _ = fs::remove_file(&oldest);
                for gen in (1..max_files).rev() {
                    let src = rotated_loader_log_path(log_path, gen);
                    let dst = rotated_loader_log_path(log_path, gen + 1);
                    if src.exists() {
                        let _ = fs::rename(&src, &dst);
                    }
                }
                let first = rotated_loader_log_path(log_path, 1);
                let _ = fs::rename(log_path, &first);
            }
        }
    }
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    writeln!(file, "[{ts_ms}] [{level}] {message}")?;
    Ok(())
}

/// Append a single timestamped line to `BacklotLoader.log` (best-effort, rotating up to 3x 1 MiB, never panics).
pub fn append_loader_log(log_path: Option<&Path>, level: &str, message: &str) {
    let Some(path) = log_path else {
        return;
    };
    let _ = append_loader_log_rotating(
        path,
        level,
        message,
        DEFAULT_LOADER_MAX_LOG_BYTES,
        DEFAULT_LOADER_MAX_LOG_FILES,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rdr2_host_can_load_asi_modules() {
        for name in [
            "",
            "RDR2",
            "RDR2.exe.old",
            "renamed.exe",
            "GTA6.exe",
            "GTA5.exe",
            "games/rDr2.Exe",
        ] {
            assert!(game_build::check(game_build::PROFILE, Path::new(name)).is_err());
        }
    }

    #[test]
    fn a_real_rdr2_image_loads_asi_modules_only_once_approved() {
        use sha2::{Digest, Sha256};
        let root = std::env::temp_dir().join(format!("backlot-loader-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("RDR2.exe");
        let bytes = game_build::game_build_fixture::image();
        std::fs::write(&exe, bytes).unwrap();
        assert!(game_build::check(game_build::PROFILE, &exe).is_err());
        let digest: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        std::fs::write(
            root.join("approved-builds.txt"),
            format!("{} {digest}\n", game_build::PROFILE),
        )
        .unwrap();
        let lease = game_build::check(game_build::PROFILE, &exe).unwrap();
        assert_eq!(lease.path(), exe.as_path());
        drop(lease);
        let renamed = root.join("renamed.exe");
        std::fs::copy(&exe, &renamed).unwrap();
        assert!(game_build::check(game_build::PROFILE, &renamed).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn single_player_gate_blocks_anticheat_and_online_flags() {
        let ok = evaluate_single_player_gate(
            &["kernel32.dll", "Backlot.asi"],
            &["GTA6.exe", "-singleplayer"],
        );
        assert!(ok.allowed);

        let ac = evaluate_single_player_gate(&["BEClient_x64.dll"], &["GTA6.exe"]);
        assert!(!ac.allowed);
        assert!(ac.reason.unwrap().contains("beclient"));

        let online = evaluate_single_player_gate(&["kernel32.dll"], &["GTA6.exe", "-online"]);
        assert!(!online.allowed);
        assert!(online.reason.unwrap().contains("-online"));

        for dll in FORBIDDEN_ANTICHEAT_PROBE_DLLS {
            let verdict = evaluate_single_player_gate(&[dll], &["RDR2.exe"]);
            assert!(!verdict.allowed, "expected `{dll}` to fail gate");
        }
        for flag in ["-gtaonline", "-rdronline", "-sconlineonly"] {
            let verdict = evaluate_single_player_gate(&["kernel32.dll"], &["RDR2.exe", flag]);
            assert!(!verdict.allowed, "expected `{flag}` to fail gate");
        }
        assert_eq!(LoaderConfig::default().gate_settle_delay_ms, 2500);
    }

    #[test]
    fn discover_asi_modules_filters_sorts_and_rejects_traversal() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_loader_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Backlot")).unwrap();
        fs::write(dir.join("BacklotMenu.asi"), b"a").unwrap();
        fs::write(dir.join("Backlot/Backlot.asi"), b"b").unwrap();
        fs::write(dir.join("Backlot/Blocked.asi"), b"c").unwrap();
        fs::write(dir.join("Backlot/readme.txt"), b"d").unwrap();

        let cfg = LoaderConfig {
            deny_list: vec!["blocked.asi".into()],
            ..LoaderConfig::default()
        };
        let modules = discover_asi_modules(&dir, &cfg).unwrap();
        assert_eq!(modules.len(), 2);
        assert!(modules[0].ends_with("BacklotMenu.asi"));
        assert!(modules[1].ends_with("Backlot.asi"));

        let bad_cfg = LoaderConfig {
            asi_dirs: vec!["../outside".into()],
            ..LoaderConfig::default()
        };
        assert!(matches!(
            discover_asi_modules(&dir, &bad_cfg),
            Err(LoaderError::UnsafePath(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_config_roundtrips_toml_and_defaults_when_missing() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_loader_cfg_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let missing = load_loader_config(&dir.join("missing.toml")).unwrap();
        assert_eq!(missing, LoaderConfig::default());

        let cfg_path = dir.join("BacklotLoader.toml");
        fs::write(
            &cfg_path,
            r#"
enabled = true
asi_dirs = ["Backlot"]
allow_list = ["Backlot.asi", "BacklotMenu.asi"]
require_single_player_gate = true
"#,
        )
        .unwrap();
        let parsed = load_loader_config(&cfg_path).unwrap();
        assert_eq!(parsed.asi_dirs, vec!["Backlot"]);
        assert_eq!(parsed.allow_list.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_log_resolves_safely_and_appends_lines() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_loader_log_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let cfg = LoaderConfig::default();
        let log_path = resolve_log_path(&dir, &cfg).expect("default log path");
        assert_eq!(log_path, dir.join("BacklotLoader.log"));

        append_loader_log(Some(&log_path), "INFO", "loader initialized");
        append_loader_log(Some(&log_path), "ERROR", "sample error");
        let text = fs::read_to_string(&log_path).unwrap();
        assert!(text.contains("[INFO] loader initialized"));
        assert!(text.contains("[ERROR] sample error"));

        let bad_cfg = LoaderConfig {
            log_file: Some("../escape.log".into()),
            ..LoaderConfig::default()
        };
        assert!(resolve_log_path(&dir, &bad_cfg).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_log_rotates_across_multiple_generations() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_loader_rotate_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("BacklotLoader.log");

        for i in 0..25 {
            append_loader_log_rotating(
                &log_path,
                "INFO",
                &format!("rotation entry #{i} padding_payload_for_256_byte_threshold_{i:04}"),
                256,
                3,
            )
            .unwrap();
        }
        assert!(log_path.is_file());
        assert!(dir.join("BacklotLoader.log.1").is_file());
        assert!(dir.join("BacklotLoader.log.2").is_file());
        assert!(dir.join("BacklotLoader.log.3").is_file());
        assert!(!dir.join("BacklotLoader.log.4").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn safe_mode_sentinel_and_config_filter_non_backlot_asi_modules() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_loader_safemode_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Backlot")).unwrap();
        fs::write(dir.join("Backlot/Backlot.asi"), b"a").unwrap();
        fs::write(dir.join("BacklotMenu.asi"), b"b").unwrap();
        fs::write(dir.join("ThirdPartyCombat.asi"), b"c").unwrap();

        let cfg = LoaderConfig::default();
        assert_eq!(discover_asi_modules(&dir, &cfg).unwrap().len(), 3);

        // Sentinel file filters down to backlot*.asi only
        fs::write(dir.join("Backlot/BacklotSafeMode.toml"), "enabled = true\n").unwrap();
        assert!(is_safe_mode_sentinel_active(&dir));
        let filtered = discover_asi_modules(&dir, &cfg).unwrap();
        assert_eq!(filtered.len(), 2);
        assert!(filtered
            .iter()
            .all(|p| p.file_name().unwrap().to_string_lossy().to_ascii_lowercase().starts_with("backlot")));

        // Removing sentinel and using cfg.safe_mode = true does the same
        fs::remove_file(dir.join("Backlot/BacklotSafeMode.toml")).unwrap();
        assert!(!is_safe_mode_sentinel_active(&dir));
        let cfg_safe = LoaderConfig {
            safe_mode: true,
            ..LoaderConfig::default()
        };
        assert_eq!(discover_asi_modules(&dir, &cfg_safe).unwrap().len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
