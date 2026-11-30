#![allow(unsafe_code)]

use core::{
    ffi::c_void,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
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
static DLL_HINSTANCE: AtomicUsize = AtomicUsize::new(0);
static SH_UNREGISTER_FN: AtomicUsize = AtomicUsize::new(0);

struct FiberBootstrapContext {
    game_root: PathBuf,
    exe_name: String,
    wait_fn: backlot_native::scripthook_rdr2::FnScriptWait,
}

static FIBER_BOOTSTRAP_CTX: OnceLock<Mutex<Option<FiberBootstrapContext>>> = OnceLock::new();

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
                    DLL_HINSTANCE.store(hinst_dll as usize, Ordering::Release);
                    crate::LIFECYCLE.reset_shutdown_flag();
                    let handle = CreateThread(
                        core::ptr::null_mut(),
                        0,
                        backlot_bootstrap_thread,
                        hinst_dll,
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
            let dynamic_unload = lpv_reserved.is_null();
            crate::LIFECYCLE.request_detach();
            if dynamic_unload {
                let unreg_raw = SH_UNREGISTER_FN.swap(0, Ordering::AcqRel);
                let hinst_raw = DLL_HINSTANCE.load(Ordering::Acquire);
                if unreg_raw != 0 && hinst_raw != 0 {
                    let unreg = core::mem::transmute::<
                        *const c_void,
                        backlot_native::scripthook_rdr2::FnScriptUnregister,
                    >(unreg_raw as *const c_void);
                    unreg(hinst_raw as *mut c_void);
                }
            }
            1
        }
        _ => 1,
    }
}

fn build_bound_strict_bridge(
    game_root: &std::path::Path,
    exe_name: &str,
) -> backlot_native::Rage9Bridge<backlot_native::Win32Rage9Ops> {
    let profile = crate::detect_target_profile(exe_name);
    let paths = backlot_bridge::BacklotPaths::resolve(game_root, None);
    let addr_lib = crate::load_optional_address_lib(&paths.backlot_root);
    let crossmap = crate::load_optional_crossmap(&paths.backlot_root, &profile.game_id);
    let image_base = crate::detect_live_module_base();

    let mut ops = backlot_native::Win32Rage9Ops::auto_connected();
    backlot_native::Rage9NativeOps::configure_runtime_tables(&mut ops, addr_lib, crossmap, image_base);
    let mut bridge = backlot_native::Rage9Bridge::new_strict(ops);
    bridge.bind_current_thread_as_script_fiber();
    bridge
}

fn run_bound_session_loop(
    controller: &crate::AsiLifecycleController,
    game_root: PathBuf,
    exe_name: &str,
    mut frame_yield: impl FnMut(),
) {
    let bridge = build_bound_strict_bridge(&game_root, exe_name);
    let mut session = crate::LiveBootstrapSession::start(
        bridge,
        game_root,
        exe_name,
        backlot_bridge::DEFAULT_STUDIO_IPC_PORT,
        None,
    );
    while !controller.is_shutdown_requested() && !session.is_halted_by_safety_gate() {
        let _ = session.host.bridge.detect_script_vm_reset();
        session.step_once();
        if session.is_halted_by_safety_gate() || controller.is_shutdown_requested() {
            break;
        }
        frame_yield();
    }
    session.shutdown();
    backlot_native::dx12_overlay::win32_dx12::uninstall_dx12_present_hook();
    controller.mark_stopped();
}

unsafe extern "C" fn backlot_script_main() {
    let _ = std::panic::catch_unwind(|| {
        let ctx = FIBER_BOOTSTRAP_CTX
            .get()
            .and_then(|lock| lock.lock().ok().and_then(|mut g| g.take()));
        let Some(ctx) = ctx else {
            return;
        };
        let wait_fn = ctx.wait_fn;
        run_bound_session_loop(
            &crate::LIFECYCLE,
            ctx.game_root,
            &ctx.exe_name,
            move || unsafe { wait_fn(0) },
        );
    });
}

unsafe extern "system" fn backlot_bootstrap_thread(hinst_dll: *mut c_void) -> u32 {
    let _ = std::panic::catch_unwind(|| {
        let controller = &crate::LIFECYCLE;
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

        let _ = backlot_native::dx12_overlay::win32_dx12::try_install_dx12_present_hook();
        if let Some(sh) = backlot_native::ScriptHookRdr2Exports::try_connect_loaded() {
            SH_UNREGISTER_FN.store(sh.script_unregister as usize, Ordering::Release);
            let slot = FIBER_BOOTSTRAP_CTX.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(FiberBootstrapContext {
                    game_root,
                    exe_name,
                    wait_fn: sh.script_wait,
                });
            }
            let hinst = if !hinst_dll.is_null() {
                hinst_dll
            } else {
                DLL_HINSTANCE.load(Ordering::Acquire) as *mut c_void
            };
            (sh.script_register)(hinst, backlot_script_main);
            return;
        }

        run_bound_session_loop(
            controller,
            game_root,
            &exe_name,
            || std::thread::sleep(std::time::Duration::from_millis(16)),
        );
    });
    0
}
