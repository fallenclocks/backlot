#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    mem::ManuallyDrop,
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

use backlot_bridge::hash_canonical_str;
use libloading::{Library, Symbol};
use thiserror::Error;

use crate::{
    abi::{
        validate_plugin_abi, HostApiVTable, HudMeterDesc, PluginInfo, PromptDesc, RadialEntryDesc,
        SdkStatus, ABI_MAJOR, ABI_MINOR,
    },
    ui::{HudMeterEntry, InteractionPrompt, RadialMenuEntry, UiRegistry, MAX_UI_LABEL_LEN},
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
    plugin_id_hash: AtomicU64,
    ui: Mutex<UiRegistry>,
}

unsafe fn read_c_utf8(ptr: *const u8, len: usize, allow_empty: bool) -> Result<String, SdkStatus> {
    if len == 0 {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err(SdkStatus::InvalidHandle)
        };
    }
    if ptr.is_null() {
        return Err(SdkStatus::InvalidHandle);
    }
    if len > MAX_UI_LABEL_LEN {
        return Err(SdkStatus::BufferTooSmall);
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    std::str::from_utf8(slice)
        .map(str::to_owned)
        .map_err(|_| SdkStatus::InvalidHandle)
}

fn with_trampoline_ui<D: Copy>(
    ctx: *mut c_void,
    desc: *const D,
    f: impl FnOnce(&D, u64, &mut UiRegistry) -> SdkStatus,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if ctx.is_null() || desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let state_ptr = ctx as *const HostTrampolineState;
        if !state_ptr.is_aligned() {
            return SdkStatus::InvalidHandle as u32;
        }
        // SAFETY: `state_ptr` is non-null, aligned, and points to a live `HostTrampolineState`
        // owned by `LoadedLibGuard` for the entire lifetime of the loaded plugin library.
        let state = unsafe { &*state_ptr };
        // SAFETY: `desc` is non-null; `read_unaligned` avoids UB if a foreign caller passes
        // an under-aligned descriptor pointer.
        let desc_val = unsafe { std::ptr::read_unaligned(desc) };
        let plugin_id_hash = state.plugin_id_hash.load(Ordering::Acquire);
        let Ok(mut ui) = state.ui.lock() else {
            return SdkStatus::InternalError as u32;
        };
        f(&desc_val, plugin_id_hash, &mut ui) as u32
    }))
    .unwrap_or(SdkStatus::InternalError as u32)
}

unsafe extern "C" fn host_intern_str(ctx: *mut c_void, ptr: *const u8, len: usize) -> u64 {
    catch_unwind(AssertUnwindSafe(|| {
        if ctx.is_null() || ptr.is_null() || len > MAX_INTERN_STR_LEN {
            return 0;
        }
        let state_ptr = ctx as *const HostTrampolineState;
        if !state_ptr.is_aligned() {
            return 0;
        }
        let state = unsafe { &*state_ptr };
        state.intern_calls.fetch_add(1, Ordering::Relaxed);
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        match std::str::from_utf8(slice) {
            Ok(s) => hash_canonical_str(s),
            Err(_) => 0,
        }
    }))
    .unwrap_or(0)
}

unsafe extern "C" fn host_get_core_meter(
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

unsafe extern "C" fn host_queue_abort_scene(ctx: *mut c_void, scene_handle: u64) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if ctx.is_null() || scene_handle == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let state_ptr = ctx as *const HostTrampolineState;
        if !state_ptr.is_aligned() {
            return SdkStatus::InvalidHandle as u32;
        }
        let state = unsafe { &*state_ptr };
        state.abort_calls.fetch_add(1, Ordering::Relaxed);
        SdkStatus::Ok as u32
    }))
    .unwrap_or(SdkStatus::InternalError as u32)
}

unsafe extern "C" fn host_free_bytes(_ctx: *mut c_void, _ptr: *mut u8, _len: usize, _align: usize) {
    let _ = catch_unwind(AssertUnwindSafe(|| {}));
}

