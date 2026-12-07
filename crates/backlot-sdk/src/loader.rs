#![allow(unsafe_code)]

use std::{
    collections::BTreeMap,
    ffi::c_void,
    mem::ManuallyDrop,
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use backlot_bridge::{
    hash_canonical_str, BridgeOp, Capability, EntityHandle, GarmentSlotId, OpReport,
};
use backlot_menu::{
    HotkeyRegistration, HotkeyRegistry, KeyChord, KeyModifiers, MenuError, MenuHost, MenuItem,
    MenuTab, MenuValue,
};
use libloading::{Library, Symbol};
use thiserror::Error;

use crate::{
    abi::{
        unpack_opaque_handle, validate_plugin_abi, ActorQuerySnapshot, AppearanceSurfaceDesc,
        DirectTouchGrabDesc, DirectTouchImpulseDesc, HostApiVTable, HookEvent, HookKind,
        HookResult, HookVerdict, HotkeyDesc, HudMeterDesc, MenuItemDesc, MenuTabDesc,
        MicroSolveContext, MicroSolveHookDesc, MutableHookEvent, NativeHookFn, NativeMutableHookFn,
        NativePostIkFn, NativePreIkFn, NativeRpcFn, NativeSceneIntentFn, PlayClipDesc, PluginInfo,
        PreIkAlignmentHint, PromptDesc, RadialEntryDesc, SdkStatus, TriggerSceneDesc,
        XpbdTetherDesc, ABI_MAJOR, ABI_MINOR, PLAY_CLIP_FLAG_ADDITIVE_SET,
        PLAY_CLIP_FLAG_ADDITIVE_VAL, PLAY_CLIP_FLAG_LOOP_SET, PLAY_CLIP_FLAG_LOOP_VAL,
        XPBD_TETHER_FLAG_HAS_ROPE_SLOT, XPBD_TETHER_FLAG_UNILATERAL_SLACK,
    },
    hooks::{
        clip_ref_capability, AddressLookupTable, DeferredPluginAction, HookDispatchContext,
        HookDispatcher, HookQueryState, MAX_TRIGGER_SCENE_ACTORS,
    },
    rpc::{RpcRegistry, MAX_RPC_PAYLOAD_BYTES},
    ui::{HudMeterEntry, InteractionPrompt, RadialMenuEntry, UiRegistry, MAX_UI_LABEL_LEN},
};

const MAX_INTERN_STR_LEN: usize = 64 * 1024;
const MAX_HOOKS_PER_PLUGIN: usize = 64;
const MAX_CONFIG_KEY_LEN: usize = 1024;
const DEFAULT_CLIP_MASK_NAME: &str = "__backlot_direct_clip";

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

#[derive(Debug, Clone)]
struct NativeRegisteredHook {
    kind: HookKind,
    priority: i32,
    callback: NativeHookFn,
    user_ctx: usize,
}

#[derive(Debug, Clone)]
struct NativeRegisteredMutableHook {
    kind: HookKind,
    priority: i32,
    callback: NativeMutableHookFn,
    user_ctx: usize,
}

#[derive(Debug, Clone)]
struct NativeRegisteredMicroSolveHook {
    priority: i32,
    user_ctx: usize,
    on_scene_intent: Option<NativeSceneIntentFn>,
    on_pre_ik: Option<NativePreIkFn>,
    on_post_ik: Option<NativePostIkFn>,
}

#[derive(Debug)]
struct HostTrampolineState {
    intern_calls: AtomicU64,
    abort_calls: AtomicU64,
    plugin_id_hash: AtomicU64,
    alive: Arc<AtomicBool>,
    rpc: Arc<RpcRegistry>,
    ui: Mutex<UiRegistry>,
    menu: Mutex<MenuHost>,
    hooks: Mutex<Vec<NativeRegisteredHook>>,
    mutable_hooks: Mutex<Vec<NativeRegisteredMutableHook>>,
    micro_solve_hooks: Mutex<Vec<NativeRegisteredMicroSolveHook>>,
    empty_query_state: Arc<HookQueryState>,
    query_state: Mutex<Arc<HookQueryState>>,
    deferred_actions: Mutex<Vec<DeferredPluginAction>>,
    /// Ops refused at call time during the current hook ([`OpReport::unsupported_bits`]),
    /// handed to the dispatch context when the hook returns.
    refused_ops: AtomicU32,
    address_table: Mutex<Arc<AddressLookupTable>>,
    hotkeys: Mutex<HotkeyRegistry>,
    config: BTreeMap<String, String>,
}

unsafe fn read_c_utf8_bounded(
    ptr: *const u8,
    len: usize,
    max_len: usize,
    allow_empty: bool,
) -> Result<String, SdkStatus> {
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
    if len > max_len {
        return Err(SdkStatus::BufferTooSmall);
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    std::str::from_utf8(slice)
        .map(str::to_owned)
        .map_err(|_| SdkStatus::InvalidHandle)
}

unsafe fn read_c_utf8(ptr: *const u8, len: usize, allow_empty: bool) -> Result<String, SdkStatus> {
    read_c_utf8_bounded(ptr, len, MAX_UI_LABEL_LEN, allow_empty)
}

/// Whether the live backend supports `cap` for the hook that is running. Outside a hook
/// the plugin sees `empty_query_state`, where nothing is supported.
fn live_backend_supports(state: &HostTrampolineState, cap: Capability) -> Option<bool> {
    state.query_state.lock().ok().map(|qs| qs.supports(cap))
}

/// Records that a host function refused `op` at call time. Lock-free: one atomic OR.
fn note_refused_op(state: &HostTrampolineState, op: BridgeOp) {
    state
        .refused_ops
        .fetch_or(OpReport::unsupported(op).unsupported_bits(), Ordering::Relaxed);
}

fn with_trampoline_state<R: Copy>(
    ctx: *mut c_void,
    default_err: R,
    f: impl FnOnce(&HostTrampolineState) -> R,
) -> R {
    catch_unwind(AssertUnwindSafe(|| {
        if ctx.is_null() {
            return default_err;
        }
        let state_ptr = ctx as *const HostTrampolineState;
        if !state_ptr.is_aligned() {
            return default_err;
        }
        // SAFETY: `state_ptr` is non-null, aligned, and points to a live `HostTrampolineState`
        // owned by `LoadedLibGuard` for the entire lifetime of the loaded plugin library.
        let state = unsafe { &*state_ptr };
        if !state.alive.load(Ordering::Acquire) {
            return default_err;
        }
        f(state)
    }))
    .unwrap_or(default_err)
}

fn with_trampoline_ui<D: Copy>(
    ctx: *mut c_void,
    desc: *const D,
    f: impl FnOnce(&D, u64, &mut UiRegistry) -> SdkStatus,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        // SAFETY: `desc` is non-null; `read_unaligned` avoids UB if a foreign caller passes
        // an under-aligned descriptor pointer.
        let desc_val = unsafe { std::ptr::read_unaligned(desc) };
        let plugin_id_hash = state.plugin_id_hash.load(Ordering::Acquire);
        let Ok(mut ui) = state.ui.lock() else {
            return SdkStatus::InternalError as u32;
        };
        f(&desc_val, plugin_id_hash, &mut ui) as u32
    })
}

fn map_menu_err(err: MenuError) -> SdkStatus {
    match err {
        MenuError::CapacityExceeded => SdkStatus::BudgetExceeded,
        MenuError::NotFound => SdkStatus::NotFound,
        MenuError::InvalidId | MenuError::InvalidKind | MenuError::InvalidChoiceIndex => {
            SdkStatus::InvalidHandle
        }
    }
}

unsafe extern "C" fn host_intern_str(ctx: *mut c_void, ptr: *const u8, len: usize) -> u64 {
    with_trampoline_state(ctx, 0, |state| {
        if ptr.is_null() || len > MAX_INTERN_STR_LEN {
            return 0;
        }
        state.intern_calls.fetch_add(1, Ordering::Relaxed);
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        match std::str::from_utf8(slice) {
            Ok(s) => hash_canonical_str(s),
            Err(_) => 0,
        }
    })
}

unsafe extern "C" fn host_get_core_meter(
    ctx: *mut c_void,
    actor_handle: u64,
    meter_id: u32,
    out_val: *mut f32,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if actor_handle == 0 || out_val.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(qs) = state.query_state.lock() else {
            return SdkStatus::InternalError as u32;
        };
        let val = match meter_id {
            0 => qs.actors.get(&actor_handle).map(|snap| snap.health_norm),
            1 => qs.actors.get(&actor_handle).map(|snap| snap.stamina_norm),
            2 => qs.core_meters.get(&actor_handle).map(|m| m[0]),
            3 => qs.core_meters.get(&actor_handle).map(|m| m[1]),
            4 => qs.core_meters.get(&actor_handle).map(|m| m[2]),
            _ => None,
        };
        let Some(v) = val else {
            return SdkStatus::NotFound as u32;
        };
        unsafe { out_val.write_unaligned(v) };
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_queue_abort_scene(ctx: *mut c_void, scene_handle: u64) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if scene_handle == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        state.abort_calls.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut actions) = state.deferred_actions.lock() {
            actions.push(DeferredPluginAction::AbortScene {
                scene_id: scene_handle,
            });
        }
        SdkStatus::Ok as u32
    })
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
        crate::ui::surface_to_sdk_status(ui.register_prompt(InteractionPrompt::simple(
            d.id_hash,
            plugin_id_hash,
            d.scene_hash,
            label,
            input_hint,
            d.priority,
        )))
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
        crate::ui::surface_to_sdk_status(ui.register_radial_entry(RadialMenuEntry {
            id_hash: d.id_hash,
            plugin_id_hash,
            category_hash: d.category_hash,
            action_hash: d.action_hash,
            label,
            priority: d.priority,
        }))
    })
}

unsafe extern "C" fn host_set_hud_meter(ctx: *mut c_void, desc: *const HudMeterDesc) -> u32 {
    with_trampoline_ui(ctx, desc, |d, plugin_id_hash, ui| {
        let label = match unsafe { read_c_utf8(d.label_utf8, d.label_len, false) } {
            Ok(s) => s,
            Err(e) => return e,
        };
        crate::ui::surface_to_sdk_status(ui.set_hud_meter(HudMeterEntry {
            id_hash: d.id_hash,
            plugin_id_hash,
            meter_key_hash: d.meter_key_hash,
            label,
            value_norm: d.value_norm,
            visible: d.visible != 0,
        }))
    })
}

