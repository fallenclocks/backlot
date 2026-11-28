#![allow(unsafe_code)]

use core::{
    ffi::c_void,
    sync::atomic::{AtomicBool, Ordering},
};

#[link(name = "kernel32")]
extern "system" {
    fn DisableThreadLibraryCalls(hinst_dll: *mut c_void) -> i32;
    fn CreateThread(
        lp_thread_attributes: *mut c_void,
        dw_stack_size: usize,
        lp_start_address: unsafe extern "system" fn(*mut c_void) -> u32,
        lp_parameter: *mut c_void,
        dw_creation_flags: u32,
        lp_thread_id: *mut u32,
    ) -> *mut c_void;
    fn CloseHandle(h_object: *mut c_void) -> i32;
}

const DLL_PROCESS_DETACH: u32 = 0;
const DLL_PROCESS_ATTACH: u32 = 1;

static ATTACH_ONCE: AtomicBool = AtomicBool::new(false);

/// Windows DLL entry point. Strictly loader-lock-safe: performs zero heap allocations,
/// acquires no mutexes, and never loads libraries or spawns Rust `std::thread`s.
///
/// # Safety
/// Must only be invoked by the Windows loader according to the `DllMain` ABI contract,
/// with `hinst_dll` pointing to the loaded module image base.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllMain(
    hinst_dll: *mut c_void,
    fdw_reason: u32,
    _lpv_reserved: *mut c_void,
) -> i32 {
    match fdw_reason {
        DLL_PROCESS_ATTACH => {
            let _ = DisableThreadLibraryCalls(hinst_dll);
            if ATTACH_ONCE
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                crate::LIFECYCLE.reset_shutdown_flag();
                let handle = CreateThread(
                    core::ptr::null_mut(),
                    0,
                    backlot_bootstrap_thread,
                    core::ptr::null_mut(),
                    0,
                    core::ptr::null_mut(),
                );
                if !handle.is_null() {
                    let _ = CloseHandle(handle);
                }
            }
            1
        }
        DLL_PROCESS_DETACH => {
            crate::LIFECYCLE.request_detach();
            1
        }
        _ => 1,
    }
}

unsafe extern "system" fn backlot_bootstrap_thread(_param: *mut c_void) -> u32 {
    let _ = std::panic::catch_unwind(|| {
        let controller = &crate::LIFECYCLE;
        if !crate::is_single_player_safe_to_hook() {
            return;
        }
        if controller.request_attach() != crate::AsiLifecycleState::Starting {
            return;
        }
        if !controller.mark_running() {
            controller.mark_stopped();
            return;
        }
        while !controller.is_shutdown_requested() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        controller.mark_stopped();
    });
    0
}