unsafe extern "C" fn host_register_prompt(ctx: *mut c_void, desc: *const PromptDesc) -> u32 {
    with_trampoline_ui(ctx, desc, |d, plugin_id_hash, ui| {
        let label = match unsafe { read_c_utf8(d.label_utf8, d.label_len, false) } {
            Ok(s) => s,
            Err(e) => return e,
        };
        let input_hint = match unsafe { read_c_utf8(d.input_hint_utf8, d.input_hint_len, true) } {
            Ok(s) => s,
            Err(e) => return e,
        };
        ui.register_prompt(InteractionPrompt {
            id_hash: d.id_hash,
            plugin_id_hash,
            scene_hash: d.scene_hash,
            label,
            input_hint,
            priority: d.priority,
        })
    })
}

unsafe extern "C" fn host_register_radial_entry(
    ctx: *mut c_void,
    desc: *const RadialEntryDesc,
) -> u32 {
    with_trampoline_ui(ctx, desc, |d, plugin_id_hash, ui| {
        let label = match unsafe { read_c_utf8(d.label_utf8, d.label_len, false) } {
            Ok(s) => s,
            Err(e) => return e,
        };
        ui.register_radial_entry(RadialMenuEntry {
            id_hash: d.id_hash,
            plugin_id_hash,
            category_hash: d.category_hash,
            action_hash: d.action_hash,
            label,
            priority: d.priority,
        })
    })
}

unsafe extern "C" fn host_set_hud_meter(ctx: *mut c_void, desc: *const HudMeterDesc) -> u32 {
    with_trampoline_ui(ctx, desc, |d, plugin_id_hash, ui| {
        let label = match unsafe { read_c_utf8(d.label_utf8, d.label_len, false) } {
            Ok(s) => s,
            Err(e) => return e,
        };
        ui.set_hud_meter(HudMeterEntry {
            id_hash: d.id_hash,
            plugin_id_hash,
            meter_key_hash: d.meter_key_hash,
            label,
            value_norm: d.value_norm,
            visible: d.visible != 0,
        })
    })
}

/// Ensures `Library` unloads BEFORE the host `vtable` and raw `state` it may reference.
/// Storing `state` as a raw pointer created via `Box::into_raw` avoids Stacked Borrows /
/// `noalias` invalidation when `HostApiVTable::host_ctx` aliases the same allocation.
struct LoadedLibGuard {
    lib: ManuallyDrop<Library>,
    vtable: Box<HostApiVTable>,
    state: *mut HostTrampolineState,
}

impl std::fmt::Debug for LoadedLibGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedLibGuard")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

// SAFETY: `LoadedLibGuard` exclusively owns the loaded `Library` (which is `Send`), the boxed
// `HostApiVTable` (whose fields are plain integers, `extern "C"` fn pointers, and `host_ctx`
// aliasing `self.state`), and the heap-allocated `HostTrampolineState` (whose fields are
// atomics and a `Mutex<UiRegistry>`, making it `Send + Sync`). Moving the guard across threads
// transfers sole ownership of all three together, and `Drop` unloads `lib` before freeing `state`.
unsafe impl Send for LoadedLibGuard {}

impl Drop for LoadedLibGuard {
    fn drop(&mut self) {
        // SAFETY: Unload the dynamic library FIRST so no plugin callback or destructor can
        // dereference `self.vtable` or `self.state` afterwards.
        unsafe {
            ManuallyDrop::drop(&mut self.lib);
        }
        // SAFETY: `self.state` was allocated via `Box::into_raw` in `load_native_plugin_retained`,
        // is exclusively owned by `self`, and `self.lib` has already been unloaded so no
        // outstanding trampoline pointers remain.
        if !self.state.is_null() {
            unsafe {
                drop(Box::from_raw(self.state));
            }
            self.state = std::ptr::null_mut();
        }
    }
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
    pub prompts_registered: usize,
    pub radial_entries_registered: usize,
    pub hud_meters_registered: usize,
}

/// Retained handle to a loaded native C-ABI plugin, keeping its dynamic library,
/// host vtable, and trampoline state alive until dropped.
#[derive(Debug)]
pub struct LoadedNativePlugin {
    summary: LoadedNativePluginSummary,
    _guard: LoadedLibGuard,
}

impl LoadedNativePlugin {
    pub fn summary(&self) -> &LoadedNativePluginSummary {
        &self.summary
    }
}

