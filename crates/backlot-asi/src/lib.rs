//! Thin permanent Windows `.asi` loader shim (`Backlot.asi`).
//!
//! `Backlot.asi` is pinned into the host process (`GET_MODULE_HANDLE_EX_FLAG_PIN`) and owns:
//! - Loader-lock-safe `DllMain` and the supervisor thread
//! - Permanent forwarding trampolines for all live detours, `WndProc`, and OS VEH
//! - The permanent `SHIM_GATE_TRIPPED` safety latch
//! - Versioned temp-copy staging, `FreeLibrary` leak verification, and rollback for
//!   `BacklotCore.dll` (`crates/backlot-core`)

pub mod shim_log;
pub mod shim_state;
#[cfg(target_os = "windows")]
mod trampolines;
#[cfg(target_os = "windows")]
mod win32_entry;

pub use shim_log::{append_shim_log, resolve_shim_log_path, tail_shim_log, SHIM_LOG_FILENAME};
pub use shim_state::{
    prune_stale_temp_dlls, stage_temp_core_copy, take_reload_trigger_file, validate_pe_dll_bytes,
    validate_pe_dll_file, FileFingerprint, ShimStateMachine, MAX_CONSECUTIVE_RELOAD_FAILURES,
    RELOAD_COOLDOWN_MS, RELOAD_TRIGGER_FILENAME,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shim_exposes_abi_constants_and_state_machine() {
        assert_eq!(backlot_bridge::BACKLOT_CORE_ABI_VERSION, 1);
        let sm = ShimStateMachine::new(std::path::PathBuf::from("BacklotCore.dll"));
        assert_eq!(sm.generation, 0);
        assert!(!sm.gate_tripped);
    }
}
