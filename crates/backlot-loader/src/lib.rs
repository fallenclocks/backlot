//! Standalone proxy DLL loader (`version.dll` / `dinput8.dll`) for Day-1 `.asi`
//! loading (`Backlot.asi`, `BacklotMenu.asi`, or third-party `.asi` modules) with
//! a fail-closed single-player / anti-cheat gate.

#[cfg(target_os = "windows")]
pub mod win32_proxy;

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_LOADER_CONFIG_BYTES: usize = 256 * 1024;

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
    /// Optional case-insensitive executable allow-list (e.g. `["RDR2.exe", "GTA6.exe"]`).
    /// When non-empty, `.asi` modules only load in matching host executables.
    #[serde(default)]
    pub process_allow_list: Vec<String>,
    /// Optional additional executable deny-list merged with built-in launcher/helper exclusions.
    #[serde(default)]
    pub process_deny_list: Vec<String>,
    #[serde(default = "default_true")]
    pub require_single_player_gate: bool,
    #[serde(default)]
    pub log_file: Option<String>,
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
            process_allow_list: Vec::new(),
            process_deny_list: Vec::new(),
            require_single_player_gate: true,
            log_file: Some("BacklotLoader.log".into()),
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

const FORBIDDEN_ANTICHEAT_MODULES: &[&str] = &[
    "beclient",
    "beservice",
    "battleye",
    "easyanticheat",
    "eac_launcher",
    "vgk",
];

const FORBIDDEN_ONLINE_FLAGS: &[&str] = &["-online", "--online", "-multiplayer", "--multiplayer"];

/// Built-in launcher, bootstrapper, and crash-handler executables that sit alongside game
/// binaries and may load `version.dll` / `dinput8.dll` via Windows DLL search order, but must
/// never load `.asi` mods or claim Studio IPC ports.
pub const DEFAULT_EXCLUDED_PROCESSES: &[&str] = &[
    "playrdr2.exe",
    "playgtav.exe",
    "playgta6.exe",
    "gtavlauncher.exe",
    "gta6launcher.exe",
    "launcher.exe",
    "launcherpatcher.exe",
    "socialclubhelper.exe",
    "rockstarservice.exe",
    "rockstarerrorhandler.exe",
    "crashhandler.exe",
    "crashhandler64.exe",
];

fn normalize_exe_name(exe_name: &str) -> String {
    Path::new(exe_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(exe_name)
        .trim()
        .to_ascii_lowercase()
}

/// Decide whether the current host executable should load `.asi` modules.
///
/// Proxy DLL exports (`version.dll` / `dinput8.dll`) continue forwarding normally even when
/// this returns `allowed: false`.
pub fn evaluate_host_process(exe_name: &str, config: &LoaderConfig) -> SinglePlayerGateVerdict {
    let lower = normalize_exe_name(exe_name);
    if lower.is_empty() {
        return SinglePlayerGateVerdict {
            allowed: true,
            reason: None,
        };
    }

    if config
        .process_deny_list
        .iter()
        .any(|d| normalize_exe_name(d) == lower)
    {
        return SinglePlayerGateVerdict {
            allowed: false,
            reason: Some(format!("host executable `{lower}` is in process_deny_list")),
        };
    }

    if !config.process_allow_list.is_empty() {
        let matched = config
            .process_allow_list
            .iter()
            .any(|a| normalize_exe_name(a) == lower);
        return if matched {
            SinglePlayerGateVerdict {
                allowed: true,
                reason: None,
            }
        } else {
            SinglePlayerGateVerdict {
                allowed: false,
                reason: Some(format!(
                    "host executable `{lower}` is not in process_allow_list"
                )),
            }
        };
    }

    if DEFAULT_EXCLUDED_PROCESSES.iter().any(|&p| p == lower) {
        return SinglePlayerGateVerdict {
            allowed: false,
            reason: Some(format!(
                "host executable `{lower}` is a launcher/helper wrapper"
            )),
        };
    }

    SinglePlayerGateVerdict {
        allowed: true,
        reason: None,
    }
}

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

/// Deterministically discover `.asi` modules under `root` across `config.asi_dirs`,
/// rejecting parent-directory traversal and applying allow/deny filters.
pub fn discover_asi_modules(
    root: &Path,
    config: &LoaderConfig,
) -> Result<Vec<PathBuf>, LoaderError> {
    if !config.enabled {
        return Ok(Vec::new());
    }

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

/// Append a single timestamped line to `BacklotLoader.log` (best-effort, never panics).
pub fn append_loader_log(log_path: Option<&Path>, level: &str, message: &str) {
    use std::io::Write;
    let Some(path) = log_path else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[{ts_ms}] [{level}] {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn host_process_filter_skips_launcher_wrappers_and_honors_lists() {
        let cfg = LoaderConfig::default();
        assert!(evaluate_host_process("RDR2.exe", &cfg).allowed);
        assert!(evaluate_host_process("C:\\Games\\GTA6\\GTA6.exe", &cfg).allowed);

        let play_rdr2 = evaluate_host_process("PlayRDR2.exe", &cfg);
        assert!(!play_rdr2.allowed);
        assert!(play_rdr2.reason.unwrap().contains("playrdr2.exe"));

        let social_club = evaluate_host_process("C:\\Rockstar\\SocialClubHelper.exe", &cfg);
        assert!(!social_club.allowed);

        let allow_cfg = LoaderConfig {
            process_allow_list: vec!["RDR2.exe".into()],
            ..LoaderConfig::default()
        };
        assert!(evaluate_host_process("rdr2.exe", &allow_cfg).allowed);
        assert!(!evaluate_host_process("GTA6.exe", &allow_cfg).allowed);

        let deny_cfg = LoaderConfig {
            process_deny_list: vec!["CustomHelper.exe".into()],
            ..LoaderConfig::default()
        };
        assert!(!evaluate_host_process("customhelper.exe", &deny_cfg).allowed);
        assert!(evaluate_host_process("RDR2.exe", &deny_cfg).allowed);
    }
}
