use std::ffi::c_void;

use backlot_plugin_abi::{
    hash_canonical_str, HostApiVTable, HookEvent, HookKind, HotkeyDesc, MenuItemDesc, MenuTabDesc,
    NativeHookFn, SdkStatus,
};

/// Safe idiomatic Rust wrapper over `HostApiVTable` v0.8 for native `.dll` plugins.
pub struct HostApi<'a> {
    vt: &'a HostApiVTable,
}

impl<'a> HostApi<'a> {
    /// Decode quantized elapsed seconds from `HookEvent::param_hash` on periodic tick hooks
    /// (`OnTick1Hz`, `OnTickSim`, `OnFrame`).
    pub fn event_delta_sec(ev: &HookEvent) -> f32 {
        ev.delta_sec()
    }
    /// # Safety
    /// `vt` must remain valid for the duration of `'a`.
    pub unsafe fn from_raw(vt: &'a HostApiVTable) -> Self {
        Self { vt }
    }

    pub fn intern(&self, s: &str) -> u64 {
        unsafe { (self.vt.intern_str)(self.vt.host_ctx, s.as_ptr(), s.len()) }
    }

    pub fn world_tick(&self) -> u64 {
        unsafe { (self.vt.get_world_tick)(self.vt.host_ctx) }
    }

    pub fn register_hook(
        &self,
        kind: HookKind,
        priority: i32,
        cb: NativeHookFn,
        user_ctx: *mut c_void,
    ) -> SdkStatus {
        let raw = unsafe {
            (self.vt.register_hook)(self.vt.host_ctx, kind as u32, priority, cb, user_ctx)
        };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn resolve_address(&self, address_id: u64) -> Option<u64> {
        let mut va = 0u64;
        let raw = unsafe { (self.vt.resolve_address_id)(self.vt.host_ctx, address_id, &mut va) };
        (raw == SdkStatus::Ok as u32).then_some(va)
    }

    pub fn resolve_native(&self, canonical_hash: u64) -> Option<u64> {
        let mut mapped = 0u64;
        let raw = unsafe {
            (self.vt.resolve_native_hash)(self.vt.host_ctx, canonical_hash, &mut mapped)
        };
        (raw == SdkStatus::Ok as u32).then_some(mapped)
    }

    pub fn register_hotkey(
        &self,
        action_id: &str,
        label: &str,
        default_vk: u32,
        modifiers: u32,
        allow_conflict: bool,
    ) -> SdkStatus {
        let desc = HotkeyDesc {
            action_id_hash: hash_canonical_str(action_id),
            default_vk,
            modifiers,
            label_utf8: label.as_ptr(),
            label_len: label.len(),
            allow_conflict: u32::from(allow_conflict),
            _pad: 0,
        };
        let raw = unsafe { (self.vt.register_hotkey)(self.vt.host_ctx, &desc) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn register_menu_tab(&self, tab_id: &str, title: &str, priority: i32) -> SdkStatus {
        let desc = MenuTabDesc {
            tab_id_hash: hash_canonical_str(tab_id),
            title_utf8: title.as_ptr(),
            title_len: title.len(),
            priority,
            _pad: 0,
        };
        let raw = unsafe { (self.vt.register_menu_tab)(self.vt.host_ctx, &desc) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn register_menu_toggle(
        &self,
        tab_id: &str,
        item_id: &str,
        label: &str,
        default_bool: bool,
        priority: i32,
    ) -> SdkStatus {
        let desc = MenuItemDesc {
            item_id_hash: hash_canonical_str(item_id),
            tab_id_hash: hash_canonical_str(tab_id),
            label_utf8: label.as_ptr(),
            label_len: label.len(),
            kind: 1,
            default_bool: u32::from(default_bool),
            default_f32: 0.0,
            min_f32: 0.0,
            max_f32: 1.0,
            step_f32: 0.0,
            priority,
            _pad: 0,
        };
        let raw = unsafe { (self.vt.register_menu_item)(self.vt.host_ctx, &desc) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }
}
