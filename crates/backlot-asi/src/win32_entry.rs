#![allow(unsafe_code)]

use core::{
    ffi::c_void,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{
    ffi::OsStr,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

use backlot_bridge::core_abi::{preparation, FnCorePreparationStatus, SYM_CORE_PREPARATION_STATUS};
use backlot_bridge::{
    BacklotCoreHostV1, CoreHostError, DetourSlotId, FnCoreAbiVersion, FnCoreInit,
    FnCoreOnFiberTick, FnCorePrepareUnloadOnFiber, FnCoreShutdown, BACKLOT_CORE_ABI_VERSION,
    HOST_FLAG_SCRIPTHOOK_FIBER, SYM_CORE_ABI_VERSION, SYM_CORE_INIT, SYM_CORE_ON_FIBER_TICK,
    SYM_CORE_PREPARE_UNLOAD_ON_FIBER, SYM_CORE_SHUTDOWN,
};

use crate::{
    shim_log::{append_shim_log, now_unix_ms, DEFAULT_SHIM_LOG_MAX_BYTES, SHIM_LOG_FILENAME},
    shim_state::{
        prune_stale_temp_dlls, stage_temp_core_copy, take_reload_trigger_file,
        validate_pe_dll_file, FileFingerprint, ShimStateMachine, RELOAD_TRIGGER_FILENAME,
    },
    trampolines,
};

#[link(name = "kernel32")]
extern "system" {
    fn DisableThreadLibraryCalls(hinst_dll: *mut c_void) -> i32;
    fn GetModuleHandleExW(
        dw_flags: u32,
        lp_module_name: *const c_void,
        ph_module: *mut *mut c_void,
    ) -> i32;
    fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    fn GetModuleFileNameW(h_module: *mut c_void, lp_filename: *mut u16, n_size: u32) -> u32;
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
    fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    fn GetLastError() -> u32;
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

#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(v_key: i32) -> i16;
}

const DLL_PROCESS_DETACH: u32 = 0;
const DLL_PROCESS_ATTACH: u32 = 1;
const GET_MODULE_HANDLE_EX_FLAG_PIN: u32 = 0x0000_0001;
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;

const VK_SHIFT: i32 = 0x10;
const VK_CONTROL: i32 = 0x11;
const VK_F11: i32 = 0x7A;

static ATTACH_ONCE: AtomicBool = AtomicBool::new(false);
static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static DLL_HINSTANCE: AtomicUsize = AtomicUsize::new(0);
static SH_UNREGISTER_FN: AtomicUsize = AtomicUsize::new(0);
static SH_WAIT_FN: AtomicUsize = AtomicUsize::new(0);

static CORE_FIBER_TICK_ACTIVE: AtomicBool = AtomicBool::new(false);
static CORE_INSTANCE_PTR: AtomicUsize = AtomicUsize::new(0);
static CORE_FIBER_TICK_FN: AtomicUsize = AtomicUsize::new(0);
static CORE_PREPARE_UNLOAD_FN: AtomicUsize = AtomicUsize::new(0);
static SHIM_PREPARE_UNLOAD_REQ: AtomicBool = AtomicBool::new(false);
static SHIM_PREPARE_UNLOAD_DONE: AtomicBool = AtomicBool::new(false);
// Unlike the fiber's one-shot prepare request, this stays set throughout
// drain and after a timeout. Only a completed shutdown permits a new attach.
static CORE_UNLOADING: AtomicBool = AtomicBool::new(false);

struct ShimSupervisorCtx {
    state: Mutex<ShimStateMachine>,
    log_path: PathBuf,
    scripthook_mode: AtomicBool,
}

static SUPERVISOR_CTX: OnceLock<ShimSupervisorCtx> = OnceLock::new();

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(core::iter::once(0)).collect()
}

fn current_module_dir(hinst_dll: *mut c_void) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(hinst_dll, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    path.parent().map(Path::to_path_buf)
}

/// Loader-lock-safe Windows `DllMain`. Pins `Backlot.asi` permanently, performs zero heap
/// allocations or mutex locks, and spawns the supervisor thread.
///
/// # Safety
/// Must only be invoked by the Windows loader according to the `DllMain` ABI contract.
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
                    SHUTDOWN_REQUESTED.store(false, Ordering::Release);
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
            SHUTDOWN_REQUESTED.store(true, Ordering::Release);
            CORE_FIBER_TICK_ACTIVE.store(false, Ordering::Release);
            if lpv_reserved.is_null() {
                let unreg_raw = SH_UNREGISTER_FN.swap(0, Ordering::AcqRel);
                let hinst_raw = DLL_HINSTANCE.load(Ordering::Acquire);
                if unreg_raw != 0 && hinst_raw != 0 {
                    let unreg = core::mem::transmute::<
                        *const c_void,
                        backlot_native::scripthook_rdr2::FnScriptUnregister,
                    >(unreg_raw as *const c_void);
                    unreg(hinst_raw as *mut c_void);
                }
                trampolines::remove_veh_if_installed();
            }
            1
        }
        _ => 1,
    }
}