unsafe extern "C" fn host_register_hook(
    ctx: *mut c_void,
    kind: u32,
    priority: i32,
    callback: NativeHookFn,
    user_ctx: *mut c_void,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        let Some(hook_kind) = HookKind::from_u32(kind) else {
            return SdkStatus::InvalidHandle as u32;
        };
        let Ok(mut hooks) = state.hooks.lock() else {
            return SdkStatus::InternalError as u32;
        };
        if hooks.len() >= MAX_HOOKS_PER_PLUGIN {
            return SdkStatus::BudgetExceeded as u32;
        }
        hooks.push(NativeRegisteredHook {
            kind: hook_kind,
            priority,
            callback,
            user_ctx: user_ctx as usize,
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_queue_trigger_scene(
    ctx: *mut c_void,
    desc: *const TriggerSceneDesc,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { std::ptr::read_unaligned(desc) };
        if d.scene_hash == 0 || d.actor_count == 0 || d.actor_handles.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        if d.actor_count > MAX_TRIGGER_SCENE_ACTORS {
            return SdkStatus::BudgetExceeded as u32;
        }
        let mut actor_handles = Vec::with_capacity(d.actor_count);
        for i in 0..d.actor_count {
            // SAFETY: `d.actor_handles` is non-null and caller guarantees `d.actor_count` elements.
            let handle = unsafe { std::ptr::read_unaligned(d.actor_handles.add(i)) };
            if handle == 0 {
                return SdkStatus::InvalidHandle as u32;
            }
            actor_handles.push(handle);
        }
        let Ok(mut actions) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        actions.push(DeferredPluginAction::TriggerSceneMulti {
            scene_hash: d.scene_hash,
            actor_handles,
            anchor_hash: d.anchor_hash,
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_query_actor(
    ctx: *mut c_void,
    actor_handle: u64,
    out_actor: *mut ActorQuerySnapshot,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if actor_handle == 0 || out_actor.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(qs) = state.query_state.lock() else {
            return SdkStatus::InternalError as u32;
        };
        let Some(snap) = qs.actors.get(&actor_handle) else {
            return SdkStatus::NotFound as u32;
        };
        unsafe { out_actor.write_unaligned(*snap) };
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_get_custom_meter(
    ctx: *mut c_void,
    actor_handle: u64,
    meter_key_hash: u64,
    out_val: *mut f32,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if actor_handle == 0 || meter_key_hash == 0 || out_val.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(qs) = state.query_state.lock() else {
            return SdkStatus::InternalError as u32;
        };
        let Some(&val) = qs.custom_meters.get(&(actor_handle, meter_key_hash)) else {
            return SdkStatus::NotFound as u32;
        };
        unsafe { out_val.write_unaligned(val) };
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_get_world_tick(ctx: *mut c_void) -> u64 {
    with_trampoline_state(ctx, 0, |state| {
        state
            .query_state
            .lock()
            .map(|qs| qs.world_tick)
            .unwrap_or(0)
    })
}

unsafe extern "C" fn host_register_menu_tab(ctx: *mut c_void, desc: *const MenuTabDesc) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { std::ptr::read_unaligned(desc) };
        let title = match unsafe { read_c_utf8(d.title_utf8, d.title_len, false) } {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let owner_id = state.plugin_id_hash.load(Ordering::Acquire);
        let Ok(mut menu) = state.menu.lock() else {
            return SdkStatus::InternalError as u32;
        };
        match menu.register_tab(MenuTab {
            id_hash: d.tab_id_hash,
            owner_id,
            title,
            priority: d.priority,
        }) {
            Ok(()) => SdkStatus::Ok as u32,
            Err(e) => map_menu_err(e) as u32,
        }
    })
}

unsafe extern "C" fn host_register_menu_item(ctx: *mut c_void, desc: *const MenuItemDesc) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { std::ptr::read_unaligned(desc) };
        let label = match unsafe { read_c_utf8(d.label_utf8, d.label_len, false) } {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let value = match d.kind {
            0 => MenuValue::Action,
            1 => MenuValue::Toggle(d.default_bool != 0),
            2 => MenuValue::Slider {
                value: d.default_f32,
                min: d.min_f32,
                max: d.max_f32,
                step: d.step_f32,
            },
            _ => return SdkStatus::InvalidHandle as u32,
        };
        let owner_id = state.plugin_id_hash.load(Ordering::Acquire);
        let Ok(mut menu) = state.menu.lock() else {
            return SdkStatus::InternalError as u32;
        };
        match menu.register_item(MenuItem {
            id_hash: d.item_id_hash,
            tab_id_hash: d.tab_id_hash,
            owner_id,
            label,
            value,
            priority: d.priority,
        }) {
            Ok(()) => SdkStatus::Ok as u32,
            Err(e) => map_menu_err(e) as u32,
        }
    })
}

unsafe extern "C" fn host_get_config_str(
    ctx: *mut c_void,
    key_utf8: *const u8,
    key_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_written: *mut usize,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        let key = match unsafe { read_c_utf8_bounded(key_utf8, key_len, MAX_CONFIG_KEY_LEN, false) }
        {
            Ok(k) => k,
            Err(e) => return e as u32,
        };
        let found: Option<String> = state.config.get(&key).cloned().or_else(|| {
            state
                .query_state
                .lock()
                .ok()
                .and_then(|qs| qs.config.get(&key).cloned())
        });
        let Some(value) = found else {
            return SdkStatus::NotFound as u32;
        };
        let bytes = value.as_bytes();
        if !out_written.is_null() {
            unsafe { out_written.write_unaligned(bytes.len()) };
        }
        if out_buf.is_null() || out_cap < bytes.len() {
            return SdkStatus::BufferTooSmall as u32;
        }
        if !bytes.is_empty() {
            // SAFETY: `out_buf` is non-null and `out_cap >= bytes.len()`.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len()) };
        }
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_resolve_address_id(
    ctx: *mut c_void,
    address_id: u64,
    out_va: *mut u64,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if out_va.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(tbl) = state.address_table.lock() else {
            return SdkStatus::InternalError as u32;
        };
        let Some(va) = tbl.resolve_va(address_id) else {
            return SdkStatus::NotFound as u32;
        };
        unsafe { out_va.write_unaligned(va) };
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_resolve_native_hash(
    ctx: *mut c_void,
    canonical_hash: u64,
    out_current_hash: *mut u64,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if out_current_hash.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(tbl) = state.address_table.lock() else {
            return SdkStatus::InternalError as u32;
        };
        let Some(mapped) = tbl.resolve_native(canonical_hash) else {
            return SdkStatus::NotFound as u32;
        };
        unsafe { out_current_hash.write_unaligned(mapped) };
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_register_hotkey(ctx: *mut c_void, desc: *const HotkeyDesc) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { desc.read_unaligned() };
        let label = match unsafe { read_c_utf8(d.label_utf8, d.label_len, false) } {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let owner_id = state.plugin_id_hash.load(Ordering::Acquire);
        let chord = KeyChord::new(d.default_vk, KeyModifiers::from_bits_truncate(d.modifiers).bits());
        let Ok(mut hk) = state.hotkeys.lock() else {
            return SdkStatus::InternalError as u32;
        };
        match hk.register(HotkeyRegistration {
            action_id_hash: d.action_id_hash,
            owner_id,
            owner_name: format!("native:{owner_id:#x}"),
            label,
            default_chord: chord,
            active_chord: chord,
            allow_conflict: d.allow_conflict != 0,
        }) {
            Ok(_) => SdkStatus::Ok as u32,
            Err(e) => map_menu_err(e) as u32,
        }
    })
}

extern "C" fn host_set_scene_phase_warp(
    ctx: *mut c_void,
    scene_handle: u64,
    profile: u8,
) -> i32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as i32, |state| {
        if scene_handle == 0 || profile > 3 {
            return SdkStatus::InvalidHandle as i32;
        }
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as i32;
        };
        deferred.push(DeferredPluginAction::SetScenePhaseWarp {
            scene: scene_handle,
            profile,
        });
        SdkStatus::Ok as i32
    })
}

extern "C" fn host_set_spring_bone_scale(
    ctx: *mut c_void,
    scene_handle: u64,
    scale: f32,
) -> i32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as i32, |state| {
        if scene_handle == 0 || !scale.is_finite() {
            return SdkStatus::InvalidHandle as i32;
        }
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as i32;
        };
        deferred.push(DeferredPluginAction::SetSpringBoneScale {
            scene: scene_handle,
            scale: scale.max(0.0),
        });
        SdkStatus::Ok as i32
    })
}

extern "C" fn host_set_garment_state(
    ctx: *mut c_void,
    actor_handle: u64,
    slot: u8,
    garment_state: u8,
) -> i32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as i32, |state| {
        if actor_handle == 0 || GarmentSlotId::from_u8(slot).is_none() || garment_state > 3 {
            return SdkStatus::InvalidHandle as i32;
        }
        // The synchronous answer for a queued op is the capability check at enqueue time.
        match live_backend_supports(state, Capability::GarmentState) {
            Some(true) => {}
            Some(false) => {
                note_refused_op(state, BridgeOp::GarmentState);
                return SdkStatus::Unsupported as i32;
            }
            None => return SdkStatus::InternalError as i32,
        }
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as i32;
        };
        deferred.push(DeferredPluginAction::SetGarmentState {
            actor: EntityHandle::new(raw, gen),
            slot,
            state: garment_state,
        });
        SdkStatus::Ok as i32
    })
}

extern "C" fn host_get_contact_telemetry(
    ctx: *mut c_void,
    scene_handle: u64,
    corridor_hash: u64,
    out_buf: *mut f32,
) -> i32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as i32, |state| {
        if scene_handle == 0 || corridor_hash == 0 || out_buf.is_null() {
            return SdkStatus::InvalidHandle as i32;
        }
        let Ok(qs) = state.query_state.lock() else {
            return SdkStatus::InternalError as i32;
        };
        let Some((_, tel)) = qs
            .corridor_telemetry
            .iter()
            .find(|((s, name), _)| *s == scene_handle && hash_canonical_str(name) == corridor_hash)
        else {
            return SdkStatus::NotFound as i32;
        };
        let vals = [
            tel.depth_m,
            tel.normalized_depth,
            tel.radial_offset_m[0],
            tel.radial_offset_m[1],
            tel.radial_strain,
            tel.axial_velocity_mps,
        ];
        for (idx, val) in vals.into_iter().enumerate() {
            // SAFETY: caller provides a writable buffer of at least 6 floats (checked non-null above).
            unsafe { out_buf.add(idx).write_unaligned(val) };
        }
        SdkStatus::Ok as i32
    })
}

