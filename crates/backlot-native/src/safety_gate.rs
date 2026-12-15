//! Process-wide safety gate read by every hook entry.
//!
//! The runtime session drives this gate from the script fiber. Hook entries only read it:
//! while it is anything but confirmed they call the game's original function and do nothing
//! else, so a trip takes effect on the very next call without waiting for an uninstall.

use backlot_bridge::SafetyGate;

static GLOBAL_SAFETY_GATE: SafetyGate = SafetyGate::new(SafetyGate::LIVE_CONFIRM_PROBES);

/// The one gate shared by the live session, the native backend and every hook entry.
pub fn global_safety_gate() -> &'static SafetyGate {
    &GLOBAL_SAFETY_GATE
}

/// `true` only while the process gate has proved single-player.
#[inline]
pub fn hooks_permitted() -> bool {
    GLOBAL_SAFETY_GATE.is_confirmed()
}

/// One independent worker iteration. Keep ticking after hook installation,
/// even if no script fiber ever runs again.
/// Returns true only on the transition from confirmed to expired.
pub fn monitor_heartbeat() -> bool {
    GLOBAL_SAFETY_GATE.heartbeat()
}

/// Runs a hook body under the two rules every hook entry must follow: do nothing unless the
/// gate is confirmed, and never let a panic unwind into the game.
///
/// Returns `None` when the body was skipped or panicked; the caller then just calls the
/// original function. A panic also latches the gate, because Backlot's state can no longer
/// be trusted.
#[inline]
pub fn hook_entry_guard<R>(body: impl FnOnce() -> R) -> Option<R> {
    if !hooks_permitted() {
        return None;
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(value) => Some(value),
        Err(_) => {
            GLOBAL_SAFETY_GATE.trip();
            crate::shim_host::shim_trip_process_gate();
            None
        }
    }
}

/// Returns `true` if the current process is allowed to activate runtime hooks.
/// Enforces single-player-only safety (never hooks in Online or non-Windows dev hosts).
pub fn is_single_player_safe_to_hook() -> bool {
    crate::is_rage_target_supported() && !is_online_or_anticheat_active()
}

/// Returns `true` when known anti-cheat modules or online launch flags are present.
pub fn is_online_or_anticheat_active() -> bool {
    #[cfg(target_os = "windows")]
    {
        win32_sp_gate::is_online_or_anticheat_active()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
mod win32_sp_gate {
    #![allow(unsafe_code)]
    use core::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    #[derive(Debug, Eq, PartialEq)]
    struct InspectionError;

    fn module_present(found: bool, error: u32) -> Result<bool, InspectionError> {
        const ERROR_MOD_NOT_FOUND: u32 = 126;
        match (found, error) {
            (true, _) => Ok(true),
            (false, ERROR_MOD_NOT_FOUND) => Ok(false),
            _ => Err(InspectionError),
        }
    }

    #[test]
    fn module_inspection_error_is_not_evidence_of_absence() {
        assert_eq!(module_present(false, 126), Ok(false));
        assert_eq!(module_present(true, 0), Ok(true));
        for error in [0, 5, 87] {
            assert_eq!(module_present(false, error), Err(InspectionError));
        }
    }

    pub fn is_online_or_anticheat_active() -> bool {
        const FORBIDDEN_DLLS: &[&core::ffi::CStr] = &[
            c"BEClient_x64.dll",
            c"BEClient2_x64.dll",
            c"BEService_x64.dll",
            c"EasyAntiCheat_x64.dll",
            c"EasyAntiCheat_EOS_x64.dll",
            c"EasyAntiCheat_EOS.dll",
            c"EasyAntiCheat.dll",
            c"EasyAntiCheat_WOW64.dll",
            c"RockstarAntiCheat.dll",
        ];
        for name in FORBIDDEN_DLLS {
            // SAFETY: static NUL-terminated names. Only a definite missing
            // module is safe. Capture the thread's error before another call.
            let found = unsafe { !GetModuleHandleA(name.as_ptr().cast::<u8>()).is_null() };
            if module_present(found, unsafe { GetLastError() }).unwrap_or(true) {
                return true;
            }
        }
        // Bootstrap primes this immutable process fact before fiber attachment.
        static BLOCKED_ARGS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *BLOCKED_ARGS.get_or_init(blocked_launch_args)
    }

    fn blocked_launch_args() -> bool {
        std::env::args_os().any(|arg| {
            let Some(arg) = arg.to_str() else {
                return true;
            };
            matches!(
                arg.to_ascii_lowercase().as_str(),
                "-online"
                    | "--online"
                    | "-multiplayer"
                    | "--multiplayer"
                    | "-gtaonline"
                    | "-rdronline"
                    | "-sconlineonly"
            )
        })
    }
}
