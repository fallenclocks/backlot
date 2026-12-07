//! Pure-Rust state machine, PE sanity validation, versioned temp-DLL staging, crash-loop
//! protection, and rollback logic for the permanent `Backlot.asi` shim.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use backlot_bridge::CoreHostError;

pub const RELOAD_TRIGGER_FILENAME: &str = "reload_core.trigger";
pub const RELOAD_COOLDOWN_MS: u64 = 500;
pub const MAX_CONSECUTIVE_RELOAD_FAILURES: u32 = 3;

const IMAGE_FILE_DLL: u16 = 0x2000;

/// File identity used to detect whether a broken `BacklotCore.dll` has been rebuilt since
/// the last failed reload attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileFingerprint {
    pub len: u64,
    pub modified_nanos: u128,
}

impl FileFingerprint {
    pub fn from_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let modified_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Some(Self {
            len: meta.len(),
            modified_nanos,
        })
    }
}

/// Validates that `bytes` is a non-empty 64-bit PE DLL (`MZ` + `PE\0\0` + `IMAGE_FILE_DLL`).
pub fn validate_pe_dll_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 0x100 {
        return Err(format!(
            "DLL too small ({} bytes; expected valid PE header)",
            bytes.len()
        ));
    }
    if &bytes[0..2] != b"MZ" {
        return Err("missing DOS 'MZ' signature".into());
    }
    let lfanew = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
    if lfanew.saturating_add(24) > bytes.len() {
        return Err(format!("invalid e_lfanew offset 0x{lfanew:x}"));
    }
    if &bytes[lfanew..lfanew + 4] != b"PE\0\0" {
        return Err("missing 'PE\\0\\0' NT signature".into());
    }
    let characteristics = u16::from_le_bytes([bytes[lfanew + 22], bytes[lfanew + 23]]);
    if (characteristics & IMAGE_FILE_DLL) == 0 {
        return Err(format!(
            "PE is not marked as a DLL (characteristics=0x{characteristics:04x})"
        ));
    }
    Ok(())
}

/// Read the PE header from `path` (retrying briefly on transient Windows copy locks) and verify
/// it is a valid PE DLL before calling `LoadLibraryW`.
pub fn validate_pe_dll_file(path: &Path) -> Result<(), String> {
    let mut last_err = String::new();
    for delay_ms in [0u64, 50, 100, 200, 300] {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        match fs::File::open(path) {
            Ok(mut f) => {
                use std::io::Read;
                let mut hdr = vec![0u8; 4096];
                let mut total = 0usize;
                while total < hdr.len() {
                    match f.read(&mut hdr[total..]) {
                        Ok(0) => break,
                        Ok(n) => total += n,
                        Err(e) => {
                            last_err = format!("read error: {e}");
                            total = 0;
                            break;
                        }
                    }
                }
                if total > 0 {
                    hdr.truncate(total);
                    return validate_pe_dll_bytes(&hdr);
                }
                if last_err.is_empty() {
                    last_err = "file is empty (0 bytes)".into();
                }
            }
            Err(e) => {
                last_err = format!("open failed: {e}");
            }
        }
    }
    Err(format!(
        "PE DLL preflight failed for `{}`: {last_err}",
        path.display()
    ))
}

/// Copy `source_dll` to `<tmp_dir>/BacklotCore.<pid>.<generation>.dll` with exponential backoff
/// retries on transient copy/sharing locks, validating the PE header before returning.
pub fn stage_temp_core_copy(
    source_dll: &Path,
    tmp_dir: &Path,
    pid: u32,
    next_generation: u32,
) -> Result<PathBuf, String> {
    if !source_dll.is_file() {
        return Err(format!(
            "source BacklotCore.dll does not exist: `{}`",
            source_dll.display()
        ));
    }
    validate_pe_dll_file(source_dll)?;
    fs::create_dir_all(tmp_dir)
        .map_err(|e| format!("create tmp dir `{}` failed: {e}", tmp_dir.display()))?;

    let dest = tmp_dir.join(format!("BacklotCore.{pid}.{next_generation}.dll"));
    let mut last_copy_err = String::new();
    let mut copied = false;
    for delay_ms in [0u64, 50, 100, 200, 300, 350] {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        match fs::copy(source_dll, &dest) {
            Ok(_) => {
                copied = true;
                break;
            }
            Err(e) => {
                last_copy_err = e.to_string();
            }
        }
    }
    if !copied {
        return Err(format!(
            "failed to copy `{}` to `{}`: {last_copy_err}",
            source_dll.display(),
            dest.display()
        ));
    }
    if let Err(e) = validate_pe_dll_file(&dest) {
        let _ = fs::remove_file(&dest);
        return Err(e);
    }
    Ok(dest)
}

