#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use backlot_bridge::hash_canonical_str;
use libloading::{Library, Symbol};
use thiserror::Error;

use crate::abi::{
    validate_plugin_abi, HostApiVTable, PluginInfo, SdkStatus, ABI_MAJOR, ABI_MINOR,
};

const MAX_INTERN_STR_LEN: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum NativeLoadError {
    #[error("failed to load dynamic library: {0}")]
    Library(#[from] libloading::Error),
    #[error("plugin ABI validation failed: {0:?}")]
    Abi(SdkStatus),
    #[error("plugin_query_info failed: {0:?}")]
    QueryFailed(SdkStatus),
    #[error("plugin_init returned non-Ok status: {0:?}")]
    InitFailed(SdkStatus),
}

#[derive(Debug)]
struct HostTrampolineState {
    intern_calls: AtomicU64,
    abort_calls: AtomicU64,
}

extern "C" fn host_intern_str(ctx: *mut c_void, ptr: *const u8, len: usize) -> u64 {
    catch_unwind(AssertUnwindSafe(|| {
        if ctx.is_null() || ptr.is_null() || len > MAX_INTERN_STR_LEN {
            return 0;
        }
        let state = unsafe { &*(ctx as *const HostTrampolineState) };
        state.intern_calls.fetch_add(1, Ordering::Relaxed);
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        match std::str::from_utf8(slice) {
            Ok(s) => hash_canonical_str(s),
            Err(_) => 0,
        }
    }))
    .unwrap_or(0)
}

extern "C" fn host_get_core_meter(
    _ctx: *mut c_void,
    actor_handle: u64,
    _meter_id: u32,
    out_val: *mut f32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if actor_handle == 0 || out_val.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        unsafe { out_val.write_unaligned(0.85) };
        SdkStatus::Ok as u32
    }))
    .unwrap_or(SdkStatus::InternalError as u32)
}

extern "C" fn host_queue_abort_scene(ctx: *mut c_void, scene_handle: u64) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if ctx.is_null() || scene_handle == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let state = unsafe { &*(ctx as *const HostTrampolineState) };
        state.abort_calls.fetch_add(1, Ordering::Relaxed);
        SdkStatus::Ok as u32
    }))
    .unwrap_or(SdkStatus::InternalError as u32)
}

extern "C" fn host_free_bytes(_ctx: *mut c_void, _ptr: *mut u8, _len: usize, _align: usize) {
    let _ = catch_unwind(AssertUnwindSafe(|| {}));
}

/// Ensures `Library` unloads BEFORE the host `vtable` and `state` it may reference.
struct LoadedLibGuard {
    lib: Library,
    _vtable: Box<HostApiVTable>,
    state: Box<HostTrampolineState>,
}

/// Metadata & runtime telemetry returned after dynamically loading and initializing
/// a compiled native C-ABI plugin (`.dylib` / `.so` / `.dll`).
#[derive(Debug, Clone)]
pub struct LoadedNativePluginSummary {
    pub name: String,
    pub plugin_id_hash: u64,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub struct_size: u32,
    pub intern_calls_during_init: u64,
}

/// Dynamically load a native C-ABI plugin binary, validate its two-way ABI handshake,
/// and invoke `plugin_init(&HostApiVTable)` against a real host trampoline.
pub fn load_and_verify_native_plugin(
    path: &Path,
) -> Result<LoadedNativePluginSummary, NativeLoadError> {
    let state = Box::new(HostTrampolineState {
        intern_calls: AtomicU64::new(0),
        abort_calls: AtomicU64::new(0),
    });
    let state_ptr = (&*state as *const HostTrampolineState) as *mut c_void;

    let vtable = Box::new(HostApiVTable {
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        struct_size: std::mem::size_of::<HostApiVTable>() as u32,
        host_ctx: state_ptr,
        intern_str: host_intern_str,
        get_core_meter: host_get_core_meter,
        queue_abort_scene: host_queue_abort_scene,
        free_bytes: host_free_bytes,
    });

    let lib = unsafe { Library::new(path)? };
    let guard = LoadedLibGuard {
        lib,
        _vtable: vtable,
        state,
    };

    type QueryInfoFn = unsafe extern "C" fn(*mut PluginInfo, usize) -> u32;
    type InitFn = unsafe extern "C" fn(*const HostApiVTable) -> u32;

    let query_info: Symbol<'_, QueryInfoFn> = unsafe { guard.lib.get(b"plugin_query_info\0")? };
    let init_fn: Symbol<'_, InitFn> = unsafe { guard.lib.get(b"plugin_init\0")? };

    let mut info = PluginInfo {
        abi_major: 0,
        abi_minor: 0,
        struct_size: 0,
        plugin_id_hash: 0,
        name_utf8: std::ptr::null(),
        name_len: 0,
    };
    let q_raw = unsafe { query_info(&mut info, std::mem::size_of::<PluginInfo>()) };
    let q_status = SdkStatus::from_u32(q_raw).unwrap_or(SdkStatus::InternalError);
    if q_status != SdkStatus::Ok {
        return Err(NativeLoadError::QueryFailed(q_status));
    }
    validate_plugin_abi(&info).map_err(NativeLoadError::Abi)?;

    let name = if !info.name_utf8.is_null() && info.name_len > 0 && info.name_len < 256 {
        let bytes = unsafe { std::slice::from_raw_parts(info.name_utf8, info.name_len) };
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        "<unnamed>".to_string()
    };

    let init_raw = unsafe { init_fn(&*guard._vtable) };
    let status = SdkStatus::from_u32(init_raw).unwrap_or(SdkStatus::InternalError);
    if status != SdkStatus::Ok {
        return Err(NativeLoadError::InitFailed(status));
    }

    Ok(LoadedNativePluginSummary {
        name,
        plugin_id_hash: info.plugin_id_hash,
        abi_major: info.abi_major,
        abi_minor: info.abi_minor,
        struct_size: info.struct_size,
        intern_calls_during_init: guard.state.intern_calls.load(Ordering::Relaxed),
    })
}
