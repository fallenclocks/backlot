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
        // SAFETY: Null-terminated static ASCII module names passed to `GetModuleHandleA`.
        let anticheat_loaded = unsafe {
            FORBIDDEN_DLLS
                .iter()
                .any(|name| !GetModuleHandleA(name.as_ptr().cast::<u8>()).is_null())
        };
        if anticheat_loaded {
            return true;
        }
        std::env::args().any(|arg| {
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
