//! Hot-reloadable `BacklotCore.dll` runtime module loaded by the permanent `Backlot.asi`
//! loader shim.
//!
//! Exports the C-ABI v1 lifecycle symbols (`backlot_core_abi_version`, `backlot_core_init`,
//! `backlot_core_on_fiber_tick`, `backlot_core_prepare_unload_on_fiber`,
//! `backlot_core_shutdown`, `backlot_core_headless_self_test`) and the optional supervisor
//! finalizer `backlot_core_preparation_status`. The module never pins itself via
//! `GET_MODULE_HANDLE_EX_FLAG_PIN`, allowing clean `FreeLibrary` unloads across reloads.

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod skeleton_arming;
#[cfg(target_os = "windows")]
mod win32_core;

pub use backlot_runtime::*;

/// Process-local lifecycle controller for `BacklotCore.dll`.
pub static LIFECYCLE: AsiLifecycleController = AsiLifecycleController::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_crate_exports_lifecycle_and_abi_constants() {
        assert_eq!(LIFECYCLE.state(), AsiLifecycleState::Dormant);
        assert_eq!(backlot_bridge::BACKLOT_CORE_ABI_VERSION, 1);
        assert_eq!(detect_target_profile("RDR2.exe").game_id, "rdr2_testbed");
        assert_eq!(detect_target_profile("GTA6.exe").game_id, "unsupported");
    }
}
