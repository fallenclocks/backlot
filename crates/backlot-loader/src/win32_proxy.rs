#![allow(unsafe_code)]

use core::{
    ffi::c_void,
    sync::atomic::{AtomicBool, Ordering},
};
use std::{
    ffi::OsStr,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    sync::OnceLock,
};

use crate::{
    append_loader_log, discover_asi_modules, evaluate_single_player_gate, load_loader_config,
    resolve_log_path, LoaderConfig, FORBIDDEN_ANTICHEAT_PROBE_DLLS,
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
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
    fn GetModuleFileNameW(h_module: *mut c_void, lp_filename: *mut u16, n_size: u32) -> u32;
    fn GetSystemDirectoryW(lp_buffer: *mut u16, u_size: u32) -> u32;
    fn GetLastError() -> u32;
    fn Sleep(dw_milliseconds: u32);
}

unsafe fn check_win32_single_player_gate() -> crate::SinglePlayerGateVerdict {
    let mut detected = Vec::new();
    for &dll in FORBIDDEN_ANTICHEAT_PROBE_DLLS {
        let mut cbuf = [0u8; 64];
        if dll.len() < cbuf.len() {
            cbuf[..dll.len()].copy_from_slice(dll.as_bytes());
            cbuf[dll.len()] = 0;
            if !GetModuleHandleA(cbuf.as_ptr()).is_null() {
                detected.push(dll);
            }
        }
    }
    let args: Vec<String> = std::env::args().collect();
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    evaluate_single_player_gate(&detected, &arg_refs)
}

const DLL_PROCESS_ATTACH: u32 = 1;
const GET_MODULE_HANDLE_EX_FLAG_PIN: u32 = 0x0000_0001;
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;

static ATTACH_ONCE: AtomicBool = AtomicBool::new(false);
static REAL_VERSION_DLL: OnceLock<usize> = OnceLock::new();
static REAL_DINPUT8_DLL: OnceLock<usize> = OnceLock::new();

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(core::iter::once(0)).collect()
}

fn system_dll_handle(slot: &OnceLock<usize>, dll_name: &str) -> *mut c_void {
    let addr = *slot.get_or_init(|| {
        let mut buf = [0u16; 512];
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 || len >= buf.len() {
            return 0;
        }
        let sys_dir = std::ffi::OsString::from_wide(&buf[..len]);
        let full = PathBuf::from(sys_dir).join(dll_name);
        let wide = to_wide_null(full.as_os_str());
        unsafe { LoadLibraryW(wide.as_ptr()) as usize }
    });
    addr as *mut c_void
}

unsafe fn resolve_system_proc(
    slot: &OnceLock<usize>,
    dll_name: &str,
    proc_name: &[u8],
) -> *mut c_void {
    let h = system_dll_handle(slot, dll_name);
    if h.is_null() {
        core::ptr::null_mut()
    } else {
        GetProcAddress(h, proc_name.as_ptr())
    }
}

/// Loader-lock-safe Windows `DllMain` for `backlot_loader.dll` (`version.dll` / `dinput8.dll`).
///
/// # Safety
/// Invoked by the Windows PE loader.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllMain(
    hinst_dll: *mut c_void,
    fdw_reason: u32,
    _lpv_reserved: *mut c_void,
) -> i32 {
    if fdw_reason == DLL_PROCESS_ATTACH {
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
                let th = CreateThread(
                    core::ptr::null_mut(),
                    0,
                    loader_bootstrap_thread,
                    hinst_dll,
                    0,
                    core::ptr::null_mut(),
                );
                if !th.is_null() {
                    let _ = CloseHandle(th);
                }
            }
        }
    }
    1
}

