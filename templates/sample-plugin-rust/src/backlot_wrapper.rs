use std::ffi::c_void;

use backlot_plugin_abi::{
    hash_canonical_str, DirectTouchGrabDesc, DirectTouchImpulseDesc, HostApiVTable, HookEvent,
    HookKind, HotkeyDesc, MenuItemDesc, MenuTabDesc, NativeHookFn, NativeMutableHookFn,
    NativeRpcFn, PlayClipDesc, SdkStatus, XpbdTetherDesc, PLAY_CLIP_FLAG_ADDITIVE_SET,
    PLAY_CLIP_FLAG_ADDITIVE_VAL, PLAY_CLIP_FLAG_LOOP_SET, PLAY_CLIP_FLAG_LOOP_VAL,
    XPBD_TETHER_FLAG_HAS_ROPE_SLOT, XPBD_TETHER_FLAG_UNILATERAL_SLACK,
};

/// Safe idiomatic Rust wrapper over `HostApiVTable` v0.12 (`v0.11` methods + v0.12 raw vtable access) for native `.dll` plugins.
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

    pub fn register_mutable_hook(
        &self,
        kind: HookKind,
        priority: i32,
        cb: NativeMutableHookFn,
        user_ctx: *mut c_void,
    ) -> SdkStatus {
        let Some(f) = self.vt.register_mutable_hook else {
            return SdkStatus::AbiMismatch;
        };
        let raw = unsafe { f(self.vt.host_ctx, kind as u32, priority, cb, user_ctx) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn export_rpc(&self, fn_name: &str, cb: NativeRpcFn, user_ctx: *mut c_void) -> SdkStatus {
        let Some(f) = self.vt.export_rpc else {
            return SdkStatus::AbiMismatch;
        };
        let raw = unsafe { f(self.vt.host_ctx, hash_canonical_str(fn_name), cb, user_ctx) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn call_export(
        &self,
        plugin_id: &str,
        fn_name: &str,
        payload: &str,
    ) -> Result<String, SdkStatus> {
        let Some(f) = self.vt.call_export else {
            return Err(SdkStatus::AbiMismatch);
        };
        let p_hash = hash_canonical_str(plugin_id);
        let f_hash = hash_canonical_str(fn_name);
        let mut buf = vec![0u8; 256];
        let mut written = 0usize;
        let mut raw = unsafe {
            f(
                self.vt.host_ctx,
                p_hash,
                f_hash,
                payload.as_ptr(),
                payload.len(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
            )
        };
        if raw == SdkStatus::BufferTooSmall as u32 && written > buf.len() {
            buf.resize(written, 0);
            raw = unsafe {
                f(
                    self.vt.host_ctx,
                    p_hash,
                    f_hash,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                )
            };
        }
        let status = SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError);
        if status != SdkStatus::Ok {
            return Err(status);
        }
        buf.truncate(written);
        String::from_utf8(buf).map_err(|_| SdkStatus::InternalError)
    }

    pub fn has_export(&self, plugin_id: &str, fn_name: &str) -> bool {
        let Some(f) = self.vt.has_export else {
            return false;
        };
        let raw = unsafe {
            f(
                self.vt.host_ctx,
                hash_canonical_str(plugin_id),
                hash_canonical_str(fn_name),
            )
        };
        raw == SdkStatus::Ok as u32
    }

    #[allow(clippy::too_many_arguments)]
    pub fn play_clip(
        &self,
        actor_handle: u64,
        clip_ref: &str,
        looping: Option<bool>,
        rate: f32,
        blend_in_sec: f32,
        blend_out_sec: f32,
        bone_mask_hash: u64,
        additive: Option<bool>,
        duration_sec: Option<f32>,
    ) -> SdkStatus {
        let Some(f) = self.vt.play_clip else {
            return SdkStatus::AbiMismatch;
        };
        let mut flags = 0u32;
        if let Some(l) = looping {
            flags |= PLAY_CLIP_FLAG_LOOP_SET;
            if l {
                flags |= PLAY_CLIP_FLAG_LOOP_VAL;
            }
        }
        if let Some(a) = additive {
            flags |= PLAY_CLIP_FLAG_ADDITIVE_SET;
            if a {
                flags |= PLAY_CLIP_FLAG_ADDITIVE_VAL;
            }
        }
        let desc = PlayClipDesc {
            struct_size: std::mem::size_of::<PlayClipDesc>() as u32,
            flags,
            actor_handle,
            clip_ref_utf8: clip_ref.as_ptr(),
            clip_ref_len: clip_ref.len(),
            bone_mask_hash,
            rate,
            blend_in_sec,
            blend_out_sec,
            duration_sec: duration_sec.unwrap_or(0.0),
        };
        let raw = unsafe { f(self.vt.host_ctx, &desc) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn stop_clip(&self, actor_handle: u64, blend_out_sec: Option<f32>) -> SdkStatus {
        let Some(f) = self.vt.stop_clip else {
            return SdkStatus::AbiMismatch;
        };
        let raw = unsafe { f(self.vt.host_ctx, actor_handle, blend_out_sec.unwrap_or(-1.0)) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn is_playing_clip(&self, actor_handle: u64, clip_filter: Option<&str>) -> bool {
        let Some(f) = self.vt.is_playing_clip else {
            return false;
        };
        let filter = clip_filter.unwrap_or("");
        let raw = unsafe {
            f(
                self.vt.host_ctx,
                actor_handle,
                filter.as_ptr(),
                filter.len(),
            )
        };
        raw == SdkStatus::Ok as u32
    }

    pub fn event_payload_hash(&self) -> u64 {
        let Some(f) = self.vt.get_event_payload_hash else {
            return 0;
        };
        unsafe { f(self.vt.host_ctx) }
    }

    pub fn direct_touch_grab(
        &self,
        scene_handle: u64,
        actor_handle: u64,
        bone_name: &str,
        target_world: [f32; 3],
        stiffness_scale: f32,
    ) -> SdkStatus {
        let Some(f) = self.vt.direct_touch_grab else {
            return SdkStatus::AbiMismatch;
        };
        let desc = DirectTouchGrabDesc {
            struct_size: std::mem::size_of::<DirectTouchGrabDesc>() as u32,
            _pad0: 0,
            scene_handle,
            actor_handle,
            bone_name_utf8: bone_name.as_ptr(),
            bone_name_len: bone_name.len(),
            target_world,
            stiffness_scale,
        };
        let raw = unsafe { f(self.vt.host_ctx, &desc) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn direct_touch_release(
        &self,
        scene_handle: u64,
        actor_handle: u64,
        bone_name: &str,
    ) -> SdkStatus {
        let Some(f) = self.vt.direct_touch_release else {
            return SdkStatus::AbiMismatch;
        };
        let raw = unsafe {
            f(
                self.vt.host_ctx,
                scene_handle,
                actor_handle,
                bone_name.as_ptr(),
                bone_name.len(),
            )
        };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn direct_touch_impulse(
        &self,
        scene_handle: u64,
        actor_handle: u64,
        bone_name: &str,
        impulse_ns: [f32; 3],
    ) -> SdkStatus {
        let Some(f) = self.vt.direct_touch_impulse else {
            return SdkStatus::AbiMismatch;
        };
        let desc = DirectTouchImpulseDesc {
            struct_size: std::mem::size_of::<DirectTouchImpulseDesc>() as u32,
            _pad0: 0,
            scene_handle,
            actor_handle,
            bone_name_utf8: bone_name.as_ptr(),
            bone_name_len: bone_name.len(),
            impulse_ns,
            _pad1: 0,
        };
        let raw = unsafe { f(self.vt.host_ctx, &desc) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_xpbd_tether(
        &self,
        scene_handle: u64,
        tether_id: u64,
        actor_handle: u64,
        bone_name: &str,
        anchor_world: [f32; 3],
        max_length_m: f32,
        compliance: f32,
        unilateral_slack: bool,
        visual_rope_slot: Option<u32>,
    ) -> SdkStatus {
        let Some(f) = self.vt.upsert_xpbd_tether else {
            return SdkStatus::AbiMismatch;
        };
        let mut flags = 0u32;
        if unilateral_slack {
            flags |= XPBD_TETHER_FLAG_UNILATERAL_SLACK;
        }
        if visual_rope_slot.is_some() {
            flags |= XPBD_TETHER_FLAG_HAS_ROPE_SLOT;
        }
        let desc = XpbdTetherDesc {
            struct_size: std::mem::size_of::<XpbdTetherDesc>() as u32,
            flags,
            scene_handle,
            tether_id,
            actor_handle,
            bone_name_utf8: bone_name.as_ptr(),
            bone_name_len: bone_name.len(),
            anchor_world,
            max_length_m,
            compliance,
            visual_rope_slot: visual_rope_slot.unwrap_or(0),
        };
        let raw = unsafe { f(self.vt.host_ctx, &desc) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    pub fn remove_xpbd_tether(&self, scene_handle: u64, tether_id: u64) -> SdkStatus {
        let Some(f) = self.vt.remove_xpbd_tether else {
            return SdkStatus::AbiMismatch;
        };
        let raw = unsafe { f(self.vt.host_ctx, scene_handle, tether_id) };
        SdkStatus::from_u32(raw).unwrap_or(SdkStatus::InternalError)
    }

    /// True if the live backend supports `capability_id` (a `backlot_plugin_abi::CAPABILITY_*`
    /// id) right now. Ask from a hook: the answer follows the game's state, and nothing is
    /// supported in `plugin_init`. A host older than v0.11 cannot answer, so this is `false`.
    pub fn supports(&self, capability_id: u32) -> bool {
        if self.vt.abi_minor < 11 {
            return false;
        }
        let Some(f) = self.vt.query_capability else {
            return false;
        };
        unsafe { f(self.vt.host_ctx, capability_id) == SdkStatus::Ok as u32 }
    }
}