/// Dynamically load a native C-ABI plugin binary, validate its two-way ABI handshake,
/// invoke `plugin_init(&HostApiVTable)` against a real host trampoline, merge any
/// declaratively registered UI entries into `ui`, and retain the loaded library handle.
pub fn load_native_plugin_retained(
    path: &Path,
    ui: &mut UiRegistry,
) -> Result<LoadedNativePlugin, NativeLoadError> {
    let lib = unsafe { Library::new(path)? };

    let state_ptr = Box::into_raw(Box::new(HostTrampolineState {
        intern_calls: AtomicU64::new(0),
        abort_calls: AtomicU64::new(0),
        plugin_id_hash: AtomicU64::new(0),
        ui: Mutex::new(UiRegistry::default()),
    }));

    let vtable = Box::new(HostApiVTable {
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        struct_size: std::mem::size_of::<HostApiVTable>() as u32,
        host_ctx: state_ptr as *mut c_void,
        intern_str: host_intern_str,
        get_core_meter: host_get_core_meter,
        queue_abort_scene: host_queue_abort_scene,
        free_bytes: host_free_bytes,
        register_prompt: host_register_prompt,
        register_radial_entry: host_register_radial_entry,
        set_hud_meter: host_set_hud_meter,
    });

    let guard = LoadedLibGuard {
        lib: ManuallyDrop::new(lib),
        vtable,
        state: state_ptr,
    };

    type QueryInfoFn = unsafe extern "C" fn(*mut PluginInfo, usize) -> u32;
    type InitFn = unsafe extern "C" fn(*const HostApiVTable) -> u32;

    let summary = {
        let query_info: Symbol<'_, QueryInfoFn> =
            unsafe { guard.lib.get(b"plugin_query_info\0")? };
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
        // SAFETY: `guard.state` is a valid, aligned pointer to the live `HostTrampolineState`
        // owned by `guard` and accessed only through shared references + interior mutability.
        unsafe { &*guard.state }
            .plugin_id_hash
            .store(info.plugin_id_hash, Ordering::Release);

        let name = if !info.name_utf8.is_null() && info.name_len > 0 && info.name_len < 256 {
            let bytes = unsafe { std::slice::from_raw_parts(info.name_utf8, info.name_len) };
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            "<unnamed>".to_string()
        };

        let init_raw = unsafe { init_fn(&*guard.vtable) };
        let status = SdkStatus::from_u32(init_raw).unwrap_or(SdkStatus::InternalError);
        if status != SdkStatus::Ok {
            return Err(NativeLoadError::InitFailed(status));
        }

        let state_ref = unsafe { &*guard.state };
        let (prompts_registered, radial_entries_registered, hud_meters_registered) = {
            let mut staged = state_ref
                .ui
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let counts = (
                staged.prompts().len(),
                staged.radial_entries().len(),
                staged.hud_meters().len(),
            );
            ui.merge_from(std::mem::take(&mut *staged));
            counts
        };

        LoadedNativePluginSummary {
            name,
            plugin_id_hash: info.plugin_id_hash,
            abi_major: info.abi_major,
            abi_minor: info.abi_minor,
            struct_size: info.struct_size,
            intern_calls_during_init: state_ref.intern_calls.load(Ordering::Relaxed),
            prompts_registered,
            radial_entries_registered,
            hud_meters_registered,
        }
    };

    Ok(LoadedNativePlugin {
        summary,
        _guard: guard,
    })
}

/// Dynamically load a native C-ABI plugin binary, validate its two-way ABI handshake,
/// invoke `plugin_init(&HostApiVTable)` against a real host trampoline, and merge any
/// declaratively registered UI entries into `ui`. Unloads the library before returning.
pub fn load_native_plugin_with_ui(
    path: &Path,
    ui: &mut UiRegistry,
) -> Result<LoadedNativePluginSummary, NativeLoadError> {
    load_native_plugin_retained(path, ui).map(|plugin| plugin.summary)
}

/// Dynamically load a native C-ABI plugin binary, validate its two-way ABI handshake,
/// and invoke `plugin_init(&HostApiVTable)` against a real host trampoline.
pub fn load_and_verify_native_plugin(
    path: &Path,
) -> Result<LoadedNativePluginSummary, NativeLoadError> {
    let mut scratch = UiRegistry::default();
    load_native_plugin_with_ui(path, &mut scratch)
}
