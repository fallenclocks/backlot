//! Rotating structured diagnostic log for the permanent `Backlot.asi` shim (`backlot_shim.log`).

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

pub const SHIM_LOG_FILENAME: &str = "backlot_shim.log";
pub const DEFAULT_SHIM_LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;

static LOG_LOCK: Mutex<()> = Mutex::new(());

/// Current Unix timestamp in milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Resolve `%LOCALAPPDATA%\Backlot\logs\backlot_shim.log` (or portable fallback via `BacklotPaths`).
pub fn resolve_shim_log_path(game_root: &Path) -> PathBuf {
    backlot_bridge::BacklotPaths::resolve(game_root, None)
        .logs_dir
        .join(SHIM_LOG_FILENAME)
}

/// Append a single structured line to `backlot_shim.log`, rotating to `.1` if `max_bytes` is exceeded.
pub fn append_shim_log(
    path: &Path,
    level: &str,
    generation: u32,
    component: &str,
    message: &str,
    max_bytes: u64,
) {
    let _guard = LOG_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if max_bytes > 0 {
        if let Ok(meta) = fs::metadata(path) {
            if meta.len() >= max_bytes {
                let backup = PathBuf::from(format!("{}.1", path.display()));
                let _ = fs::remove_file(&backup);
                let _ = fs::rename(path, &backup);
            }
        }
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let ts = now_unix_ms();
        let clean = message.replace(['\r', '\n'], " ");
        let _ = writeln!(file, "[{ts}][{level}][gen={generation}][{component}] {clean}");
    }
}

/// Read the last `max_lines` non-empty lines from `backlot_shim.log` (best effort).
pub fn tail_shim_log(path: &Path, max_lines: usize) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let Ok(raw) = fs::read_to_string(path) else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shim_log_appends_rotates_and_tails() {
        let dir = std::env::temp_dir().join(format!("backlot_shim_log_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log_path = dir.join(SHIM_LOG_FILENAME);

        for i in 0..20 {
            append_shim_log(
                &log_path,
                "INFO",
                i,
                "reload",
                &format!("loaded generation {i} with plenty of diagnostic padding text"),
                512,
            );
        }

        let backup = PathBuf::from(format!("{}.1", log_path.display()));
        assert!(backup.is_file(), "expected rotated backup log");
        let tail = tail_shim_log(&log_path, 3);
        assert!(!tail.is_empty());
        assert!(tail.len() <= 3);
        assert!(tail.last().unwrap().contains("generation 19"));

        let _ = fs::remove_dir_all(&dir);
    }
}
