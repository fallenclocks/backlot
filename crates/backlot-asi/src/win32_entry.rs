#![allow(unsafe_code)]

use core::{
    ffi::c_void,
    sync::atomic::{AtomicBool, Ordering},
};

#[link(name = "kernel32")]
extern "system" {
    fn DisableThreadLibraryCalls(hinst_dll: *mut c_void) -> i32;
    fn GetModuleHandleExW(
        dw_flags: u32,
        lp_module_name: *const c_void,
        ph_module: *mut *mut c_void,
    ) -> i32;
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
const GET_MODULE_HANDLE_EX_FLAG_PIN: u32 = 0x0000_0001;
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;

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
    lpv_reserved: *mut c_void,
) -> i32 {
    match fdw_reason {
        DLL_PROCESS_ATTACH => {
            let _ = DisableThreadLibraryCalls(hinst_dll);
            if ATTACH_ONCE
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let mut pinned: *mut c_void = core::ptr::null_mut();
                let pinned_ok = GetModuleHandleExW(
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                    DllMain as *const c_void,
                    &mut pinned,
                ) != 0;
                if pinned_ok {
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
            }
            1
        }
        DLL_PROCESS_DETACH => {
            // `lpv_reserved.is_null()` means dynamic unload (`FreeLibrary`), whereas non-null
            // means process exit. Because the module was pinned with `GET_MODULE_HANDLE_EX_FLAG_PIN`,
            // dynamic `FreeLibrary` cannot unmap pages beneath `backlot_bootstrap_thread`;
            // signal shutdown cleanly without waiting under the loader lock.
            let _dynamic_unload = lpv_reserved.is_null();
            crate::LIFECYCLE.request_detach();
            1
        }
        _ => 1,
    }
}

unsafe extern "system" fn backlot_bootstrap_thread(_param: *mut c_void) -> u32 {
    let exe_path = std::env::current_exe().ok();
    let game_root = exe_path
        .as_deref()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let exe_name = exe_path
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("GTA6.exe")
        .to_string();

    let paths = backlot_bridge::BacklotPaths::resolve(&game_root, None);
    let _ = paths.ensure_dirs();
    let logs_dir = paths.logs_dir.clone();

    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let controller = &crate::LIFECYCLE;

        if crate::is_excluded_launcher_process(&exe_name) {
            if let Ok(log) = crate::StructuredFileLogger::new(
                &paths.logs_dir,
                crate::DEFAULT_MAX_LOG_BYTES,
            ) {
                let _ = log.log(
                    "INFO",
                    "bootstrap",
                    &format!(
                        "skipping Backlot.asi bootstrap for launcher/helper process (exe={exe_name}, pid={})",
                        std::process::id()
                    ),
                );
            }
            return;
        }

        if !crate::is_single_player_safe_to_hook() {
            if let Ok(log) = crate::StructuredFileLogger::new(
                &paths.logs_dir,
                crate::DEFAULT_MAX_LOG_BYTES,
            ) {
                let _ = log.log(
                    "WARN",
                    "bootstrap",
                    "single-player gate blocked Backlot.asi bootstrap",
                );
            }
            return;
        }
        if controller.request_attach() != crate::AsiLifecycleState::Starting {
            return;
        }
        if !controller.mark_running() {
            controller.mark_stopped();
            return;
        }

        let _ = crate::diagnostics::win32::install_veh_crash_handler(paths.logs_dir);

        let mut session = crate::LiveBootstrapSession::start(
            backlot_native::Rage9Bridge::new(backlot_native::Win32Rage9Ops::default()),
            game_root,
            &exe_name,
            backlot_bridge::DEFAULT_STUDIO_IPC_PORT,
            None,
        );
        session.enable_overlay();
        session.enable_script_fiber();
        while !controller.is_shutdown_requested() {
            session.step_once();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if let Some(log) = &session.logger {
            let _ = log.log(
                "INFO",
                "bootstrap",
                &format!(
                    "bootstrap loop exited cleanly (shutdown_requested={})",
                    controller.is_shutdown_requested()
                ),
            );
        }
        session.shutdown();
        controller.mark_stopped();
    }));

    if let Err(payload) = run {
        let msg = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload");
        if let Ok(log) = crate::StructuredFileLogger::new(&logs_dir, crate::DEFAULT_MAX_LOG_BYTES) {
            let _ = log.log(
                "ERROR",
                "bootstrap",
                &format!("panic caught in backlot_bootstrap_thread: {msg}"),
            );
        }
        crate::LIFECYCLE.mark_stopped();
    }
    0
}