// ---------------------------------------------------------------------------
// BacklotCoreHostV1 C-ABI callbacks (every extern entry catch_unwind-guarded)
// ---------------------------------------------------------------------------

unsafe extern "C" fn host_attach_detour(
    _ctx: *mut c_void,
    slot: u32,
    target_va: u64,
    core_cb_va: u64,
    out_orig_va: *mut u64,
) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if CORE_UNLOADING.load(Ordering::Acquire) {
            return CoreHostError::ReloadAlreadyPending as i32;
        }
        if out_orig_va.is_null() {
            return CoreHostError::InvalidArg as i32;
        }
        let Some(slot_id) = DetourSlotId::from_u32(slot) else {
            return CoreHostError::SlotUnsupported as i32;
        };
        match trampolines::attach_detour_slot(slot_id, target_va, core_cb_va, out_orig_va) {
            Ok(_) => CoreHostError::Ok as i32,
            Err(e) => e as i32,
        }
    }))
    .unwrap_or(CoreHostError::InternalPanic as i32)
}

unsafe extern "C" fn host_detach_detour(_ctx: *mut c_void, slot: u32) -> i32 {
    std::panic::catch_unwind(|| {
        let Some(slot_id) = DetourSlotId::from_u32(slot) else {
            return CoreHostError::SlotUnsupported as i32;
        };
        trampolines::detach_detour_slot(slot_id);
        CoreHostError::Ok as i32
    })
    .unwrap_or(CoreHostError::InternalPanic as i32)
}

unsafe extern "C" fn host_get_detour_target(_ctx: *mut c_void, slot: u32) -> u64 {
    std::panic::catch_unwind(|| {
        let Some(slot_id) = DetourSlotId::from_u32(slot) else {
            return 0;
        };
        trampolines::get_detour_slot_target(slot_id)
    })
    .unwrap_or(0)
}

unsafe extern "C" fn host_attach_wndproc(
    _ctx: *mut c_void,
    hwnd: usize,
    core_cb_va: u64,
    out_orig_wndproc: *mut isize,
) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if CORE_UNLOADING.load(Ordering::Acquire) {
            return CoreHostError::ReloadAlreadyPending as i32;
        }
        if out_orig_wndproc.is_null() {
            return CoreHostError::InvalidArg as i32;
        }
        match trampolines::attach_wndproc_slot(hwnd, core_cb_va, out_orig_wndproc) {
            Ok(_) => CoreHostError::Ok as i32,
            Err(e) => e as i32,
        }
    }))
    .unwrap_or(CoreHostError::InternalPanic as i32)
}

unsafe extern "C" fn host_attach_veh(_ctx: *mut c_void, core_cb_va: u64) -> i32 {
    std::panic::catch_unwind(|| {
        if CORE_UNLOADING.load(Ordering::Acquire) {
            return CoreHostError::ReloadAlreadyPending as i32;
        }
        match trampolines::attach_veh_slot(core_cb_va) {
            Ok(()) => CoreHostError::Ok as i32,
            Err(e) => e as i32,
        }
    })
    .unwrap_or(CoreHostError::InternalPanic as i32)
}

unsafe extern "C" fn host_request_reload(
    ctx: *mut c_void,
    source_path_utf8: *const u8,
    source_path_len: usize,
) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if trampolines::is_shim_gate_tripped() {
            return CoreHostError::GateTripped as i32;
        }
        if ctx.is_null() {
            return CoreHostError::InvalidArg as i32;
        }
        let sup = unsafe { &*(ctx as *const ShimSupervisorCtx) };
        let override_path = if !source_path_utf8.is_null() && source_path_len > 0 {
            let slice = unsafe { core::slice::from_raw_parts(source_path_utf8, source_path_len) };
            let text = String::from_utf8_lossy(slice);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            }
        } else {
            None
        };
        let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
        let gen = sm.generation;
        match sm.request_reload(override_path.clone(), now_unix_ms()) {
            Ok(()) => {
                append_shim_log(
                    &sup.log_path,
                    "INFO",
                    gen,
                    "ipc",
                    &format!(
                        "accepted core reload request (override={})",
                        override_path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "<default>".into())
                    ),
                    DEFAULT_SHIM_LOG_MAX_BYTES,
                );
                CoreHostError::Ok as i32
            }
            Err(err) => {
                append_shim_log(
                    &sup.log_path,
                    "WARN",
                    gen,
                    "ipc",
                    &format!("rejected core reload request: {}", err.message()),
                    DEFAULT_SHIM_LOG_MAX_BYTES,
                );
                err as i32
            }
        }
    }))
    .unwrap_or(CoreHostError::InternalPanic as i32)
}

unsafe extern "C" fn host_trip_process_gate(_ctx: *mut c_void) {
    // Called from fiber and hook fault paths. Only publish atomics here.
    let _ = std::panic::catch_unwind(trampolines::trip_shim_gate);
}