unsafe extern "system" fn loader_bootstrap_thread(hinst_dll: *mut c_void) -> u32 {
    let _ = std::panic::catch_unwind(|| {
        let mut buf = [0u16; 1024];
        let len = GetModuleFileNameW(hinst_dll, buf.as_mut_ptr(), buf.len() as u32) as usize;
        if len == 0 || len >= buf.len() {
            return;
        }
        let dll_path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
        let Some(root_dir) = dll_path.parent() else {
            return;
        };

        // Host eligibility is independent of optional loader configuration.
        let Ok(_build) = crate::game_build::current() else {
            let log = resolve_log_path(root_dir, &LoaderConfig::default());
            append_loader_log(log.as_deref(), "ERROR", crate::game_build::REFUSAL);
            return;
        };
        let cfg_path = root_dir.join("BacklotLoader.toml");
        let (cfg, cfg_note) = match load_loader_config(&cfg_path) {
            Ok(c) => (
                c,
                if cfg_path.is_file() {
                    "loaded BacklotLoader.toml".to_string()
                } else {
                    "BacklotLoader.toml absent; using defaults".to_string()
                },
            ),
            Err(err) => (
                LoaderConfig::default(),
                format!("failed to parse BacklotLoader.toml ({err}); using defaults"),
            ),
        };
        let log_path = resolve_log_path(root_dir, &cfg);
        let log_ref = log_path.as_deref();
        append_loader_log(
            log_ref,
            "INFO",
            &format!(
                "BacklotLoader starting (dll={}, root={}, {})",
                dll_path.display(),
                root_dir.display(),
                cfg_note
            ),
        );

        if !cfg.enabled {
            append_loader_log(log_ref, "INFO", "loader disabled in BacklotLoader.toml; exiting");
            return;
        }

        if cfg.require_single_player_gate {
            if cfg.gate_settle_delay_ms > 0 {
                let delay_ms = u32::try_from(cfg.gate_settle_delay_ms.min(15_000)).unwrap_or(15_000);
                append_loader_log(
                    log_ref,
                    "INFO",
                    &format!("waiting {delay_ms}ms for anti-cheat settle before single-player gate"),
                );
                Sleep(delay_ms);
            }
            let verdict = check_win32_single_player_gate();
            if !verdict.allowed {
                append_loader_log(
                    log_ref,
                    "WARN",
                    verdict
                        .reason
                        .as_deref()
                        .unwrap_or("single-player gate blocked loading"),
                );
                return;
            }
            append_loader_log(log_ref, "INFO", "single-player gate passed");
        } else {
            append_loader_log(log_ref, "WARN", "single-player gate disabled in config");
        }

        if cfg.safe_mode || crate::is_safe_mode_sentinel_active(root_dir) {
            append_loader_log(
                log_ref,
                "WARN",
                "Backlot Safe Mode active: only loading core Backlot*.asi modules",
            );
        }

        match discover_asi_modules(root_dir, &cfg) {
            Ok(modules) => {
                append_loader_log(
                    log_ref,
                    "INFO",
                    &format!("discovered {} .asi module(s)", modules.len()),
                );
                for asi_path in modules {
                    if cfg.require_single_player_gate {
                        let pre_load = check_win32_single_player_gate();
                        if !pre_load.allowed {
                            append_loader_log(
                                log_ref,
                                "ERROR",
                                pre_load
                                    .reason
                                    .as_deref()
                                    .unwrap_or("anti-cheat detected before LoadLibraryW; aborting"),
                            );
                            return;
                        }
                    }
                    let wide = to_wide_null(asi_path.as_os_str());
                    let handle = LoadLibraryW(wide.as_ptr());
                    if handle.is_null() {
                        let err = GetLastError();
                        append_loader_log(
                            log_ref,
                            "ERROR",
                            &format!(
                                "LoadLibraryW failed for {} (GetLastError={err})",
                                asi_path.display()
                            ),
                        );
                    } else {
                        append_loader_log(
                            log_ref,
                            "INFO",
                            &format!(
                                "loaded {} (handle=0x{:x})",
                                asi_path.display(),
                                handle as usize
                            ),
                        );
                    }
                }
            }
            Err(err) => {
                append_loader_log(
                    log_ref,
                    "ERROR",
                    &format!("discover_asi_modules failed: {err}"),
                );
            }
        }
    });
    0
}

// --- Lazy-forwarded System32\version.dll exports ---

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoSizeA` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoSizeA(
    lptstr_filename: *const u8,
    lpdw_handle: *mut u32,
) -> u32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"GetFileVersionInfoSizeA\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(*const u8, *mut u32) -> u32 = core::mem::transmute(p);
    f(lptstr_filename, lpdw_handle)
}

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoSizeW` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoSizeW(
    lptstr_filename: *const u16,
    lpdw_handle: *mut u32,
) -> u32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"GetFileVersionInfoSizeW\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(*const u16, *mut u32) -> u32 = core::mem::transmute(p);
    f(lptstr_filename, lpdw_handle)
}

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoA` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoA(
    lptstr_filename: *const u8,
    dw_handle: u32,
    dw_len: u32,
    lp_data: *mut c_void,
) -> i32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"GetFileVersionInfoA\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(*const u8, u32, u32, *mut c_void) -> i32 =
        core::mem::transmute(p);
    f(lptstr_filename, dw_handle, dw_len, lp_data)
}

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoW` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoW(
    lptstr_filename: *const u16,
    dw_handle: u32,
    dw_len: u32,
    lp_data: *mut c_void,
) -> i32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"GetFileVersionInfoW\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(*const u16, u32, u32, *mut c_void) -> i32 =
        core::mem::transmute(p);
    f(lptstr_filename, dw_handle, dw_len, lp_data)
}

