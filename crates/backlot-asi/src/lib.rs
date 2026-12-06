//! Thin Windows `.asi` DLL shell re-exporting [`backlot_runtime`].
//! Keeps Windows `DllMain` and the process-wide `LIFECYCLE` singleton separated from the pure
//! Rust runtime shared with `backlot-cli`.

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod skeleton_arming;
#[cfg(target_os = "windows")]
mod win32_entry;

pub use backlot_runtime::*;

/// Process-wide lifecycle controller shared between `DllMain` and the bootstrap thread.
pub static LIFECYCLE: AsiLifecycleController = AsiLifecycleController::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asi_shell_exports_lifecycle_and_runtime_primitives() {
        assert_eq!(LIFECYCLE.state(), AsiLifecycleState::Dormant);
        assert_eq!(detect_target_profile("RDR2.exe").game_id, "rdr2_testbed");
        assert_eq!(detect_target_profile("GTA6.exe").game_id, "gta6");
    }
}