unsafe extern "C" fn host_is_process_gate_tripped(_ctx: *mut c_void) -> u8 {
    std::panic::catch_unwind(|| u8::from(trampolines::is_shim_gate_tripped())).unwrap_or(1)
}

unsafe extern "C" fn host_is_shutdown_requested(_ctx: *mut c_void) -> u8 {
    std::panic::catch_unwind(|| {
        u8::from(
            SHUTDOWN_REQUESTED.load(Ordering::Acquire) || CORE_UNLOADING.load(Ordering::Acquire),
        )
    })
    .unwrap_or(1)
}

unsafe extern "C" fn host_scripthook_wait(_ctx: *mut c_void, ms: u32) {
    let _ = std::panic::catch_unwind(|| {
        let raw = SH_WAIT_FN.load(Ordering::Acquire);
        if raw != 0 {
            let wait_fn = unsafe {
                core::mem::transmute::<*const c_void, backlot_native::scripthook_rdr2::FnScriptWait>(
                    raw as *const c_void,
                )
            };
            unsafe { wait_fn(ms) };
        }
    });
}

// ---------------------------------------------------------------------------
// ScriptHookRDR2 Permanent Fiber Entry
// ---------------------------------------------------------------------------

unsafe extern "C" fn shim_scripthook_main() {
    let _ = std::panic::catch_unwind(|| {
        while !SHUTDOWN_REQUESTED.load(Ordering::Acquire) {
            if SHIM_PREPARE_UNLOAD_REQ.swap(false, Ordering::AcqRel) {
                let inst = CORE_INSTANCE_PTR.load(Ordering::Acquire);
                let prep = CORE_PREPARE_UNLOAD_FN.load(Ordering::Acquire);
                if inst != 0 && prep != 0 {
                    let f = core::mem::transmute::<usize, FnCorePrepareUnloadOnFiber>(prep);
                    f(inst as *mut c_void);
                    SHIM_PREPARE_UNLOAD_DONE.store(true, Ordering::Release);
                }
            } else if CORE_FIBER_TICK_ACTIVE.load(Ordering::Acquire)
                && !trampolines::is_shim_gate_tripped()
            {
                let inst = CORE_INSTANCE_PTR.load(Ordering::Acquire);
                let tick_fn = CORE_FIBER_TICK_FN.load(Ordering::Acquire);
                if inst != 0 && tick_fn != 0 {
                    let f = core::mem::transmute::<usize, FnCoreOnFiberTick>(tick_fn);
                    f(inst as *mut c_void, 0);
                }
            }
            let wait_raw = SH_WAIT_FN.load(Ordering::Acquire);
            if wait_raw != 0 {
                let wait_fn = core::mem::transmute::<
                    *const c_void,
                    backlot_native::scripthook_rdr2::FnScriptWait,
                >(wait_raw as *const c_void);
                wait_fn(0);
            } else {
                std::thread::sleep(Duration::from_millis(16));
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Loaded Core Lifecycle + Reload / Rollback
// ---------------------------------------------------------------------------

struct HostStorage {
    _game_root: Box<str>,
    _exe_name: Box<str>,
    _dll_path: Box<str>,
    _last_error: Box<str>,
    host: Box<BacklotCoreHostV1>,
}

struct LoadedCore {
    hmod: *mut c_void,
    temp_path: PathBuf,
    instance: *mut c_void,
    fn_on_fiber_tick: FnCoreOnFiberTick,
    fn_prepare_unload: FnCorePrepareUnloadOnFiber,
    fn_shutdown: FnCoreShutdown,
    generation: u32,
    _host_storage: HostStorage,
}

unsafe fn resolve_export<T: Copy>(hmod: *mut c_void, sym: &[u8]) -> Result<T, String> {
    let proc = GetProcAddress(hmod, sym.as_ptr());
    if proc.is_null() {
        let name = String::from_utf8_lossy(&sym[..sym.len().saturating_sub(1)]);
        return Err(format!(
            "missing required export `{name}` (GetLastError={})",
            GetLastError()
        ));
    }
    Ok(core::mem::transmute_copy::<*mut c_void, T>(&proc))
}

fn approved_host(
    path: Option<&Path>,
) -> Result<backlot_bridge::game_build::ApprovedBuild, &'static str> {
    use backlot_bridge::game_build;
    game_build::check(game_build::PROFILE, path.ok_or(game_build::REFUSAL)?)
}

#[cfg(test)]
#[path = "../../game_build_fixture.rs"]
mod game_build_fixture;

#[test]
fn bootstrap_and_reload_require_a_known_game_build() {
    let root = std::env::temp_dir().join(format!("backlot_shim_unknown_{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let exe = root.join("RDR2.exe");
    std::fs::write(&exe, game_build_fixture::image()).unwrap();
    assert!(approved_host(Some(&exe)).is_err());
    assert!(approved_host(None).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

fn load_and_init_core(
    temp_path: &Path,
    sup: &ShimSupervisorCtx,
    game_root_str: &str,
    exe_name: &str,
    generation: u32,
    last_error: Option<&str>,
) -> Result<LoadedCore, String> {
    // Both the candidate and rollback paths pass here before LoadLibraryW.
    let _build = approved_host(std::env::current_exe().ok().as_deref()).inspect_err(|_| {
        trampolines::trip_shim_gate();
    })?;
    let wide = to_wide_null(temp_path.as_os_str());
    let hmod = unsafe { LoadLibraryW(wide.as_ptr()) };
    if hmod.is_null() {
        let err = unsafe { GetLastError() };
        return Err(format!(
            "LoadLibraryW(`{}`) failed (Win32 error {err})",
            temp_path.display()
        ));
    }

    let result = (|| -> Result<LoadedCore, String> {
        let fn_abi: FnCoreAbiVersion = unsafe { resolve_export(hmod, SYM_CORE_ABI_VERSION)? };
        let fn_init: FnCoreInit = unsafe { resolve_export(hmod, SYM_CORE_INIT)? };
        let fn_on_fiber_tick: FnCoreOnFiberTick =
            unsafe { resolve_export(hmod, SYM_CORE_ON_FIBER_TICK)? };
        let fn_prepare_unload: FnCorePrepareUnloadOnFiber =
            unsafe { resolve_export(hmod, SYM_CORE_PREPARE_UNLOAD_ON_FIBER)? };
        let fn_shutdown: FnCoreShutdown = unsafe { resolve_export(hmod, SYM_CORE_SHUTDOWN)? };

        let core_abi = std::panic::catch_unwind(|| unsafe { fn_abi() }).unwrap_or(0);
        if core_abi != BACKLOT_CORE_ABI_VERSION {
            return Err(format!(
                "BacklotCore.dll ABI mismatch: core={core_abi}, shim={BACKLOT_CORE_ABI_VERSION}"
            ));
        }

        let game_root_box: Box<str> = game_root_str.into();
        let exe_name_box: Box<str> = exe_name.into();
        let dll_box: Box<str> = temp_path.to_string_lossy().into_owned().into_boxed_str();
        let err_box: Box<str> = last_error.unwrap_or("").into();
        let flags = if sup.scripthook_mode.load(Ordering::Acquire) {
            HOST_FLAG_SCRIPTHOOK_FIBER
        } else {
            0
        };
        let host = Box::new(BacklotCoreHostV1 {
            abi_version: BACKLOT_CORE_ABI_VERSION,
            struct_size: core::mem::size_of::<BacklotCoreHostV1>() as u32,
            core_generation: generation,
            flags,
            host_ctx: (sup as *const ShimSupervisorCtx).cast_mut().cast::<c_void>(),
            game_root_utf8: game_root_box.as_ptr(),
            game_root_len: game_root_box.len(),
            exe_name_utf8: exe_name_box.as_ptr(),
            exe_name_len: exe_name_box.len(),
            core_dll_path_utf8: dll_box.as_ptr(),
            core_dll_path_len: dll_box.len(),
            last_reload_error_utf8: err_box.as_ptr(),
            last_reload_error_len: err_box.len(),
            loaded_unix_ms: now_unix_ms(),
            attach_detour: host_attach_detour,
            detach_detour: host_detach_detour,
            get_detour_target: host_get_detour_target,
            attach_wndproc: host_attach_wndproc,
            attach_veh: host_attach_veh,
            request_reload: host_request_reload,
            trip_process_gate: host_trip_process_gate,
            is_process_gate_tripped: host_is_process_gate_tripped,
            is_shutdown_requested: host_is_shutdown_requested,
            scripthook_wait: host_scripthook_wait,
        });
        let host_storage = HostStorage {
            _game_root: game_root_box,
            _exe_name: exe_name_box,
            _dll_path: dll_box,
            _last_error: err_box,
            host,
        };

        let host_ptr: *const BacklotCoreHostV1 = &*host_storage.host;
        let instance = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            fn_init(host_ptr)
        }))
        .map_err(|_| "panic inside backlot_core_init".to_string())?;
        if instance.is_null() {
            return Err("backlot_core_init returned null (failed closed or gate blocked)".into());
        }

        CORE_INSTANCE_PTR.store(instance as usize, Ordering::Release);
        CORE_FIBER_TICK_FN.store(fn_on_fiber_tick as usize, Ordering::Release);
        CORE_PREPARE_UNLOAD_FN.store(fn_prepare_unload as usize, Ordering::Release);
        SHIM_PREPARE_UNLOAD_REQ.store(false, Ordering::Release);
        SHIM_PREPARE_UNLOAD_DONE.store(false, Ordering::Release);
        CORE_FIBER_TICK_ACTIVE.store(true, Ordering::Release);

        Ok(LoadedCore {
            hmod,
            temp_path: temp_path.to_path_buf(),
            instance,
            fn_on_fiber_tick,
            fn_prepare_unload,
            fn_shutdown,
            generation,
            _host_storage: host_storage,
        })
    })();

    if result.is_err() {
        unsafe {
            let _ = FreeLibrary(hmod);
        }
    }
    result
}

// Keep ownership of the active DLL's host vtable until all its callers drain.
fn take_after_drain<T, E>(
    current: &mut Option<T>,
    drain: impl FnOnce() -> Result<u64, E>,
) -> Result<(T, u64), E> {
    let elapsed = drain()?;
    Ok((current.take().expect("active core during drain"), elapsed))
}

#[test]
fn failed_drain_keeps_the_same_host_storage_until_retry() {
    let mut current = Some(Box::new(7u32));
    let original = current.as_deref().map(core::ptr::from_ref);
    assert_eq!(take_after_drain(&mut current, || Err("busy")), Err("busy"));
    assert_eq!(current.as_deref().map(core::ptr::from_ref), original);
    let (owned, _) = take_after_drain(&mut current, || Ok::<_, &str>(1)).unwrap();
    assert_eq!(Some(core::ptr::from_ref(&*owned)), original);
    assert!(current.is_none());
}

fn preparation_result(
    callback: Result<bool, &'static str>,
    core_status: Option<u8>,
    warn: impl FnOnce(&str),
) -> Result<(), String> {
    match (callback, core_status) {
        (Ok(false), _) => return Err("ScriptHookRDR2 prepare_unload TimedOut after 1500ms".into()),
        (Ok(true), Some(preparation::TIMED_OUT)) => {
            return Err("core prepare_unload TimedOut waiting for script fiber".into());
        }
        (Err(reason), _) => warn(reason),
        // Earlier ABI v1 cores have only the void preparation callback.
        (_, None | Some(preparation::PREPARED | preparation::NOT_NEEDED)) => {}
        (_, Some(preparation::GATE_TRIPPED)) => warn("core prepare_unload SkippedGateTripped"),
        (_, Some(preparation::RESTORE_FAILED)) => {
            warn("core prepare_unload Failed: restoration incomplete")
        }
        (_, Some(_)) => warn("core prepare_unload Failed: missing or invalid acknowledgment"),
    }
    Ok(())
}

#[test]
fn preparation_timeout_fails_unload() {
    for (callback, status, abort, warning) in [
        (Ok(false), None, true, false),
        (Ok(false), Some(preparation::PREPARED), true, false),
        (Ok(true), Some(preparation::TIMED_OUT), true, false),
        (Ok(true), None, false, false),
        (Ok(true), Some(preparation::PREPARED), false, false),
        (Ok(true), Some(preparation::NOT_NEEDED), false, false),
        (Ok(true), Some(preparation::GATE_TRIPPED), false, true),
        (Ok(true), Some(preparation::RESTORE_FAILED), false, true),
        (Ok(true), Some(preparation::PENDING), false, true),
        (Ok(true), Some(255), false, true),
        (Err("panic"), None, false, true),
    ] {
        let mut warned = false;
        let result = preparation_result(callback, status, |_| warned = true);
        let mut state = ShimStateMachine::new("core.dll".into());
        assert_eq!(reload_after_unload(&mut state, result), !abort);
        assert_eq!(state.last_reload_error.is_some(), abort);
        assert_eq!(warned, warning);
        if abort {
            assert!(state.last_reload_error.unwrap().contains("TimedOut"));
        }
    }
}

fn unload_core(current: &mut Option<LoadedCore>, sup: &ShimSupervisorCtx) -> Result<(), String> {
    let Some(loaded) = current.as_ref() else {
        return Ok(());
    };
    let gen = loaded.generation;
    CORE_UNLOADING.store(true, Ordering::Release);
    CORE_FIBER_TICK_ACTIVE.store(false, Ordering::Release);

    let callback = if sup.scripthook_mode.load(Ordering::Acquire) {
        SHIM_PREPARE_UNLOAD_DONE.store(false, Ordering::Release);
        SHIM_PREPARE_UNLOAD_REQ.store(true, Ordering::Release);
        for _ in 0..75 {
            if SHIM_PREPARE_UNLOAD_DONE.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        SHIM_PREPARE_UNLOAD_REQ.store(false, Ordering::Release);
        Ok(SHIM_PREPARE_UNLOAD_DONE.load(Ordering::Acquire))
    } else {
        SHIM_PREPARE_UNLOAD_REQ.store(true, Ordering::Release);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            (loaded.fn_prepare_unload)(loaded.instance);
        }));
        SHIM_PREPARE_UNLOAD_REQ.store(false, Ordering::Release);
        result.map(|()| true).map_err(|_| "prepare_unload panicked")
    };
    // Finalize arming on the supervisor before draining, even if the fiber never replied.
    let status = unsafe {
        resolve_export::<FnCorePreparationStatus>(loaded.hmod, SYM_CORE_PREPARATION_STATUS)
            .ok()
            .map(|finalize| finalize(loaded.instance))
    };
    let preparation = preparation_result(callback, status, |warning| {
        append_shim_log(
            &sup.log_path,
            "WARN",
            gen,
            "unload",
            warning,
            DEFAULT_SHIM_LOG_MAX_BYTES,
        );
    });
    if let Err(error) = &preparation {
        // TODO: Keep the generation and host storage mapped until any in-flight
        // ScriptHook preparation returns. For now retain the existing detach policy.
        append_shim_log(
            &sup.log_path,
            "ERROR",
            gen,
            "unload",
            error,
            DEFAULT_SHIM_LOG_MAX_BYTES,
        );
    }

    let loaded = match take_after_drain(current, || {
        trampolines::detach_all_and_drain(Duration::from_millis(500))
    }) {
        Ok((loaded, drain_ms)) => {
            append_shim_log(
                &sup.log_path,
                "INFO",
                gen,
                "drain",
                &format!("all 13 forwarding trampoline slots drained cleanly in {drain_ms}ms"),
                DEFAULT_SHIM_LOG_MAX_BYTES,
            );
            loaded
        }
        Err(stalled) => {
            let msg = format!(
                "aborted FreeLibrary: trampoline slot(s) [{}] still in flight after 500ms drain timeout",
                stalled.join(", ")
            );
            append_shim_log(
                &sup.log_path,
                "ERROR",
                gen,
                "drain",
                &msg,
                DEFAULT_SHIM_LOG_MAX_BYTES,
            );
            return Err(msg);
        }
    };

    CORE_INSTANCE_PTR.store(0, Ordering::Release);
    CORE_FIBER_TICK_FN.store(0, Ordering::Release);
    CORE_PREPARE_UNLOAD_FN.store(0, Ordering::Release);

    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        (loaded.fn_shutdown)(loaded.instance);
    }))
    .is_err()
    {
        append_shim_log(
            &sup.log_path,
            "ERROR",
            gen,
            "shutdown",
            "core shutdown panicked",
            DEFAULT_SHIM_LOG_MAX_BYTES,
        );
    }
    CORE_UNLOADING.store(false, Ordering::Release);

    let freed = unsafe { FreeLibrary(loaded.hmod) } != 0;
    if !freed {
        let err = unsafe { GetLastError() };
        let msg = format!(
            "FreeLibrary(`{}`) returned false (Win32 error {err})",
            loaded.temp_path.display()
        );
        append_shim_log(
            &sup.log_path,
            "ERROR",
            gen,
            "unload",
            &msg,
            DEFAULT_SHIM_LOG_MAX_BYTES,
        );
        return Err(msg);
    }

    let wide = to_wide_null(loaded.temp_path.as_os_str());
    let still_mapped = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if !still_mapped.is_null() {
        let msg = format!(
            "ModuleStillLoadedAfterFreeLibrary: `{}` remains mapped (refcount leak); leaving temp DLL on disk",
            loaded.temp_path.display()
        );
        append_shim_log(
            &sup.log_path,
            "ERROR",
            gen,
            "unload",
            &msg,
            DEFAULT_SHIM_LOG_MAX_BYTES,
        );
        return Err(msg);
    }

    let _ = &loaded.fn_on_fiber_tick;
    preparation
}