/// # Safety
/// Caller must uphold the Win32 `VerQueryValueA` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn VerQueryValueA(
    p_block: *const c_void,
    lp_sub_block: *const u8,
    lplp_buffer: *mut *mut c_void,
    pu_len: *mut u32,
) -> i32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"VerQueryValueA\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(*const c_void, *const u8, *mut *mut c_void, *mut u32) -> i32 =
        core::mem::transmute(p);
    f(p_block, lp_sub_block, lplp_buffer, pu_len)
}

/// # Safety
/// Caller must uphold the Win32 `VerQueryValueW` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn VerQueryValueW(
    p_block: *const c_void,
    lp_sub_block: *const u16,
    lplp_buffer: *mut *mut c_void,
    pu_len: *mut u32,
) -> i32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"VerQueryValueW\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(*const c_void, *const u16, *mut *mut c_void, *mut u32) -> i32 =
        core::mem::transmute(p);
    f(p_block, lp_sub_block, lplp_buffer, pu_len)
}

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoExA` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoExA(
    dw_flags: u32,
    lpwstr_filename: *const u8,
    dw_handle: u32,
    dw_len: u32,
    lp_data: *mut c_void,
) -> i32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"GetFileVersionInfoExA\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(u32, *const u8, u32, u32, *mut c_void) -> i32 =
        core::mem::transmute(p);
    f(dw_flags, lpwstr_filename, dw_handle, dw_len, lp_data)
}

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoExW` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoExW(
    dw_flags: u32,
    lpwstr_filename: *const u16,
    dw_handle: u32,
    dw_len: u32,
    lp_data: *mut c_void,
) -> i32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"GetFileVersionInfoExW\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(u32, *const u16, u32, u32, *mut c_void) -> i32 =
        core::mem::transmute(p);
    f(dw_flags, lpwstr_filename, dw_handle, dw_len, lp_data)
}

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoSizeExA` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoSizeExA(
    dw_flags: u32,
    lpwstr_filename: *const u8,
    lpdw_handle: *mut u32,
) -> u32 {
    let p = resolve_system_proc(
        &REAL_VERSION_DLL,
        "version.dll",
        b"GetFileVersionInfoSizeExA\0",
    );
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(u32, *const u8, *mut u32) -> u32 = core::mem::transmute(p);
    f(dw_flags, lpwstr_filename, lpdw_handle)
}

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoSizeExW` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoSizeExW(
    dw_flags: u32,
    lpwstr_filename: *const u16,
    lpdw_handle: *mut u32,
) -> u32 {
    let p = resolve_system_proc(
        &REAL_VERSION_DLL,
        "version.dll",
        b"GetFileVersionInfoSizeExW\0",
    );
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(u32, *const u16, *mut u32) -> u32 = core::mem::transmute(p);
    f(dw_flags, lpwstr_filename, lpdw_handle)
}

/// # Safety
/// Caller must uphold the Win32 `GetFileVersionInfoByHandle` handle and pointer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn GetFileVersionInfoByHandle(
    dw_flags: u32,
    h_file: *mut c_void,
    lplp_data: *mut *mut c_void,
    pdw_len: *mut u32,
) -> i32 {
    let p = resolve_system_proc(
        &REAL_VERSION_DLL,
        "version.dll",
        b"GetFileVersionInfoByHandle\0",
    );
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(u32, *mut c_void, *mut *mut c_void, *mut u32) -> i32 =
        core::mem::transmute(p);
    f(dw_flags, h_file, lplp_data, pdw_len)
}

/// # Safety
/// Caller must uphold the Win32 `VerFindFileA` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case, clippy::too_many_arguments)]
pub unsafe extern "system" fn VerFindFileA(
    u_flags: u32,
    sz_file_name: *const u8,
    sz_win_dir: *const u8,
    sz_app_dir: *const u8,
    sz_cur_dir: *mut u8,
    pu_cur_dir_len: *mut u32,
    sz_dest_dir: *mut u8,
    pu_dest_dir_len: *mut u32,
) -> u32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"VerFindFileA\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(
        u32,
        *const u8,
        *const u8,
        *const u8,
        *mut u8,
        *mut u32,
        *mut u8,
        *mut u32,
    ) -> u32 = core::mem::transmute(p);
    f(
        u_flags,
        sz_file_name,
        sz_win_dir,
        sz_app_dir,
        sz_cur_dir,
        pu_cur_dir_len,
        sz_dest_dir,
        pu_dest_dir_len,
    )
}