unsafe extern "C" fn host_register_mutable_hook(
    ctx: *mut c_void,
    kind: u32,
    priority: i32,
    callback: NativeMutableHookFn,
    user_ctx: *mut c_void,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        let Some(hook_kind) = HookKind::from_u32(kind) else {
            return SdkStatus::InvalidHandle as u32;
        };
        let Ok(mut hooks) = state.mutable_hooks.lock() else {
            return SdkStatus::InternalError as u32;
        };
        if hooks.len() >= MAX_HOOKS_PER_PLUGIN {
            return SdkStatus::BudgetExceeded as u32;
        }
        hooks.push(NativeRegisteredMutableHook {
            kind: hook_kind,
            priority,
            callback,
            user_ctx: user_ctx as usize,
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_export_rpc(
    ctx: *mut c_void,
    fn_hash: u64,
    callback: NativeRpcFn,
    user_ctx: *mut c_void,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        let plugin_hash = state.plugin_id_hash.load(Ordering::Acquire);
        if plugin_hash == 0 || fn_hash == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let alive = Arc::clone(&state.alive);
        let uctx = user_ctx as usize;
        state.rpc.export(
            plugin_hash,
            fn_hash,
            Arc::new(move |payload| {
                if !alive.load(Ordering::Acquire) {
                    return Err(SdkStatus::NotFound);
                }
                let mut buf = vec![0u8; 4096];
                let mut written = 0usize;
                let mut raw = unsafe {
                    callback(
                        uctx as *mut c_void,
                        payload.as_ptr(),
                        payload.len(),
                        buf.as_mut_ptr(),
                        buf.len(),
                        &mut written,
                    )
                };
                if raw == SdkStatus::BufferTooSmall as u32
                    && written > buf.len()
                    && written <= MAX_RPC_PAYLOAD_BYTES
                {
                    buf.resize(written, 0);
                    written = 0;
                    raw = unsafe {
                        callback(
                            uctx as *mut c_void,
                            payload.as_ptr(),
                            payload.len(),
                            buf.as_mut_ptr(),
                            buf.len(),
                            &mut written,
                        )
                    };
                }
                let st = SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError);
                if st != SdkStatus::Ok {
                    return Err(st);
                }
                if written > buf.len() {
                    return Err(SdkStatus::BufferTooSmall);
                }
                buf.truncate(written);
                String::from_utf8(buf).map_err(|_| SdkStatus::InvalidHandle)
            }),
        ) as u32
    })
}

unsafe extern "C" fn host_call_export(
    ctx: *mut c_void,
    plugin_hash: u64,
    fn_hash: u64,
    req_utf8: *const u8,
    req_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_written: *mut usize,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if plugin_hash == 0 || fn_hash == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let req = match unsafe { read_c_utf8_bounded(req_utf8, req_len, MAX_RPC_PAYLOAD_BYTES, true) }
        {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let res = match state.rpc.call_export(plugin_hash, fn_hash, &req) {
            Ok(s) => s,
            Err(st) => return st as u32,
        };
        let bytes = res.as_bytes();
        if !out_written.is_null() {
            unsafe { out_written.write_unaligned(bytes.len()) };
        }
        if out_buf.is_null() || out_cap < bytes.len() {
            return SdkStatus::BufferTooSmall as u32;
        }
        if !bytes.is_empty() {
            // SAFETY: `out_buf` is non-null and `out_cap >= bytes.len()`.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len()) };
        }
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_has_export(ctx: *mut c_void, plugin_hash: u64, fn_hash: u64) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if plugin_hash == 0 || fn_hash == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        if state.rpc.has_export(plugin_hash, fn_hash) {
            SdkStatus::Ok as u32
        } else {
            SdkStatus::NotFound as u32
        }
    })
}

unsafe extern "C" fn host_play_clip(ctx: *mut c_void, desc: *const PlayClipDesc) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { desc.read_unaligned() };
        if (d.struct_size as usize) < std::mem::size_of::<PlayClipDesc>() || d.actor_handle == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let clip_ref =
            match unsafe { read_c_utf8_bounded(d.clip_ref_utf8, d.clip_ref_len, MAX_INTERN_STR_LEN, false) }
            {
                Ok(s) => s,
                Err(e) => return e as u32,
            };
        if clip_ref.trim().is_empty()
            || !d.rate.is_finite()
            || d.rate <= 0.0
            || !d.blend_in_sec.is_finite()
            || d.blend_in_sec < 0.0
            || !d.blend_out_sec.is_finite()
            || d.blend_out_sec < 0.0
            || !d.duration_sec.is_finite()
            || d.duration_sec < 0.0
        {
            return SdkStatus::InvalidHandle as u32;
        }
        // A `.bclip` is played by writing bones; a native clip needs natives to reach the
        // game. Refused here, at enqueue time, when the backend cannot do it.
        let needed = clip_ref_capability(&clip_ref);
        match live_backend_supports(state, needed) {
            Some(true) => {}
            Some(false) => {
                if needed == Capability::SkeletonPose {
                    note_refused_op(state, BridgeOp::BonePoseOverrides);
                }
                return SdkStatus::Unsupported as u32;
            }
            None => return SdkStatus::InternalError as u32,
        }
        let looping = if (d.flags & PLAY_CLIP_FLAG_LOOP_SET) != 0 {
            Some((d.flags & PLAY_CLIP_FLAG_LOOP_VAL) != 0)
        } else {
            None
        };
        let additive = if (d.flags & PLAY_CLIP_FLAG_ADDITIVE_SET) != 0 {
            Some((d.flags & PLAY_CLIP_FLAG_ADDITIVE_VAL) != 0)
        } else {
            None
        };
        let bone_mask = if d.bone_mask_hash == 0 {
            hash_canonical_str(DEFAULT_CLIP_MASK_NAME)
        } else {
            d.bone_mask_hash
        };
        let duration_sec = (d.duration_sec > 0.0).then_some(d.duration_sec);
        let owner_id = state.plugin_id_hash.load(Ordering::Acquire);
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::PlayClip {
            owner_id,
            actor_handle: d.actor_handle,
            clip_ref,
            looping,
            rate: d.rate,
            blend_in_sec: d.blend_in_sec,
            blend_out_sec: d.blend_out_sec,
            bone_mask,
            additive,
            duration_sec,
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_stop_clip(
    ctx: *mut c_void,
    actor_handle: u64,
    blend_out_sec: f32,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if actor_handle == 0 || !blend_out_sec.is_finite() {
            return SdkStatus::InvalidHandle as u32;
        }
        let blend_opt = (blend_out_sec >= 0.0).then_some(blend_out_sec);
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::StopClip {
            actor_handle,
            blend_out_sec: blend_opt,
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_is_playing_clip(
    ctx: *mut c_void,
    actor_handle: u64,
    clip_filter_utf8: *const u8,
    clip_filter_len: usize,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if actor_handle == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let filter = match unsafe {
            read_c_utf8_bounded(clip_filter_utf8, clip_filter_len, MAX_INTERN_STR_LEN, true)
        } {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let Ok(qs) = state.query_state.lock() else {
            return SdkStatus::InternalError as u32;
        };
        let Some(active) = qs.active_direct_clips.get(&actor_handle) else {
            return SdkStatus::NotFound as u32;
        };
        let trimmed = filter.trim();
        let matched = trimmed.is_empty()
            || active == trimmed
            || active.ends_with(&format!("/{trimmed}"))
            || active.ends_with(&format!("/{trimmed}.bclip"));
        if matched {
            SdkStatus::Ok as u32
        } else {
            SdkStatus::NotFound as u32
        }
    })
}

unsafe extern "C" fn host_get_event_payload_hash(ctx: *mut c_void) -> u64 {
    with_trampoline_state(ctx, 0, |state| {
        state
            .query_state
            .lock()
            .map(|qs| qs.event_payload_hash)
            .unwrap_or(0)
    })
}

unsafe extern "C" fn host_direct_touch_grab(
    ctx: *mut c_void,
    desc: *const DirectTouchGrabDesc,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { desc.read_unaligned() };
        if (d.struct_size as usize) < std::mem::size_of::<DirectTouchGrabDesc>()
            || d.scene_handle == 0
            || d.actor_handle == 0
        {
            return SdkStatus::InvalidHandle as u32;
        }
        let bone_name = match unsafe {
            read_c_utf8_bounded(d.bone_name_utf8, d.bone_name_len, MAX_INTERN_STR_LEN, false)
        } {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let bone_trimmed = bone_name.trim();
        if bone_trimmed.is_empty()
            || !d.target_world.iter().all(|v| v.is_finite())
            || !d.stiffness_scale.is_finite()
            || d.stiffness_scale <= 0.0
        {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::DirectTouchGrab {
            scene_id: d.scene_handle,
            actor: d.actor_handle,
            bone_name: bone_trimmed.to_string(),
            target_world: d.target_world,
            stiffness_scale: d.stiffness_scale,
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_direct_touch_release(
    ctx: *mut c_void,
    scene_handle: u64,
    actor_handle: u64,
    bone_name_utf8: *const u8,
    bone_name_len: usize,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if scene_handle == 0 || actor_handle == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let bone_name = match unsafe {
            read_c_utf8_bounded(bone_name_utf8, bone_name_len, MAX_INTERN_STR_LEN, false)
        } {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let bone_trimmed = bone_name.trim();
        if bone_trimmed.is_empty() {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::DirectTouchRelease {
            scene_id: scene_handle,
            actor: actor_handle,
            bone_name: bone_trimmed.to_string(),
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_direct_touch_impulse(
    ctx: *mut c_void,
    desc: *const DirectTouchImpulseDesc,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { desc.read_unaligned() };
        if (d.struct_size as usize) < std::mem::size_of::<DirectTouchImpulseDesc>()
            || d.scene_handle == 0
            || d.actor_handle == 0
        {
            return SdkStatus::InvalidHandle as u32;
        }
        let bone_name = match unsafe {
            read_c_utf8_bounded(d.bone_name_utf8, d.bone_name_len, MAX_INTERN_STR_LEN, false)
        } {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let bone_trimmed = bone_name.trim();
        if bone_trimmed.is_empty() || !d.impulse_ns.iter().all(|v| v.is_finite()) {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::DirectTouchImpulse {
            scene_id: d.scene_handle,
            actor: d.actor_handle,
            bone_name: bone_trimmed.to_string(),
            impulse_ns: d.impulse_ns,
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_upsert_xpbd_tether(
    ctx: *mut c_void,
    desc: *const XpbdTetherDesc,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { desc.read_unaligned() };
        if (d.struct_size as usize) < std::mem::size_of::<XpbdTetherDesc>()
            || d.scene_handle == 0
            || d.tether_id == 0
            || d.actor_handle == 0
        {
            return SdkStatus::InvalidHandle as u32;
        }
        let bone_name = match unsafe {
            read_c_utf8_bounded(d.bone_name_utf8, d.bone_name_len, MAX_INTERN_STR_LEN, false)
        } {
            Ok(s) => s,
            Err(e) => return e as u32,
        };
        let bone_trimmed = bone_name.trim();
        if bone_trimmed.is_empty()
            || !d.anchor_world.iter().all(|v| v.is_finite())
            || !d.max_length_m.is_finite()
            || d.max_length_m < 0.0
            || !d.compliance.is_finite()
            || d.compliance < 0.0
        {
            return SdkStatus::InvalidHandle as u32;
        }
        let unilateral_slack = (d.flags & XPBD_TETHER_FLAG_UNILATERAL_SLACK) != 0;
        let visual_rope_slot = if (d.flags & XPBD_TETHER_FLAG_HAS_ROPE_SLOT) != 0 {
            Some(d.visual_rope_slot)
        } else {
            None
        };
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::UpsertXpbdTether {
            scene_id: d.scene_handle,
            tether_id: d.tether_id,
            actor: d.actor_handle,
            bone_name: bone_trimmed.to_string(),
            anchor_world: d.anchor_world,
            max_length_m: d.max_length_m,
            compliance: d.compliance,
            unilateral_slack,
            visual_rope_slot,
        });
        SdkStatus::Ok as u32
    })
}

unsafe extern "C" fn host_remove_xpbd_tether(
    ctx: *mut c_void,
    scene_handle: u64,
    tether_id: u64,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if scene_handle == 0 || tether_id == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::RemoveXpbdTether {
            scene_id: scene_handle,
            tether_id,
        });
        SdkStatus::Ok as u32
    })
}

/// v0.11 `query_capability`: `Ok` if the live backend supports `capability_id` right now,
/// `Unsupported` if it does not or the id is not one this host knows.
extern "C" fn host_query_capability(ctx: *mut c_void, capability_id: u32) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        let Some(cap) = Capability::from_id(capability_id) else {
            return SdkStatus::Unsupported as u32;
        };
        match live_backend_supports(state, cap) {
            Some(true) => SdkStatus::Ok as u32,
            Some(false) => SdkStatus::Unsupported as u32,
            None => SdkStatus::InternalError as u32,
        }
    })
}

/// v0.12 `upsert_appearance_surface`: stage companion body surface metrics & socket overrides
/// into `BodyProfileRegistry` on the next tick.
unsafe extern "C" fn host_upsert_appearance_surface(
    ctx: *mut c_void,
    desc: *const AppearanceSurfaceDesc,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { std::ptr::read_unaligned(desc) };
        if (d.struct_size as usize) < std::mem::size_of::<AppearanceSurfaceDesc>() {
            return SdkStatus::AbiMismatch as u32;
        }
        if d.actor_handle == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::UpsertAppearanceSurface {
            actor_handle: d.actor_handle,
            desc: Box::new(d),
        });
        SdkStatus::Ok as u32
    })
}

/// v0.12 `clear_appearance_surface`: clear any runtime companion body surface override for
/// `actor_handle` and invalidate its cached `BodyProfileRegistry` entry.
unsafe extern "C" fn host_clear_appearance_surface(ctx: *mut c_void, actor_handle: u64) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if actor_handle == 0 {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(mut deferred) = state.deferred_actions.lock() else {
            return SdkStatus::InternalError as u32;
        };
        deferred.push(DeferredPluginAction::ClearAppearanceSurface { actor_handle });
        SdkStatus::Ok as u32
    })
}