/// Best-effort cleanup of old `BacklotCore.<pid>.*.dll` files, preserving anything in `keep`.
pub fn prune_stale_temp_dlls(tmp_dir: &Path, pid: u32, keep: &[&Path]) {
    let Ok(entries) = fs::read_dir(tmp_dir) else {
        return;
    };
    let prefix = format!("BacklotCore.{pid}.");
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.starts_with(&prefix) || !name.ends_with(".dll") {
            continue;
        }
        if keep.iter().any(|k| *k == path) {
            continue;
        }
        let _ = fs::remove_file(&path);
    }
}

/// Read and delete the fallback reload trigger file if present.
/// Returns `Some(Some(path))` if a valid override path line was present, `Some(None)` if empty.
pub fn take_reload_trigger_file(trigger_path: &Path) -> Option<Option<PathBuf>> {
    if !trigger_path.is_file() {
        return None;
    }
    let content = fs::read_to_string(trigger_path).unwrap_or_default();
    let _ = fs::remove_file(trigger_path);
    let trimmed = content.trim();
    if trimmed.is_empty() {
        Some(None)
    } else {
        Some(Some(PathBuf::from(trimmed)))
    }
}

/// Pure-Rust supervisor state machine tracking core generations, cooldowns, crash-loop
/// lockouts, and rollback targets.
#[derive(Debug, Clone)]
pub struct ShimStateMachine {
    pub generation: u32,
    pub next_stage_id: u32,
    pub source_dll_path: PathBuf,
    pub active_temp_dll: Option<PathBuf>,
    pub previous_good_dll: Option<PathBuf>,
    pub last_reload_error: Option<String>,
    pub consecutive_failures: u32,
    pub last_failed_fingerprint: Option<FileFingerprint>,
    pub gate_tripped: bool,
    pub last_request_unix_ms: u64,
    pub pending_source_override: Option<Option<PathBuf>>,
}

impl ShimStateMachine {
    pub fn new(default_source_dll: PathBuf) -> Self {
        Self {
            generation: 0,
            next_stage_id: 1,
            source_dll_path: default_source_dll,
            active_temp_dll: None,
            previous_good_dll: None,
            last_reload_error: None,
            consecutive_failures: 0,
            last_failed_fingerprint: None,
            gate_tripped: false,
            last_request_unix_ms: 0,
            pending_source_override: None,
        }
    }

    pub fn trip_gate(&mut self) {
        self.gate_tripped = true;
        self.pending_source_override = None;
    }

    pub fn allocate_stage_id(&mut self) -> u32 {
        let id = self.next_stage_id;
        self.next_stage_id = self.next_stage_id.saturating_add(1);
        id
    }

    pub fn request_reload(
        &mut self,
        source_override: Option<PathBuf>,
        now_ms: u64,
    ) -> Result<(), CoreHostError> {
        if self.gate_tripped {
            return Err(CoreHostError::GateTripped);
        }
        if self.pending_source_override.is_some()
            || (self.last_request_unix_ms > 0
                && now_ms.saturating_sub(self.last_request_unix_ms) < RELOAD_COOLDOWN_MS)
        {
            return Err(CoreHostError::ReloadAlreadyPending);
        }
        if let Some(ref path) = source_override {
            if !path.is_file() {
                return Err(CoreHostError::InvalidSourcePath);
            }
        }
        self.last_request_unix_ms = now_ms;
        self.pending_source_override = Some(source_override);
        Ok(())
    }

    pub fn take_pending_reload(&mut self) -> Option<PathBuf> {
        if self.gate_tripped {
            self.pending_source_override = None;
            return None;
        }
        let ov = self.pending_source_override.take()?;
        Some(ov.unwrap_or_else(|| self.source_dll_path.clone()))
    }

    /// Returns `Err(reason)` if 3+ consecutive failures occurred on the exact same unchanged DLL.
    pub fn check_crash_loop_guard(&self, candidate: &Path) -> Result<Option<FileFingerprint>, String> {
        let fp = FileFingerprint::from_path(candidate);
        if self.consecutive_failures >= MAX_CONSECUTIVE_RELOAD_FAILURES {
            if let (Some(curr), Some(prev)) = (fp, self.last_failed_fingerprint) {
                if curr == prev {
                    return Err(format!(
                        "crash-loop guard active after {} consecutive reload failures on unchanged `{}`",
                        self.consecutive_failures,
                        candidate.display()
                    ));
                }
            }
        }
        Ok(fp)
    }