/// # Safety
/// Caller must uphold the Win32 `VerFindFileW` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case, clippy::too_many_arguments)]
pub unsafe extern "system" fn VerFindFileW(
    u_flags: u32,
    sz_file_name: *const u16,
    sz_win_dir: *const u16,
    sz_app_dir: *const u16,
    sz_cur_dir: *mut u16,
    pu_cur_dir_len: *mut u32,
    sz_dest_dir: *mut u16,
    pu_dest_dir_len: *mut u32,
) -> u32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"VerFindFileW\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(
        u32,
        *const u16,
        *const u16,
        *const u16,
        *mut u16,
        *mut u32,
        *mut u16,
        *mut u32,
    ) -> u32 = core::mem::transmute(p);
    f(
        u_flags,
        sz_file_name,
        sz_win_dir,
        sz_app_dir,
        sz_cur_dir,
        pu_cur_dir_len,
        sz_dest_dir,
        pu_dest_dir_len,
    )
}

/// # Safety
/// Caller must uphold the Win32 `VerInstallFileA` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case, clippy::too_many_arguments)]
pub unsafe extern "system" fn VerInstallFileA(
    u_flags: u32,
    sz_src_file_name: *const u8,
    sz_dest_file_name: *const u8,
    sz_src_dir: *const u8,
    sz_dest_dir: *const u8,
    sz_cur_dir: *const u8,
    sz_tmp_file: *mut u8,
    pu_tmp_file_len: *mut u32,
) -> u32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"VerInstallFileA\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(
        u32,
        *const u8,
        *const u8,
        *const u8,
        *const u8,
        *const u8,
        *mut u8,
        *mut u32,
    ) -> u32 = core::mem::transmute(p);
    f(
        u_flags,
        sz_src_file_name,
        sz_dest_file_name,
        sz_src_dir,
        sz_dest_dir,
        sz_cur_dir,
        sz_tmp_file,
        pu_tmp_file_len,
    )
}

/// # Safety
/// Caller must uphold the Win32 `VerInstallFileW` pointer and buffer contract.
#[no_mangle]
#[allow(non_snake_case, clippy::too_many_arguments)]
pub unsafe extern "system" fn VerInstallFileW(
    u_flags: u32,
    sz_src_file_name: *const u16,
    sz_dest_file_name: *const u16,
    sz_src_dir: *const u16,
    sz_dest_dir: *const u16,
    sz_cur_dir: *const u16,
    sz_tmp_file: *mut u16,
    pu_tmp_file_len: *mut u32,
) -> u32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"VerInstallFileW\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(
        u32,
        *const u16,
        *const u16,
        *const u16,
        *const u16,
        *const u16,
        *mut u16,
        *mut u32,
    ) -> u32 = core::mem::transmute(p);
    f(
        u_flags,
        sz_src_file_name,
        sz_dest_file_name,
        sz_src_dir,
        sz_dest_dir,
        sz_cur_dir,
        sz_tmp_file,
        pu_tmp_file_len,
    )
}

/// # Safety
/// Caller must uphold the Win32 `VerLanguageNameA` buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn VerLanguageNameA(
    w_lang: u32,
    sz_lang: *mut u8,
    cch_lang: u32,
) -> u32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"VerLanguageNameA\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(u32, *mut u8, u32) -> u32 = core::mem::transmute(p);
    f(w_lang, sz_lang, cch_lang)
}

/// # Safety
/// Caller must uphold the Win32 `VerLanguageNameW` buffer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn VerLanguageNameW(
    w_lang: u32,
    sz_lang: *mut u16,
    cch_lang: u32,
) -> u32 {
    let p = resolve_system_proc(&REAL_VERSION_DLL, "version.dll", b"VerLanguageNameW\0");
    if p.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(u32, *mut u16, u32) -> u32 = core::mem::transmute(p);
    f(w_lang, sz_lang, cch_lang)
}

// --- Lazy-forwarded System32\dinput8.dll export ---

/// # Safety
/// Caller must uphold the Win32 `DirectInput8Create` COM pointer contract.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DirectInput8Create(
    hinst: *mut c_void,
    dw_version: u32,
    riidltf: *const c_void,
    ppv_out: *mut *mut c_void,
    punk_outer: *mut c_void,
) -> i32 {
    let p = resolve_system_proc(&REAL_DINPUT8_DLL, "dinput8.dll", b"DirectInput8Create\0");
    if p.is_null() {
        return -2147467259; // E_FAIL
    }
    let f: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const c_void,
        *mut *mut c_void,
        *mut c_void,
    ) -> i32 = core::mem::transmute(p);
    f(hinst, dw_version, riidltf, ppv_out, punk_outer)
}