/// v0.12 `register_micro_solve_hooks`: register priority-ordered zero-allocation two-phase
/// micro-solver callbacks (`on_scene_intent`, `on_pre_ik`, `on_post_ik`).
unsafe extern "C" fn host_register_micro_solve_hooks(
    ctx: *mut c_void,
    desc: *const MicroSolveHookDesc,
) -> u32 {
    with_trampoline_state(ctx, SdkStatus::InternalError as u32, |state| {
        if desc.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let d = unsafe { std::ptr::read_unaligned(desc) };
        if (d.struct_size as usize) < std::mem::size_of::<MicroSolveHookDesc>() {
            return SdkStatus::AbiMismatch as u32;
        }
        if d.on_scene_intent.is_none() && d.on_pre_ik.is_none() && d.on_post_ik.is_none() {
            return SdkStatus::InvalidHandle as u32;
        }
        let Ok(mut hooks) = state.micro_solve_hooks.lock() else {
            return SdkStatus::InternalError as u32;
        };
        if hooks.len() >= MAX_HOOKS_PER_PLUGIN {
            return SdkStatus::BudgetExceeded as u32;
        }
        hooks.push(NativeRegisteredMicroSolveHook {
            priority: d.priority,
            user_ctx: d.user_ctx as usize,
            on_scene_intent: d.on_scene_intent,
            on_pre_ik: d.on_pre_ik,
            on_post_ik: d.on_post_ik,
        });
        SdkStatus::Ok as u32
    })
}

/// Builds the host vtable handed to `plugin_init`. Fields are only ever appended: a plugin
/// built against an older minor version reads the prefix it knows and never looks further.
fn build_host_vtable(host_ctx: *mut c_void) -> HostApiVTable {
    HostApiVTable {
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        struct_size: std::mem::size_of::<HostApiVTable>() as u32,
        host_ctx,
        intern_str: host_intern_str,
        get_core_meter: host_get_core_meter,
        queue_abort_scene: host_queue_abort_scene,
        free_bytes: host_free_bytes,
        register_prompt: host_register_prompt,
        register_radial_entry: host_register_radial_entry,
        set_hud_meter: host_set_hud_meter,
        register_hook: host_register_hook,
        queue_trigger_scene: host_queue_trigger_scene,
        query_actor: host_query_actor,
        get_custom_meter: host_get_custom_meter,
        get_world_tick: host_get_world_tick,
        register_menu_tab: host_register_menu_tab,
        register_menu_item: host_register_menu_item,
        get_config_str: host_get_config_str,
        resolve_address_id: host_resolve_address_id,
        resolve_native_hash: host_resolve_native_hash,
        register_hotkey: host_register_hotkey,
        set_scene_phase_warp: Some(host_set_scene_phase_warp),
        set_spring_bone_scale: Some(host_set_spring_bone_scale),
        set_garment_state: Some(host_set_garment_state),
        get_contact_telemetry: Some(host_get_contact_telemetry),
        register_mutable_hook: Some(host_register_mutable_hook),
        export_rpc: Some(host_export_rpc),
        call_export: Some(host_call_export),
        has_export: Some(host_has_export),
        play_clip: Some(host_play_clip),
        stop_clip: Some(host_stop_clip),
        is_playing_clip: Some(host_is_playing_clip),
        get_event_payload_hash: Some(host_get_event_payload_hash),
        direct_touch_grab: Some(host_direct_touch_grab),
        direct_touch_release: Some(host_direct_touch_release),
        direct_touch_impulse: Some(host_direct_touch_impulse),
        upsert_xpbd_tether: Some(host_upsert_xpbd_tether),
        remove_xpbd_tether: Some(host_remove_xpbd_tether),
        query_capability: Some(host_query_capability),
        upsert_appearance_surface: Some(host_upsert_appearance_surface),
        clear_appearance_surface: Some(host_clear_appearance_surface),
        register_micro_solve_hooks: Some(host_register_micro_solve_hooks),
    }
}

/// Executes a native hook closure with scoped `query_state`, `deferred_actions`, and RPC re-entrancy guard.
fn run_native_trampoline_scope<R>(
    hook_alive: &AtomicBool,
    state_addr: usize,
    ctx: &mut HookDispatchContext,
    f: impl FnOnce() -> R,
) -> Result<R, SdkStatus> {
    if !hook_alive.load(Ordering::Acquire) {
        return Err(SdkStatus::InvalidHandle);
    }
    // SAFETY: `hook_alive` is true, meaning `LoadedLibGuard` has not begun dropping
    // and `state_addr` still points to the live `HostTrampolineState`.
    let st = unsafe { &*(state_addr as *const HostTrampolineState) };
    let pid = st.plugin_id_hash.load(Ordering::Acquire);
    let _rpc_guard = st.rpc.enter_plugin(pid);
    if let Ok(mut qs) = st.query_state.lock() {
        *qs = Arc::clone(&ctx.query);
    }
    if let Ok(mut da) = st.deferred_actions.lock() {
        da.clear();
    }
    st.refused_ops.store(0, Ordering::Relaxed);

    let out = f();

    if let Ok(mut qs) = st.query_state.lock() {
        *qs = Arc::clone(&st.empty_query_state);
    }
    ctx.note_refused_ops(OpReport::from_unsupported_bits(
        st.refused_ops.swap(0, Ordering::Relaxed),
    ));
    if let Ok(mut da) = st.deferred_actions.lock() {
        for action in da.drain(..) {
            let _ = ctx.queue_deferred_action(action);
        }
    }
    Ok(out)
}

/// Ensures `Library` unloads BEFORE the host `vtable` and raw `state` it may reference.
/// Storing `state` as a raw pointer created via `Box::into_raw` avoids Stacked Borrows /
/// `noalias` invalidation when `HostApiVTable::host_ctx` aliases the same allocation.
struct LoadedLibGuard {
    lib: ManuallyDrop<Library>,
    vtable: Box<HostApiVTable>,
    state: *mut HostTrampolineState,
    alive: Arc<AtomicBool>,
    rpc: Arc<RpcRegistry>,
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
// atomics and `Mutex`-guarded state, making it `Send + Sync`). Moving the guard across threads
// transfers sole ownership of all three together, and `Drop` unloads `lib` before freeing `state`.
unsafe impl Send for LoadedLibGuard {}

impl Drop for LoadedLibGuard {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        if !self.state.is_null() {
            let pid = unsafe { &*self.state }
                .plugin_id_hash
                .load(Ordering::Acquire);
            self.rpc.clear_owner(pid);
        }
        // Invoke optional `plugin_shutdown()` inside `catch_unwind` BEFORE unloading the library.
        if let Ok(shutdown_fn) =
            unsafe { self.lib.get::<unsafe extern "C" fn()>(b"plugin_shutdown\0") }
        {
            let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                shutdown_fn();
            }));
        }
        // SAFETY: Unload the dynamic library FIRST so no plugin callback or destructor can
        // dereference `self.vtable` or `self.state` afterwards.
        unsafe {
            ManuallyDrop::drop(&mut self.lib);
        }
        // SAFETY: `self.state` was allocated via `Box::into_raw` in `load_native_plugin_full`,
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
    pub hooks_registered: usize,
    pub menu_tabs_registered: usize,
    pub menu_items_registered: usize,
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

    /// Drain dynamic UI entries staged by this native plugin during hook callbacks.
    pub fn drain_ui_into(&self, target: &mut UiRegistry) {
        if !self._guard.alive.load(Ordering::Acquire) || self._guard.state.is_null() {
            return;
        }
        let st = unsafe { &*(self._guard.state as *const HostTrampolineState) };
        if let Ok(mut ui) = st.ui.lock() {
            let drained = std::mem::take(&mut *ui);
            target.merge_from(drained);
        }
    }

    /// Drain dynamic menu tabs/items staged by this native plugin during hook callbacks.
    pub fn drain_menu_into(&self, target: &mut MenuHost) {
        if !self._guard.alive.load(Ordering::Acquire) || self._guard.state.is_null() {
            return;
        }
        let st = unsafe { &*(self._guard.state as *const HostTrampolineState) };
        if let Ok(mut menu) = st.menu.lock() {
            for tab in menu.tabs().iter().cloned() {
                let _ = target.register_tab(tab);
            }
            for item in menu.items().iter().cloned() {
                let _ = target.register_item(item);
            }
            *menu = MenuHost::new();
        }
    }

    pub fn set_address_table(&self, table: Arc<AddressLookupTable>) {
        if !self._guard.alive.load(Ordering::Acquire) || self._guard.state.is_null() {
            return;
        }
        let st = unsafe { &*(self._guard.state as *const HostTrampolineState) };
        if let Ok(mut tbl) = st.address_table.lock() {
            *tbl = table;
        }
    }

    pub fn drain_hotkeys_into(&self, target: &mut HotkeyRegistry) {
        if !self._guard.alive.load(Ordering::Acquire) || self._guard.state.is_null() {
            return;
        }
        let st = unsafe { &*(self._guard.state as *const HostTrampolineState) };
        if let Ok(mut hk) = st.hotkeys.lock() {
            let drained = std::mem::take(&mut *hk);
            for reg in drained.all() {
                let _ = target.register(reg.clone());
            }
        }
    }
}