    pub fn record_load_success(&mut self, temp_dll: PathBuf, source_dll: PathBuf) {
        if let Some(prev) = self.active_temp_dll.take() {
            if prev != temp_dll {
                self.previous_good_dll = Some(prev);
            }
        }
        self.active_temp_dll = Some(temp_dll);
        self.source_dll_path = source_dll;
        self.generation = self.generation.saturating_add(1);
        self.consecutive_failures = 0;
        self.last_failed_fingerprint = None;
        self.last_reload_error = None;
    }

    pub fn record_rollback_restored(&mut self, restored_temp_dll: PathBuf, error: String) {
        self.active_temp_dll = Some(restored_temp_dll);
        self.last_reload_error = Some(error);
    }

    pub fn record_load_failure(
        &mut self,
        error: String,
        fingerprint: Option<FileFingerprint>,
    ) -> Option<PathBuf> {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.last_failed_fingerprint = fingerprint;
        self.last_reload_error = Some(error);
        self.previous_good_dll.clone().or_else(|| self.active_temp_dll.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_valid_pe_dll() -> Vec<u8> {
        let mut buf = vec![0u8; 512];
        buf[0] = b'M';
        buf[1] = b'Z';
        let lfanew: u32 = 0x80;
        buf[0x3c..0x40].copy_from_slice(&lfanew.to_le_bytes());
        buf[0x80..0x84].copy_from_slice(b"PE\0\0");
        // Characteristics at lfanew + 22: IMAGE_FILE_DLL (0x2000)
        buf[0x80 + 22..0x80 + 24].copy_from_slice(&IMAGE_FILE_DLL.to_le_bytes());
        buf
    }

    #[test]
    fn pe_dll_validator_accepts_valid_dll_and_rejects_corrupt_or_exe() {
        let valid = minimal_valid_pe_dll();
        assert!(validate_pe_dll_bytes(&valid).is_ok());

        let mut exe = valid.clone();
        exe[0x80 + 22..0x80 + 24].copy_from_slice(&0u16.to_le_bytes());
        assert!(validate_pe_dll_bytes(&exe).is_err());

        assert!(validate_pe_dll_bytes(b"not a pe").is_err());
        assert!(validate_pe_dll_bytes(&[0u8; 300]).is_err());
    }

    #[test]
    fn state_machine_enforces_gate_lockout_cooldown_and_rollback() {
        let dir = std::env::temp_dir().join(format!("backlot_shim_state_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("BacklotCore.dll");
        fs::write(&src, minimal_valid_pe_dll()).unwrap();

        let mut sm = ShimStateMachine::new(src.clone());
        let gen1 = sm.allocate_stage_id();
        let staged1 = stage_temp_core_copy(&src, &dir, 1000, gen1).unwrap();
        sm.record_load_success(staged1.clone(), src.clone());
        assert_eq!(sm.generation, 1);

        // Cooldown coalescing
        assert!(sm.request_reload(None, 2_000).is_ok());
        assert_eq!(
            sm.request_reload(None, 2_100),
            Err(CoreHostError::ReloadAlreadyPending)
        );
        assert_eq!(sm.take_pending_reload(), Some(src.clone()));

        // Cooldown still blocks within 500ms
        assert_eq!(
            sm.request_reload(None, 2_300),
            Err(CoreHostError::ReloadAlreadyPending)
        );
        // After 500ms allowed again
        assert!(sm.request_reload(None, 2_600).is_ok());
        assert!(sm.take_pending_reload().is_some());

        // Failure triggers rollback candidate & crash-loop guard at 3 failures
        let fp = sm.check_crash_loop_guard(&src).unwrap();
        for i in 1..=3 {
            let rb = sm.record_load_failure(format!("err {i}"), fp);
            assert_eq!(rb, Some(staged1.clone()));
        }
        assert!(sm.check_crash_loop_guard(&src).is_err());

        // Gate trip permanently blocks reloads
        sm.trip_gate();
        assert_eq!(
            sm.request_reload(None, 10_000),
            Err(CoreHostError::GateTripped)
        );
        assert!(sm.take_pending_reload().is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_temp_copy_and_prune_keep_active_and_previous() {
        let dir = std::env::temp_dir().join(format!("backlot_shim_prune_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("BacklotCore.dll");
        fs::write(&src, minimal_valid_pe_dll()).unwrap();

        let tmp = dir.join("tmp");
        let g1 = stage_temp_core_copy(&src, &tmp, 42, 1).unwrap();
        let g2 = stage_temp_core_copy(&src, &tmp, 42, 2).unwrap();
        let g3 = stage_temp_core_copy(&src, &tmp, 42, 3).unwrap();

        prune_stale_temp_dlls(&tmp, 42, &[&g2, &g3]);
        assert!(!g1.exists());
        assert!(g2.is_file());
        assert!(g3.is_file());

        let _ = fs::remove_dir_all(&dir);
    }
}