fn reload_after_unload(state: &mut ShimStateMachine, unload: Result<(), String>) -> bool {
    if let Err(error) = unload {
        state.last_reload_error = Some(error);
        return false;
    }
    true
}

fn is_reload_hotkey_pressed() -> bool {
    unsafe {
        GetAsyncKeyState(VK_CONTROL) < 0
            && GetAsyncKeyState(VK_SHIFT) < 0
            && GetAsyncKeyState(VK_F11) < 0
    }
}

fn perform_reload(
    current: &mut Option<LoadedCore>,
    source_dll: &Path,
    sup: &ShimSupervisorCtx,
    tmp_dir: &Path,
    game_root_str: &str,
    exe_name: &str,
) {
    if trampolines::is_shim_gate_tripped() {
        return;
    }

    let Ok(_build) = approved_host(std::env::current_exe().ok().as_deref()) else {
        trampolines::trip_shim_gate();
        append_shim_log(
            &sup.log_path,
            "ERROR",
            0,
            "reload",
            backlot_bridge::game_build::REFUSAL,
            DEFAULT_SHIM_LOG_MAX_BYTES,
        );
        return;
    };
    let fp: Option<FileFingerprint>;
    let stage_id: u32;
    let next_gen: u32;
    {
        let sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(reason) = sm.check_crash_loop_guard(source_dll) {
            append_shim_log(
                &sup.log_path,
                "WARN",
                sm.generation,
                "reload",
                &reason,
                DEFAULT_SHIM_LOG_MAX_BYTES,
            );
            return;
        }
        fp = FileFingerprint::from_path(source_dll);
    }

    // Validate source PE BEFORE tearing down the healthy running core.
    if let Err(err) = validate_pe_dll_file(source_dll) {
        let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
        let gen = sm.generation;
        sm.record_load_failure(err.clone(), fp);
        append_shim_log(
            &sup.log_path,
            "ERROR",
            gen,
            "preflight",
            &format!("refusing reload before unload: {err}"),
            DEFAULT_SHIM_LOG_MAX_BYTES,
        );
        return;
    }

    {
        let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
        stage_id = sm.allocate_stage_id();
        next_gen = sm.generation.saturating_add(1);
    }

    let pid = std::process::id();
    let staged_path = match stage_temp_core_copy(source_dll, tmp_dir, pid, stage_id) {
        Ok(p) => p,
        Err(err) => {
            let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
            let gen = sm.generation;
            sm.record_load_failure(err.clone(), fp);
            append_shim_log(
                &sup.log_path,
                "ERROR",
                gen,
                "stage",
                &err,
                DEFAULT_SHIM_LOG_MAX_BYTES,
            );
            return;
        }
    };

    if current.is_some() {
        let unload = unload_core(current, sup);
        let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
        if !reload_after_unload(&mut sm, unload) {
            let _ = std::fs::remove_file(&staged_path);
            return;
        }
    }

    match load_and_init_core(&staged_path, sup, game_root_str, exe_name, next_gen, None) {
        Ok(loaded) => {
            let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
            sm.record_load_success(staged_path.clone(), source_dll.to_path_buf());
            let keep: Vec<&Path> = [
                sm.active_temp_dll.as_deref(),
                sm.previous_good_dll.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect();
            prune_stale_temp_dlls(tmp_dir, pid, &keep);
            append_shim_log(
                &sup.log_path,
                "INFO",
                sm.generation,
                "reload",
                &format!(
                    "loaded BacklotCore gen={} from `{}` (staged `{}`)",
                    sm.generation,
                    source_dll.display(),
                    staged_path.display()
                ),
                DEFAULT_SHIM_LOG_MAX_BYTES,
            );
            *current = Some(loaded);
        }
        Err(err) => {
            let _ = std::fs::remove_file(&staged_path);
            let rollback_path = {
                let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
                let gen = sm.generation;
                append_shim_log(
                    &sup.log_path,
                    "ERROR",
                    gen,
                    "reload",
                    &format!("load_and_init_core failed: {err}; attempting rollback"),
                    DEFAULT_SHIM_LOG_MAX_BYTES,
                );
                sm.record_load_failure(err.clone(), fp)
            };

            if let Some(rb_path) = rollback_path {
                if rb_path.is_file() {
                    let rb_gen = {
                        let sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
                        sm.generation.max(1)
                    };
                    match load_and_init_core(
                        &rb_path,
                        sup,
                        game_root_str,
                        exe_name,
                        rb_gen,
                        Some(&err),
                    ) {
                        Ok(rb_loaded) => {
                            let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
                            sm.record_rollback_restored(rb_path.clone(), err.clone());
                            append_shim_log(
                                &sup.log_path,
                                "WARN",
                                rb_gen,
                                "rollback",
                                &format!("rolled back cleanly to `{}`", rb_path.display()),
                                DEFAULT_SHIM_LOG_MAX_BYTES,
                            );
                            *current = Some(rb_loaded);
                        }
                        Err(rb_err) => {
                            append_shim_log(
                                &sup.log_path,
                                "ERROR",
                                rb_gen,
                                "rollback",
                                &format!("rollback load failed: {rb_err}"),
                                DEFAULT_SHIM_LOG_MAX_BYTES,
                            );
                        }
                    }
                }
            }
        }
    }
}

unsafe extern "system" fn backlot_bootstrap_thread(hinst_dll: *mut c_void) -> u32 {
    let _ = std::panic::catch_unwind(|| {
        let exe_path = std::env::current_exe().ok();
        let game_root = exe_path
            .as_deref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let exe_name = exe_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let paths = backlot_bridge::BacklotPaths::resolve(&game_root, None);
        let Ok(_build) = approved_host(exe_path.as_deref()) else {
            append_shim_log(
                &paths.logs_dir.join(SHIM_LOG_FILENAME),
                "ERROR",
                0,
                "bootstrap",
                backlot_bridge::game_build::REFUSAL,
                DEFAULT_SHIM_LOG_MAX_BYTES,
            );
            return;
        };
        let _ = paths.ensure_dirs();
        let tmp_dir = paths.user_dir.parent().unwrap_or(&paths.backlot_root).join("tmp");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let log_path = paths.logs_dir.join(SHIM_LOG_FILENAME);

        if !backlot_native::safety_gate::is_single_player_safe_to_hook() {
            append_shim_log(
                &log_path,
                "WARN",
                0,
                "bootstrap",
                "single-player gate blocked Backlot.asi shim bootstrap",
                DEFAULT_SHIM_LOG_MAX_BYTES,
            );
            return;
        }

        let asi_dir = current_module_dir(hinst_dll).unwrap_or_else(|| paths.backlot_root.clone());
        let candidate_primary = asi_dir.join("BacklotCore.dll");
        let default_source = if candidate_primary.is_file() {
            candidate_primary
        } else {
            paths.backlot_root.join("BacklotCore.dll")
        };

        let scripthook_loaded =
            if let Some(sh) = backlot_native::scripthook_rdr2::ScriptHookRdr2Exports::try_connect_loaded()
            {
                SH_UNREGISTER_FN.store(sh.script_unregister as usize, Ordering::Release);
                SH_WAIT_FN.store(sh.script_wait as usize, Ordering::Release);
                let hinst = if !hinst_dll.is_null() {
                    hinst_dll
                } else {
                    DLL_HINSTANCE.load(Ordering::Acquire) as *mut c_void
                };
                (sh.script_register)(hinst, shim_scripthook_main);
                true
            } else {
                false
            };

        let sup = SUPERVISOR_CTX.get_or_init(|| ShimSupervisorCtx {
            state: Mutex::new(ShimStateMachine::new(default_source.clone())),
            log_path: log_path.clone(),
            scripthook_mode: AtomicBool::new(scripthook_loaded),
        });

        append_shim_log(
            &log_path,
            "INFO",
            0,
            "bootstrap",
            &format!(
                "Backlot.asi permanent shim started (pid={}, scripthook={scripthook_loaded}, source=`{}`)",
                std::process::id(),
                default_source.display()
            ),
            DEFAULT_SHIM_LOG_MAX_BYTES,
        );

        let game_root_str = game_root.to_string_lossy().into_owned();
        let trigger_path = tmp_dir.join(RELOAD_TRIGGER_FILENAME);
        let _ = std::fs::remove_file(&trigger_path);

        let mut active_core: Option<LoadedCore> = None;
        if default_source.is_file() {
            perform_reload(
                &mut active_core,
                &default_source,
                sup,
                &tmp_dir,
                &game_root_str,
                &exe_name,
            );
        } else {
            append_shim_log(
                &log_path,
                "ERROR",
                0,
                "bootstrap",
                &format!(
                    "BacklotCore.dll not found at `{}`; waiting for trigger or Ctrl+Shift+F11",
                    default_source.display()
                ),
                DEFAULT_SHIM_LOG_MAX_BYTES,
            );
        }

        let mut prev_hotkey = false;
        while !SHUTDOWN_REQUESTED.load(Ordering::Acquire) {
            if !trampolines::is_shim_gate_tripped() {
                let hotkey = is_reload_hotkey_pressed();
                if hotkey && !prev_hotkey {
                    let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
                    let gen = sm.generation;
                    if sm.request_reload(None, now_unix_ms()).is_ok() {
                        append_shim_log(
                            &log_path,
                            "INFO",
                            gen,
                            "hotkey",
                            "Ctrl+Shift+F11 pressed; queued BacklotCore.dll hot-reload",
                            DEFAULT_SHIM_LOG_MAX_BYTES,
                        );
                    }
                }
                prev_hotkey = hotkey;

                if let Some(ov) = take_reload_trigger_file(&trigger_path) {
                    let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
                    let gen = sm.generation;
                    match sm.request_reload(ov.clone(), now_unix_ms()) {
                        Ok(()) => {
                            append_shim_log(
                                &log_path,
                                "INFO",
                                gen,
                                "trigger",
                                &format!("reload_core.trigger detected (override={ov:?})"),
                                DEFAULT_SHIM_LOG_MAX_BYTES,
                            );
                        }
                        Err(e) => {
                            append_shim_log(
                                &log_path,
                                "WARN",
                                gen,
                                "trigger",
                                &format!("ignored reload_core.trigger: {}", e.message()),
                                DEFAULT_SHIM_LOG_MAX_BYTES,
                            );
                        }
                    }
                }

                let pending = {
                    let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
                    sm.take_pending_reload()
                };
                if let Some(src) = pending {
                    perform_reload(
                        &mut active_core,
                        &src,
                        sup,
                        &tmp_dir,
                        &game_root_str,
                        &exe_name,
                    );
                }
            } else {
                let mut sm = sup.state.lock().unwrap_or_else(|p| p.into_inner());
                if !sm.gate_tripped {
                    sm.trip_gate();
                    append_shim_log(
                        &log_path,
                        "ERROR",
                        sm.generation,
                        "gate",
                        "safety gate permanently latched by core; trampolines set to pass-through and hot-reload disabled",
                        DEFAULT_SHIM_LOG_MAX_BYTES,
                    );
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        if let Some(generation) = active_core.as_ref().map(|loaded| loaded.generation) {
            if let Err(error) = unload_core(&mut active_core, sup) {
                append_shim_log(
                    &sup.log_path,
                    "ERROR",
                    generation,
                    "shutdown",
                    &error,
                    DEFAULT_SHIM_LOG_MAX_BYTES,
                );
                // No supervisor retry at process exit. A timed-out core can still
                // call the host, whose context lives in the permanent OnceLock.
                std::mem::forget(active_core);
                return;
            }
        }
        let pid = std::process::id();
        prune_stale_temp_dlls(&tmp_dir, pid, &[]);
    });
    0
}