/// Dynamically load a native C-ABI plugin binary, validate its two-way ABI handshake,
/// invoke `plugin_init(&HostApiVTable)` against a full v0.9 host trampoline, merge
/// declarative UI and menu entries, register native hooks into `dispatcher`, and retain
/// the loaded library handle.
pub fn load_native_plugin_full(
    path: &Path,
    ui: &mut UiRegistry,
    menu: &mut MenuHost,
    dispatcher: &mut HookDispatcher,
    config: BTreeMap<String, String>,
) -> Result<LoadedNativePlugin, NativeLoadError> {
    load_native_plugin_with_env(
        path,
        ui,
        menu,
        dispatcher,
        config,
        Arc::new(AddressLookupTable::default()),
    )
}

/// Like [`load_native_plugin_full`], pre-populating `address_table` before invoking
/// `plugin_init` so native plugins can resolve `AddressLib` IDs and native crossmap hashes
/// during initialization.
pub fn load_native_plugin_with_env(
    path: &Path,
    ui: &mut UiRegistry,
    menu: &mut MenuHost,
    dispatcher: &mut HookDispatcher,
    config: BTreeMap<String, String>,
    address_table: Arc<AddressLookupTable>,
) -> Result<LoadedNativePlugin, NativeLoadError> {
    load_native_plugin_with_env_and_rpc(
        path,
        ui,
        menu,
        dispatcher,
        config,
        address_table,
        Arc::new(RpcRegistry::new()),
    )
}

/// Like [`load_native_plugin_with_env`], sharing `rpc` for cross-plugin RPC registration and invocation.
pub fn load_native_plugin_with_env_and_rpc(
    path: &Path,
    ui: &mut UiRegistry,
    menu: &mut MenuHost,
    dispatcher: &mut HookDispatcher,
    config: BTreeMap<String, String>,
    address_table: Arc<AddressLookupTable>,
    rpc: Arc<RpcRegistry>,
) -> Result<LoadedNativePlugin, NativeLoadError> {
    let lib = unsafe { Library::new(path)? };
    let alive = Arc::new(AtomicBool::new(true));

    let empty_query_state = Arc::new(HookQueryState {
        config: config.clone(),
        ..HookQueryState::outside_hooks()
    });
    let state_ptr = Box::into_raw(Box::new(HostTrampolineState {
        intern_calls: AtomicU64::new(0),
        abort_calls: AtomicU64::new(0),
        plugin_id_hash: AtomicU64::new(0),
        alive: Arc::clone(&alive),
        rpc: Arc::clone(&rpc),
        ui: Mutex::new(UiRegistry::default()),
        menu: Mutex::new(MenuHost::new()),
        hooks: Mutex::new(Vec::new()),
        mutable_hooks: Mutex::new(Vec::new()),
        micro_solve_hooks: Mutex::new(Vec::new()),
        query_state: Mutex::new(Arc::clone(&empty_query_state)),
        empty_query_state,
        deferred_actions: Mutex::new(Vec::new()),
        refused_ops: AtomicU32::new(0),
        address_table: Mutex::new(address_table),
        hotkeys: Mutex::new(HotkeyRegistry::new()),
        config,
    }));

    let vtable = Box::new(build_host_vtable(state_ptr as *mut c_void));

    let guard = LoadedLibGuard {
        lib: ManuallyDrop::new(lib),
        vtable,
        state: state_ptr,
        alive: Arc::clone(&alive),
        rpc,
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

        let (menu_tabs_registered, menu_items_registered) = {
            let mut staged_menu = state_ref
                .menu
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let counts = (staged_menu.tab_count(), staged_menu.item_count());
            for tab in staged_menu.tabs().iter().cloned() {
                let _ = menu.register_tab(tab);
            }
            for item in staged_menu.items().iter().cloned() {
                let _ = menu.register_item(item);
            }
            *staged_menu = MenuHost::new();
            counts
        };

        let registered_hooks: Vec<NativeRegisteredHook> = {
            let mut staged_hooks = state_ref
                .hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *staged_hooks)
        };
        let registered_mutable_hooks: Vec<NativeRegisteredMutableHook> = {
            let mut staged_hooks = state_ref
                .mutable_hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *staged_hooks)
        };
        let registered_micro_hooks: Vec<NativeRegisteredMicroSolveHook> = {
            let mut staged_hooks = state_ref
                .micro_solve_hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *staged_hooks)
        };
        let hooks_registered =
            registered_hooks.len() + registered_mutable_hooks.len() + registered_micro_hooks.len();
        let state_addr = state_ptr as usize;

        for hook in registered_hooks {
            let hook_alive = Arc::clone(&alive);
            let cb = hook.callback;
            let user_ctx = hook.user_ctx;
            dispatcher.register(
                hook.kind,
                name.clone(),
                info.plugin_id_hash,
                hook.priority,
                Box::new(move |ev, ctx| {
                    let raw_res = run_native_trampoline_scope(&hook_alive, state_addr, ctx, || unsafe {
                        cb(user_ctx as *mut c_void, ev as *const HookEvent)
                    })?;
                    HookResult::from_u32(raw_res).ok_or(SdkStatus::InvalidHandle)
                }),
            );
        }

        for hook in registered_mutable_hooks {
            let hook_alive = Arc::clone(&alive);
            let cb = hook.callback;
            let user_ctx = hook.user_ctx;
            dispatcher.register_mutable(
                hook.kind,
                name.clone(),
                info.plugin_id_hash,
                hook.priority,
                Box::new(move |ev, ctx| {
                    let raw_verdict =
                        run_native_trampoline_scope(&hook_alive, state_addr, ctx, || unsafe {
                            cb(user_ctx as *mut c_void, ev as *mut MutableHookEvent)
                        })?;
                    HookVerdict::from_u32(raw_verdict).ok_or(SdkStatus::InvalidHandle)
                }),
            );
        }

        for hook in registered_micro_hooks {
            let user_ctx = hook.user_ctx;
            let on_intent = hook.on_scene_intent.map(|cb| {
                let hook_alive = Arc::clone(&alive);
                Box::new(move |ctx: &MicroSolveContext| {
                    if hook_alive.load(Ordering::Acquire) {
                        unsafe {
                            let _ = cb(user_ctx as *mut c_void, ctx as *const MicroSolveContext);
                        }
                    }
                }) as crate::hooks::MicroSceneIntentCallback
            });
            let on_pre = hook.on_pre_ik.map(|cb| {
                let hook_alive = Arc::clone(&alive);
                Box::new(
                    move |ctx: &MicroSolveContext, out_hint: &mut PreIkAlignmentHint| {
                        if hook_alive.load(Ordering::Acquire) {
                            unsafe {
                                let _ = cb(
                                    user_ctx as *mut c_void,
                                    ctx as *const MicroSolveContext,
                                    out_hint as *mut PreIkAlignmentHint,
                                );
                            }
                        }
                    },
                ) as crate::hooks::MicroPreIkCallback
            });
            let on_post = hook.on_post_ik.map(|cb| {
                let hook_alive = Arc::clone(&alive);
                Box::new(move |ctx: &MicroSolveContext| {
                    if hook_alive.load(Ordering::Acquire) {
                        unsafe {
                            let _ = cb(user_ctx as *mut c_void, ctx as *const MicroSolveContext);
                        }
                    }
                }) as crate::hooks::MicroPostIkCallback
            });
            dispatcher.register_micro_solve_hooks(
                name.clone(),
                info.plugin_id_hash,
                hook.priority,
                on_intent,
                on_pre,
                on_post,
            );
        }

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
            hooks_registered,
            menu_tabs_registered,
            menu_items_registered,
        }
    };

    Ok(LoadedNativePlugin {
        summary,
        _guard: guard,
    })
}

/// Dynamically load a native C-ABI plugin binary, validate its two-way ABI handshake,
/// invoke `plugin_init(&HostApiVTable)` against a real host trampoline, merge any
/// declaratively registered UI entries into `ui`, and retain the loaded library handle.
pub fn load_native_plugin_retained(
    path: &Path,
    ui: &mut UiRegistry,
) -> Result<LoadedNativePlugin, NativeLoadError> {
    let mut menu = MenuHost::new();
    let mut dispatcher = HookDispatcher::default();
    load_native_plugin_full(path, ui, &mut menu, &mut dispatcher, BTreeMap::new())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::pack_opaque_handle;

    unsafe extern "C" fn sample_native_hook(
        _user_ctx: *mut c_void,
        event: *const HookEvent,
    ) -> u32 {
        if event.is_null() {
            return HookResult::PassThrough as u32;
        }
        HookResult::Handled as u32
    }

    #[test]
    fn v03_trampolines_handle_hooks_queries_menus_config_and_alive_guard() {
        let alive = Arc::new(AtomicBool::new(true));
        let mut cfg = BTreeMap::new();
        cfg.insert("alpha".to_string(), "beta".to_string());

        let actor = pack_opaque_handle(3, 1);
        let mut qs = HookQueryState {
            world_tick: 99,
            ..HookQueryState::default()
        };
        qs.actors.insert(
            actor,
            ActorQuerySnapshot {
                actor_handle: actor,
                health_norm: 0.77,
                stamina_norm: 0.66,
                in_scene: 1,
                flags: 2,
                region_hash: 55,
                pos_xyz: [10.0, 20.0, 30.0],
                _pad: 0,
            },
        );
        qs.custom_meters.insert((actor, 777), 0.42);

        let state = Box::new(HostTrampolineState {
            intern_calls: AtomicU64::new(0),
            abort_calls: AtomicU64::new(0),
            plugin_id_hash: AtomicU64::new(0x1234),
            alive: Arc::clone(&alive),
            rpc: Arc::new(RpcRegistry::new()),
            ui: Mutex::new(UiRegistry::default()),
            menu: Mutex::new(MenuHost::new()),
            hooks: Mutex::new(Vec::new()),
            mutable_hooks: Mutex::new(Vec::new()),
            micro_solve_hooks: Mutex::new(Vec::new()),
            empty_query_state: Arc::new(HookQueryState::default()),
            query_state: Mutex::new(Arc::new(qs)),
            deferred_actions: Mutex::new(Vec::new()),
            refused_ops: AtomicU32::new(0),
            address_table: Mutex::new(Arc::new(AddressLookupTable {
                image_base: 0x7FF6_0000_0000,
                rvas: BTreeMap::from([(1001, 0x12_3400)]),
                native_crossmap: BTreeMap::from([(0x1111, 0x2222)]),
            })),
            hotkeys: Mutex::new(HotkeyRegistry::new()),
            config: cfg,
        });
        let ctx = (&*state as *const HostTrampolineState) as *mut c_void;

        unsafe {
            assert_eq!(host_get_world_tick(ctx), 99);

            let mut snap = ActorQuerySnapshot {
                actor_handle: 0,
                health_norm: 0.0,
                stamina_norm: 0.0,
                in_scene: 0,
                flags: 0,
                region_hash: 0,
                pos_xyz: [0.0; 3],
                _pad: 0,
            };
            assert_eq!(host_query_actor(ctx, actor, &mut snap), SdkStatus::Ok as u32);
            assert!((snap.health_norm - 0.77).abs() < f32::EPSILON);

            let mut meter = 0.0f32;
            assert_eq!(
                host_get_custom_meter(ctx, actor, 777, &mut meter),
                SdkStatus::Ok as u32
            );
            assert!((meter - 0.42).abs() < f32::EPSILON);
            assert_eq!(
                host_get_custom_meter(ctx, actor, 888, &mut meter),
                SdkStatus::NotFound as u32
            );

            let key = b"alpha";
            let mut buf = [0u8; 16];
            let mut written = 0usize;
            assert_eq!(
                host_get_config_str(
                    ctx,
                    key.as_ptr(),
                    key.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written
                ),
                SdkStatus::Ok as u32
            );
            assert_eq!(&buf[..written], b"beta");

            let tab_title = b"Native Tab";
            let tab_desc = MenuTabDesc {
                tab_id_hash: 10,
                title_utf8: tab_title.as_ptr(),
                title_len: tab_title.len(),
                priority: 5,
                _pad: 0,
            };
            assert_eq!(host_register_menu_tab(ctx, &tab_desc), SdkStatus::Ok as u32);

            let mut va = 0u64;
            assert_eq!(host_resolve_address_id(ctx, 1001, &mut va), SdkStatus::Ok as u32);
            assert_eq!(va, 0x7FF6_0012_3400);
            assert_eq!(host_resolve_address_id(ctx, 9999, &mut va), SdkStatus::NotFound as u32);

            let mut mapped_hash = 0u64;
            assert_eq!(host_resolve_native_hash(ctx, 0x1111, &mut mapped_hash), SdkStatus::Ok as u32);
            assert_eq!(mapped_hash, 0x2222);

            let hk_lbl = b"Quick Action";
            let hk_desc = HotkeyDesc {
                action_id_hash: 555,
                default_vk: 0x74,
                modifiers: 1,
                label_utf8: hk_lbl.as_ptr(),
                label_len: hk_lbl.len(),
                allow_conflict: 0,
                _pad: 0,
            };
            assert_eq!(host_register_hotkey(ctx, &hk_desc), SdkStatus::Ok as u32);
            assert_eq!(state.hotkeys.lock().unwrap().len(), 1);

            let item_lbl = b"Native Toggle";
            let item_desc = MenuItemDesc {
                item_id_hash: 20,
                tab_id_hash: 10,
                label_utf8: item_lbl.as_ptr(),
                label_len: item_lbl.len(),
                kind: 1,
                default_bool: 1,
                default_f32: 0.0,
                min_f32: 0.0,
                max_f32: 1.0,
                step_f32: 0.1,
                priority: 1,
                _pad: 0,
            };
            assert_eq!(host_register_menu_item(ctx, &item_desc), SdkStatus::Ok as u32);

            assert_eq!(
                host_register_hook(
                    ctx,
                    HookKind::OnPromptSelected as u32,
                    10,
                    sample_native_hook,
                    std::ptr::null_mut()
                ),
                SdkStatus::Ok as u32
            );

            let actors = [actor];
            let trig_desc = TriggerSceneDesc {
                scene_hash: 555,
                actor_handles: actors.as_ptr(),
                actor_count: actors.len(),
                anchor_hash: 777,
            };
            assert_eq!(
                host_queue_trigger_scene(ctx, &trig_desc),
                SdkStatus::Ok as u32
            );
        }

        assert_eq!(state.menu.lock().unwrap().tab_count(), 1);
        assert_eq!(state.menu.lock().unwrap().item_count(), 1);
        assert_eq!(state.hooks.lock().unwrap().len(), 1);
        assert_eq!(state.deferred_actions.lock().unwrap().len(), 1);

        // Once alive is cleared, trampolines fail closed.
        alive.store(false, Ordering::Release);
        assert_eq!(unsafe { host_get_world_tick(ctx) }, 0);
    }

    #[test]
    fn v08_trampolines_stage_actions_and_read_contact_telemetry() {
        let alive = Arc::new(AtomicBool::new(true));
        let mut qs = HookQueryState::default();
        qs.corridor_telemetry.insert(
            (77, "mouth".to_string()),
            crate::hooks::CorridorTelemetrySnapshot {
                depth_m: 0.12,
                normalized_depth: 0.6,
                radial_offset_m: [0.01, -0.02],
                radial_strain: 0.15,
                axial_velocity_mps: 0.45,
                entry_contact: true,
            },
        );
        let state = Box::new(HostTrampolineState {
            intern_calls: AtomicU64::new(0),
            abort_calls: AtomicU64::new(0),
            plugin_id_hash: AtomicU64::new(0x5678),
            alive: Arc::clone(&alive),
            rpc: Arc::new(RpcRegistry::new()),
            ui: Mutex::new(UiRegistry::default()),
            menu: Mutex::new(MenuHost::new()),
            hooks: Mutex::new(Vec::new()),
            mutable_hooks: Mutex::new(Vec::new()),
            micro_solve_hooks: Mutex::new(Vec::new()),
            empty_query_state: Arc::new(HookQueryState::default()),
            query_state: Mutex::new(Arc::new(qs)),
            deferred_actions: Mutex::new(Vec::new()),
            refused_ops: AtomicU32::new(0),
            address_table: Mutex::new(Arc::new(AddressLookupTable::default())),
            hotkeys: Mutex::new(HotkeyRegistry::new()),
            config: BTreeMap::new(),
        });
        let ctx = (&*state as *const HostTrampolineState) as *mut c_void;
        let actor = crate::abi::pack_opaque_handle(9, 3);

        assert_eq!(host_set_scene_phase_warp(ctx, 77, 2), SdkStatus::Ok as i32);
        assert_eq!(host_set_scene_phase_warp(ctx, 77, 9), SdkStatus::InvalidHandle as i32);
        assert_eq!(host_set_spring_bone_scale(ctx, 77, 1.5), SdkStatus::Ok as i32);
        assert_eq!(host_set_spring_bone_scale(ctx, 77, f32::NAN), SdkStatus::InvalidHandle as i32);
        assert_eq!(host_set_garment_state(ctx, actor, 3, 2), SdkStatus::Ok as i32);
        assert_eq!(host_set_garment_state(ctx, actor, 99, 2), SdkStatus::InvalidHandle as i32);

        let mut tel = [0.0f32; 6];
        let mouth_hash = hash_canonical_str("mouth");
        assert_eq!(
            host_get_contact_telemetry(ctx, 77, mouth_hash, tel.as_mut_ptr()),
            SdkStatus::Ok as i32
        );
        assert!((tel[0] - 0.12).abs() < 1e-6);
        assert!((tel[1] - 0.6).abs() < 1e-6);
        assert!((tel[2] - 0.01).abs() < 1e-6);
        assert!((tel[3] - (-0.02)).abs() < 1e-6);
        assert!((tel[4] - 0.15).abs() < 1e-6);
        assert!((tel[5] - 0.45).abs() < 1e-6);

        assert_eq!(
            host_get_contact_telemetry(ctx, 77, hash_canonical_str("missing"), tel.as_mut_ptr()),
            SdkStatus::NotFound as i32
        );

        let deferred = state.deferred_actions.lock().unwrap().clone();
        assert_eq!(
            deferred,
            vec![
                DeferredPluginAction::SetScenePhaseWarp {
                    scene: 77,
                    profile: 2,
                },
                DeferredPluginAction::SetSpringBoneScale {
                    scene: 77,
                    scale: 1.5,
                },
                DeferredPluginAction::SetGarmentState {
                    actor: EntityHandle::new(9, 3),
                    slot: 3,
                    state: 2,
                },
            ]
        );
    }

    #[test]
    fn host_get_core_meter_reads_real_values_and_returns_not_found_when_absent() {
        let alive = Arc::new(AtomicBool::new(true));
        let actor = crate::abi::pack_opaque_handle(12, 4);
        let missing_actor = crate::abi::pack_opaque_handle(99, 1);

        let mut qs = HookQueryState::default();
        qs.actors.insert(
            actor,
            ActorQuerySnapshot {
                actor_handle: actor,
                health_norm: 0.72,
                stamina_norm: 0.48,
                in_scene: 0,
                flags: 0,
                region_hash: 0,
                pos_xyz: [0.0; 3],
                _pad: 0,
            },
        );
        qs.core_meters.insert(actor, [0.31, 0.42, 0.53]);

        let state = Box::new(HostTrampolineState {
            intern_calls: AtomicU64::new(0),
            abort_calls: AtomicU64::new(0),
            plugin_id_hash: AtomicU64::new(0x1010),
            alive,
            rpc: Arc::new(RpcRegistry::new()),
            ui: Mutex::new(UiRegistry::default()),
            menu: Mutex::new(MenuHost::new()),
            hooks: Mutex::new(Vec::new()),
            mutable_hooks: Mutex::new(Vec::new()),
            micro_solve_hooks: Mutex::new(Vec::new()),
            empty_query_state: Arc::new(HookQueryState::default()),
            query_state: Mutex::new(Arc::new(qs)),
            deferred_actions: Mutex::new(Vec::new()),
            refused_ops: AtomicU32::new(0),
            address_table: Mutex::new(Arc::new(AddressLookupTable::default())),
            hotkeys: Mutex::new(HotkeyRegistry::new()),
            config: BTreeMap::new(),
        });
        let ctx = (&*state as *const HostTrampolineState) as *mut c_void;

        let mut val = -1.0f32;
        unsafe {
            assert_eq!(host_get_core_meter(ctx, actor, 0, &mut val), SdkStatus::Ok as u32);
            assert!((val - 0.72).abs() < 1e-5);
            assert_eq!(host_get_core_meter(ctx, actor, 1, &mut val), SdkStatus::Ok as u32);
            assert!((val - 0.48).abs() < 1e-5);
            assert_eq!(host_get_core_meter(ctx, actor, 2, &mut val), SdkStatus::Ok as u32);
            assert!((val - 0.31).abs() < 1e-5);
            assert_eq!(host_get_core_meter(ctx, actor, 3, &mut val), SdkStatus::Ok as u32);
            assert!((val - 0.42).abs() < 1e-5);
            assert_eq!(host_get_core_meter(ctx, actor, 4, &mut val), SdkStatus::Ok as u32);
            assert!((val - 0.53).abs() < 1e-5);

            val = 999.0;
            assert_eq!(
                host_get_core_meter(ctx, actor, 5, &mut val),
                SdkStatus::NotFound as u32
            );
            assert_eq!(
                host_get_core_meter(ctx, missing_actor, 0, &mut val),
                SdkStatus::NotFound as u32
            );
            assert!((val - 999.0).abs() < 1e-5);
        }
    }

    unsafe extern "C" fn sample_mutable_hook(
        _user_ctx: *mut c_void,
        event: *mut MutableHookEvent,
    ) -> u32 {
        if event.is_null() {
            return HookVerdict::Allow as u32;
        }
        unsafe {
            (*event).amount = 2.5;
        }
        HookVerdict::Modify as u32
    }

    unsafe extern "C" fn sample_rpc_echo(
        _user_ctx: *mut c_void,
        req_utf8: *const u8,
        req_len: usize,
        out_buf: *mut u8,
        out_cap: usize,
        out_written: *mut usize,
    ) -> u32 {
        let req = unsafe { std::slice::from_raw_parts(req_utf8, req_len) };
        let resp = format!("echo:{}", String::from_utf8_lossy(req));
        let bytes = resp.as_bytes();
        if !out_written.is_null() {
            unsafe { out_written.write_unaligned(bytes.len()) };
        }
        if out_buf.is_null() || out_cap < bytes.len() {
            return SdkStatus::BufferTooSmall as u32;
        }
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len()) };
        SdkStatus::Ok as u32
    }

    #[test]
    fn v09_trampolines_handle_rpc_mutable_hooks_play_clip_and_payload_hash() {
        let alive = Arc::new(AtomicBool::new(true));
        let rpc = Arc::new(RpcRegistry::new());
        let actor = crate::abi::pack_opaque_handle(15, 2);
        let mut qs = HookQueryState {
            event_payload_hash: 0xCAFE_BABE,
            ..HookQueryState::default()
        };
        qs.active_direct_clips
            .insert(actor, "clips/floss.bclip".to_string());

        let state = Box::new(HostTrampolineState {
            intern_calls: AtomicU64::new(0),
            abort_calls: AtomicU64::new(0),
            plugin_id_hash: AtomicU64::new(0xABCD),
            alive: Arc::clone(&alive),
            rpc: Arc::clone(&rpc),
            ui: Mutex::new(UiRegistry::default()),
            menu: Mutex::new(MenuHost::new()),
            hooks: Mutex::new(Vec::new()),
            mutable_hooks: Mutex::new(Vec::new()),
            micro_solve_hooks: Mutex::new(Vec::new()),
            empty_query_state: Arc::new(HookQueryState::default()),
            query_state: Mutex::new(Arc::new(qs)),
            deferred_actions: Mutex::new(Vec::new()),
            refused_ops: AtomicU32::new(0),
            address_table: Mutex::new(Arc::new(AddressLookupTable::default())),
            hotkeys: Mutex::new(HotkeyRegistry::new()),
            config: BTreeMap::new(),
        });
        let ctx = (&*state as *const HostTrampolineState) as *mut c_void;

        unsafe {
            assert_eq!(host_get_event_payload_hash(ctx), 0xCAFE_BABE);
            let fn_hash = hash_canonical_str("ping");
            assert_eq!(
                host_export_rpc(ctx, fn_hash, sample_rpc_echo, std::ptr::null_mut()),
                SdkStatus::Ok as u32
            );
            assert_eq!(host_has_export(ctx, 0xABCD, fn_hash), SdkStatus::Ok as u32);
            let req = b"native";
            let mut out = [0u8; 32];
            let mut written = 0usize;
            assert_eq!(
                host_call_export(
                    ctx,
                    0xABCD,
                    fn_hash,
                    req.as_ptr(),
                    req.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written
                ),
                SdkStatus::Ok as u32
            );
            assert_eq!(&out[..written], b"echo:native");

            // While plugin 0xABCD is active on stack, self-call via host_call_export returns Busy.
            {
                let _guard = rpc.enter_plugin(0xABCD);
                assert_eq!(
                    host_call_export(
                        ctx,
                        0xABCD,
                        fn_hash,
                        req.as_ptr(),
                        req.len(),
                        out.as_mut_ptr(),
                        out.len(),
                        &mut written
                    ),
                    SdkStatus::Busy as u32
                );
            }

            assert_eq!(
                host_register_mutable_hook(
                    ctx,
                    HookKind::OnActorDamaged as u32,
                    10,
                    sample_mutable_hook,
                    std::ptr::null_mut()
                ),
                SdkStatus::Ok as u32
            );
            assert_eq!(state.mutable_hooks.lock().unwrap().len(), 1);

            let filter = b"floss";
            assert_eq!(
                host_is_playing_clip(ctx, actor, filter.as_ptr(), filter.len()),
                SdkStatus::Ok as u32
            );
            let clip_name = b"floss";
            let desc = PlayClipDesc {
                struct_size: std::mem::size_of::<PlayClipDesc>() as u32,
                flags: PLAY_CLIP_FLAG_LOOP_SET | PLAY_CLIP_FLAG_LOOP_VAL,
                actor_handle: actor,
                clip_ref_utf8: clip_name.as_ptr(),
                clip_ref_len: clip_name.len(),
                bone_mask_hash: 0,
                rate: 1.0,
                blend_in_sec: 0.25,
                blend_out_sec: 0.25,
                duration_sec: 0.0,
            };
            assert_eq!(host_play_clip(ctx, &desc), SdkStatus::Ok as u32);
            assert_eq!(host_stop_clip(ctx, actor, 0.2), SdkStatus::Ok as u32);
            assert_eq!(state.deferred_actions.lock().unwrap().len(), 2);

            let bone = b"SKEL_R_Hand";
            let grab_desc = DirectTouchGrabDesc {
                struct_size: std::mem::size_of::<DirectTouchGrabDesc>() as u32,
                _pad0: 0,
                scene_handle: 55,
                actor_handle: actor,
                bone_name_utf8: bone.as_ptr(),
                bone_name_len: bone.len(),
                target_world: [0.3, -0.4, 1.2],
                stiffness_scale: 1.25,
            };
            assert_eq!(host_direct_touch_grab(ctx, &grab_desc), SdkStatus::Ok as u32);
            assert_eq!(
                host_direct_touch_grab(ctx, std::ptr::null()),
                SdkStatus::InvalidHandle as u32
            );
            assert_eq!(
                host_direct_touch_grab(
                    ctx,
                    &DirectTouchGrabDesc {
                        stiffness_scale: -1.0,
                        ..grab_desc
                    }
                ),
                SdkStatus::InvalidHandle as u32
            );

            assert_eq!(
                host_direct_touch_release(ctx, 55, actor, bone.as_ptr(), bone.len()),
                SdkStatus::Ok as u32
            );
            assert_eq!(
                host_direct_touch_release(ctx, 0, actor, bone.as_ptr(), bone.len()),
                SdkStatus::InvalidHandle as u32
            );

            let imp_desc = DirectTouchImpulseDesc {
                struct_size: std::mem::size_of::<DirectTouchImpulseDesc>() as u32,
                _pad0: 0,
                scene_handle: 55,
                actor_handle: actor,
                bone_name_utf8: bone.as_ptr(),
                bone_name_len: bone.len(),
                impulse_ns: [4.0, 0.0, 2.0],
                _pad1: 0,
            };
            assert_eq!(
                host_direct_touch_impulse(ctx, &imp_desc),
                SdkStatus::Ok as u32
            );
            assert_eq!(
                host_direct_touch_impulse(
                    ctx,
                    &DirectTouchImpulseDesc {
                        impulse_ns: [f32::NAN, 0.0, 0.0],
                        ..imp_desc
                    }
                ),
                SdkStatus::InvalidHandle as u32
            );

            let tether_desc = XpbdTetherDesc {
                struct_size: std::mem::size_of::<XpbdTetherDesc>() as u32,
                flags: XPBD_TETHER_FLAG_UNILATERAL_SLACK | XPBD_TETHER_FLAG_HAS_ROPE_SLOT,
                scene_handle: 55,
                tether_id: 99,
                actor_handle: actor,
                bone_name_utf8: bone.as_ptr(),
                bone_name_len: bone.len(),
                anchor_world: [0.0, -1.0, 1.3],
                max_length_m: 0.45,
                compliance: 0.002,
                visual_rope_slot: 2,
            };
            assert_eq!(
                host_upsert_xpbd_tether(ctx, &tether_desc),
                SdkStatus::Ok as u32
            );
            assert_eq!(
                host_upsert_xpbd_tether(
                    ctx,
                    &XpbdTetherDesc {
                        max_length_m: -0.1,
                        ..tether_desc
                    }
                ),
                SdkStatus::InvalidHandle as u32
            );
            assert_eq!(host_remove_xpbd_tether(ctx, 55, 99), SdkStatus::Ok as u32);
            assert_eq!(
                host_remove_xpbd_tether(ctx, 55, 0),
                SdkStatus::InvalidHandle as u32
            );

            let actions = state.deferred_actions.lock().unwrap();
            assert_eq!(actions.len(), 7);
        }
    }

    fn trampoline_state_with_query(
        alive: &Arc<AtomicBool>,
        qs: HookQueryState,
    ) -> Box<HostTrampolineState> {
        Box::new(HostTrampolineState {
            intern_calls: AtomicU64::new(0),
            abort_calls: AtomicU64::new(0),
            plugin_id_hash: AtomicU64::new(0xC0DE),
            alive: Arc::clone(alive),
            rpc: Arc::new(RpcRegistry::new()),
            ui: Mutex::new(UiRegistry::default()),
            menu: Mutex::new(MenuHost::new()),
            hooks: Mutex::new(Vec::new()),
            mutable_hooks: Mutex::new(Vec::new()),
            micro_solve_hooks: Mutex::new(Vec::new()),
            empty_query_state: Arc::new(HookQueryState::outside_hooks()),
            query_state: Mutex::new(Arc::new(qs)),
            deferred_actions: Mutex::new(Vec::new()),
            refused_ops: AtomicU32::new(0),
            address_table: Mutex::new(Arc::new(AddressLookupTable::default())),
            hotkeys: Mutex::new(HotkeyRegistry::new()),
            config: BTreeMap::new(),
        })
    }

    fn play_clip_desc(actor: u64, clip_ref: &str) -> PlayClipDesc {
        PlayClipDesc {
            struct_size: std::mem::size_of::<PlayClipDesc>() as u32,
            flags: 0,
            actor_handle: actor,
            clip_ref_utf8: clip_ref.as_ptr(),
            clip_ref_len: clip_ref.len(),
            rate: 1.0,
            blend_in_sec: 0.1,
            blend_out_sec: 0.1,
            duration_sec: 0.0,
            bone_mask_hash: 0,
        }
    }

    /// The host vtable exactly as a plugin compiled against ABI v0.10 declared it: the
    /// 16-byte header and 35 function slots. Frozen here; never edit it to match the host.
    #[repr(C)]
    struct HostApiVTableV0_10 {
        abi_major: u16,
        abi_minor: u16,
        struct_size: u32,
        host_ctx: *mut c_void,
        slots: [usize; 35],
    }
    const V0_10_SLOT_GET_WORLD_TICK: usize = 11;
    const V0_10_SLOT_SET_GARMENT_STATE: usize = 20;
    const V0_10_SLOT_PLAY_CLIP: usize = 26;
    const V0_10_SLOT_REMOVE_XPBD_TETHER: usize = 34;

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn a_plugin_built_against_v0_10_still_loads_and_calls_through_the_v0_11_vtable() {
        use backlot_bridge::CapabilitySet;

        let alive = Arc::new(AtomicBool::new(true));
        let actor = crate::abi::pack_opaque_handle(9, 3);
        let state = trampoline_state_with_query(
            &alive,
            HookQueryState {
                world_tick: 4242,
                live_capabilities: Some(CapabilitySet::ALL),
                ..HookQueryState::default()
            },
        );
        let ctx = (&*state as *const HostTrampolineState) as *mut c_void;
        let vtable = build_host_vtable(ctx);

        // What the plugin does in `plugin_query_info` and `plugin_init`: report its own
        // version, then require the host's major version and a struct at least as large as
        // the one it was built with. Both hold against the larger v0.11 vtable.
        assert_eq!(
            validate_plugin_abi(&PluginInfo {
                abi_major: 0,
                abi_minor: 10,
                struct_size: std::mem::size_of::<PluginInfo>() as u32,
                plugin_id_hash: hash_canonical_str("acme.built-against-v0.10"),
                name_utf8: std::ptr::null(),
                name_len: 0,
            }),
            Ok(())
        );
        assert_eq!(std::mem::size_of::<HostApiVTableV0_10>(), 16 + 35 * 8);
        assert_eq!(
            std::mem::size_of::<HostApiVTable>(),
            std::mem::size_of::<HostApiVTableV0_10>() + 4 * 8
        );
        // SAFETY: `HostApiVTable` is `repr(C)` and starts with the v0.10 layout (asserted
        // field by field in `backlot-plugin-abi`), so its prefix is a valid v0.10 vtable.
        let seen = unsafe { &*((&vtable as *const HostApiVTable).cast::<HostApiVTableV0_10>()) };
        assert_eq!(seen.abi_major, 0);
        assert_eq!(seen.abi_minor, 12);
        assert!(seen.struct_size as usize >= std::mem::size_of::<HostApiVTableV0_10>());
        assert_eq!(seen.host_ctx, ctx);
        assert!(seen.slots.iter().all(|slot| *slot != 0));

        // Calls through the slots the plugin knows land on the same functions as before.
        type GetWorldTick = unsafe extern "C" fn(*mut c_void) -> u64;
        type SetGarmentState = extern "C" fn(*mut c_void, u64, u8, u8) -> i32;
        type PlayClip = unsafe extern "C" fn(*mut c_void, *const PlayClipDesc) -> u32;
        type RemoveXpbdTether = unsafe extern "C" fn(*mut c_void, u64, u64) -> u32;
        // SAFETY: each slot holds a non-null function pointer of the type the v0.10 header
        // declares for it; the offsets are frozen by the layout test.
        unsafe {
            let get_world_tick: GetWorldTick =
                std::mem::transmute(seen.slots[V0_10_SLOT_GET_WORLD_TICK]);
            assert_eq!(get_world_tick(seen.host_ctx), 4242);

            let set_garment_state: SetGarmentState =
                std::mem::transmute(seen.slots[V0_10_SLOT_SET_GARMENT_STATE]);
            assert_eq!(
                set_garment_state(seen.host_ctx, actor, 3, 2),
                SdkStatus::Ok as i32
            );

            let play_clip: PlayClip = std::mem::transmute(seen.slots[V0_10_SLOT_PLAY_CLIP]);
            let desc = play_clip_desc(actor, "clips/wave.bclip");
            assert_eq!(play_clip(seen.host_ctx, &desc), SdkStatus::Ok as u32);

            let remove_tether: RemoveXpbdTether =
                std::mem::transmute(seen.slots[V0_10_SLOT_REMOVE_XPBD_TETHER]);
            assert_eq!(remove_tether(seen.host_ctx, 77, 5), SdkStatus::Ok as u32);
        }
        assert_eq!(state.deferred_actions.lock().unwrap().len(), 3);

        // On a backend that cannot do the op, the old plugin gets a status it does not know
        // by name. It is non-zero, which every version treats as "did not work".
        *state.query_state.lock().unwrap() = Arc::new(HookQueryState {
            live_capabilities: Some(CapabilitySet::EMPTY),
            ..HookQueryState::default()
        });
        let set_garment_state: SetGarmentState =
            unsafe { std::mem::transmute(seen.slots[V0_10_SLOT_SET_GARMENT_STATE]) };
        let status = set_garment_state(seen.host_ctx, actor, 3, 2);
        assert_ne!(status, SdkStatus::Ok as i32);
        assert_eq!(status, SdkStatus::Unsupported as i32);
        assert_eq!(state.deferred_actions.lock().unwrap().len(), 3);
    }

    #[test]
    fn query_capability_answers_from_the_live_backend_and_refuses_unsupported_ops() {
        use backlot_bridge::{BridgeOp, Capability, CapabilitySet};

        let alive = Arc::new(AtomicBool::new(true));
        let actor = crate::abi::pack_opaque_handle(9, 3);
        let live = CapabilitySet::EMPTY
            .with(Capability::GameCommands)
            .with(Capability::WorldProbe);
        let state = trampoline_state_with_query(
            &alive,
            HookQueryState {
                live_capabilities: Some(live),
                ..HookQueryState::default()
            },
        );
        let ctx = (&*state as *const HostTrampolineState) as *mut c_void;
        let vtable = build_host_vtable(ctx);
        let query = vtable.query_capability.expect("v0.11 host provides query_capability");
        let ok = SdkStatus::Ok as u32;
        let unsupported = SdkStatus::Unsupported as u32;

        // Every capability id answers for itself; an id this host does not know is
        // unsupported rather than an error, so a newer plugin can ask an older host.
        unsafe {
            for cap in Capability::ALL {
                let expected = if live.contains(cap) { ok } else { unsupported };
                assert_eq!(query(ctx, cap.id()), expected, "{}", cap.name());
            }
            assert_eq!(query(ctx, crate::abi::CAPABILITY_WORLD_PROBE), ok);
            assert_eq!(query(ctx, crate::abi::CAPABILITY_GARMENT_STATE), unsupported);
            assert_eq!(query(ctx, 0), unsupported);
            assert_eq!(query(ctx, 9999), unsupported);
            assert_eq!(query(std::ptr::null_mut(), 1), SdkStatus::InternalError as u32);
        }

        // A garment state and a `.bclip` are refused at enqueue time: `Unsupported`, nothing
        // staged. Bad arguments are still reported as bad arguments first.
        assert_eq!(
            host_set_garment_state(ctx, actor, 3, 2),
            SdkStatus::Unsupported as i32
        );
        assert_eq!(
            host_set_garment_state(ctx, actor, 99, 2),
            SdkStatus::InvalidHandle as i32
        );
        let bclip = play_clip_desc(actor, "clips/wave.bclip");
        let native = play_clip_desc(actor, "amb_misc@dance|idle_a");
        let no_actor = play_clip_desc(0, "clips/wave.bclip");
        unsafe {
            assert_eq!(host_play_clip(ctx, &bclip), unsupported);
            assert_eq!(host_play_clip(ctx, &no_actor), SdkStatus::InvalidHandle as u32);
            // A native clip only needs natives to reach the game, which this backend has.
            assert_eq!(host_play_clip(ctx, &native), ok);
        }
        assert_eq!(state.deferred_actions.lock().unwrap().len(), 1);
        let refused = OpReport::from_unsupported_bits(state.refused_ops.load(Ordering::Relaxed));
        assert_eq!(
            refused.unsupported_ops().collect::<Vec<_>>(),
            vec![BridgeOp::BonePoseOverrides, BridgeOp::GarmentState]
        );

        // Without natives nothing can be played at all.
        *state.query_state.lock().unwrap() = Arc::new(HookQueryState {
            live_capabilities: Some(CapabilitySet::EMPTY),
            ..HookQueryState::default()
        });
        unsafe {
            assert_eq!(host_play_clip(ctx, &native), unsupported);
            assert_eq!(query(ctx, crate::abi::CAPABILITY_GAME_COMMANDS), unsupported);
        }

        // A host that never published capabilities (an offline harness) refuses nothing.
        *state.query_state.lock().unwrap() = Arc::new(HookQueryState::default());
        unsafe {
            assert_eq!(query(ctx, crate::abi::CAPABILITY_GARMENT_STATE), ok);
            assert_eq!(host_play_clip(ctx, &bclip), ok);
        }
        assert_eq!(host_set_garment_state(ctx, actor, 3, 2), SdkStatus::Ok as i32);

        // After unload the context is dead: an error, never a capability answer.
        alive.store(false, Ordering::Release);
        assert_eq!(
            unsafe { query(ctx, crate::abi::CAPABILITY_WORLD_PROBE) },
            SdkStatus::InternalError as u32
        );
    }

    #[test]
    fn refused_ops_reach_the_dispatch_context_and_nothing_is_supported_outside_a_hook() {
        use backlot_bridge::{BridgeOp, Capability, CapabilitySet};

        let alive = Arc::new(AtomicBool::new(true));
        let actor = crate::abi::pack_opaque_handle(9, 3);
        // Outside a hook the plugin sees the empty state: nothing is supported.
        let state = trampoline_state_with_query(&alive, HookQueryState::outside_hooks());
        let ctx_ptr = (&*state as *const HostTrampolineState) as *mut c_void;
        let state_addr = ctx_ptr as usize;
        assert_eq!(
            host_query_capability(ctx_ptr, crate::abi::CAPABILITY_WORLD_PROBE),
            SdkStatus::Unsupported as u32
        );

        // Inside a hook the host's published set applies, and what was refused there is
        // handed to the dispatch context when the hook returns.
        let mut hctx = HookDispatchContext::with_query_state(
            vec![77],
            HookQueryState {
                live_capabilities: Some(
                    CapabilitySet::ALL.without(Capability::GarmentState),
                ),
                ..HookQueryState::default()
            },
        );
        let statuses = run_native_trampoline_scope(&alive, state_addr, &mut hctx, || {
            (
                host_query_capability(ctx_ptr, crate::abi::CAPABILITY_WORLD_PROBE),
                host_set_garment_state(ctx_ptr, actor, 3, 2),
                host_set_spring_bone_scale(ctx_ptr, 77, 1.5),
            )
        })
        .unwrap();
        assert_eq!(
            statuses,
            (
                SdkStatus::Ok as u32,
                SdkStatus::Unsupported as i32,
                SdkStatus::Ok as i32
            )
        );
        let refused = hctx.take_refused_ops();
        assert_eq!(
            refused.unsupported_ops().collect::<Vec<_>>(),
            vec![BridgeOp::GarmentState]
        );
        assert!(hctx.take_refused_ops().is_empty());
        assert_eq!(
            hctx.drain_actions(),
            vec![DeferredPluginAction::SetSpringBoneScale {
                scene: 77,
                scale: 1.5,
            }]
        );

        // Back outside the hook: unsupported again, and nothing left over for the next one.
        assert_eq!(
            host_query_capability(ctx_ptr, crate::abi::CAPABILITY_WORLD_PROBE),
            SdkStatus::Unsupported as u32
        );
        let mut next = HookDispatchContext::with_query_state(Vec::new(), HookQueryState::default());
        run_native_trampoline_scope(&alive, state_addr, &mut next, || ()).unwrap();
        assert!(next.take_refused_ops().is_empty());
    }
}
