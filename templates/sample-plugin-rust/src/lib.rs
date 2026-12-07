//! Starter Rust `cdylib` plugin targeting the zero-dependency `backlot-plugin-abi` C-ABI v0.12.
//! Export `plugin_query_info`, `plugin_init`, and optional `plugin_shutdown` with `extern "C"`.

pub mod backlot_wrapper;

use std::ffi::c_void;

use backlot_plugin_abi::{
    hash_canonical_str, HookEvent, HookKind, HookResult, HostApiVTable, HudMeterDesc,
    MenuItemDesc, MenuTabDesc, PluginInfo, PromptDesc, RadialEntryDesc, SdkStatus, ABI_MAJOR,
    ABI_MINOR,
};

static PLUGIN_NAME: &[u8] = b"acme.sample-rust-plugin";

unsafe extern "C" fn on_prompt_selected(
    _user_ctx: *mut c_void,
    event: *const HookEvent,
) -> u32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if event.is_null() {
            return HookResult::PassThrough as u32;
        }
        HookResult::PassThrough as u32
    }))
    .unwrap_or(HookResult::PassThrough as u32)
}

/// Query plugin metadata and ABI version.
///
/// # Safety
/// `out_info` must either be null or point to writable, aligned memory of at least
/// `out_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn plugin_query_info(out_info: *mut PluginInfo, out_size: usize) -> u32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if out_info.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        if out_size < std::mem::size_of::<PluginInfo>() {
            return SdkStatus::BufferTooSmall as u32;
        }
        unsafe {
            out_info.write(PluginInfo {
                abi_major: ABI_MAJOR,
                abi_minor: ABI_MINOR,
                struct_size: std::mem::size_of::<PluginInfo>() as u32,
                plugin_id_hash: hash_canonical_str("acme.sample-rust-plugin"),
                name_utf8: PLUGIN_NAME.as_ptr(),
                name_len: PLUGIN_NAME.len(),
            });
        }
        SdkStatus::Ok as u32
    }))
    .unwrap_or(SdkStatus::InternalError as u32)
}

/// Initialize the plugin against the host API vtable.
///
/// # Safety
/// `host` must either be null or point to a valid, aligned [`HostApiVTable`] for the
/// duration of this call.
#[no_mangle]
pub unsafe extern "C" fn plugin_init(host: *const HostApiVTable) -> u32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if host.is_null() {
            return SdkStatus::InvalidHandle as u32;
        }
        let api = unsafe { &*host };
        if api.abi_major != ABI_MAJOR
            || (api.struct_size as usize) < std::mem::size_of::<HostApiVTable>()
        {
            return SdkStatus::AbiMismatch as u32;
        }
        let key = b"needs:composure";
        let meter_key_hash = unsafe { (api.intern_str)(api.host_ctx, key.as_ptr(), key.len()) };

        let prompt_label = b"Friendly Greeting";
        let prompt_hint = b"E";
        let prompt = PromptDesc {
            id_hash: hash_canonical_str("acme.rust.prompt.greet"),
            scene_hash: hash_canonical_str("scene:greeting"),
            label_utf8: prompt_label.as_ptr(),
            label_len: prompt_label.len(),
            input_hint_utf8: prompt_hint.as_ptr(),
            input_hint_len: prompt_hint.len(),
            priority: 10,
            _pad: 0,
        };
        let s1 = unsafe { (api.register_prompt)(api.host_ctx, &prompt) };
        if s1 != SdkStatus::Ok as u32 {
            return s1;
        }

        let radial_label = b"Wave Hello";
        let radial = RadialEntryDesc {
            id_hash: hash_canonical_str("acme.rust.radial.wave"),
            category_hash: hash_canonical_str("social"),
            action_hash: hash_canonical_str("action:wave"),
            label_utf8: radial_label.as_ptr(),
            label_len: radial_label.len(),
            priority: 10,
            _pad: 0,
        };
        let s2 = unsafe { (api.register_radial_entry)(api.host_ctx, &radial) };
        if s2 != SdkStatus::Ok as u32 {
            return s2;
        }

        let meter_label = b"Composure";
        let meter = HudMeterDesc {
            id_hash: hash_canonical_str("acme.rust.meter.composure"),
            meter_key_hash,
            label_utf8: meter_label.as_ptr(),
            label_len: meter_label.len(),
            value_norm: 0.85,
            visible: 1,
        };
        let s3 = unsafe { (api.set_hud_meter)(api.host_ctx, &meter) };
        if s3 != SdkStatus::Ok as u32 {
            return s3;
        }

        let tab_title = b"Sample Rust Plugin";
        let tab = MenuTabDesc {
            tab_id_hash: hash_canonical_str("acme.rust.tab"),
            title_utf8: tab_title.as_ptr(),
            title_len: tab_title.len(),
            priority: 10,
            _pad: 0,
        };
        let s4 = unsafe { (api.register_menu_tab)(api.host_ctx, &tab) };
        if s4 != SdkStatus::Ok as u32 {
            return s4;
        }

        let item_label = b"Enable Greeting";
        let item = MenuItemDesc {
            item_id_hash: hash_canonical_str("acme.rust.item.enable"),
            tab_id_hash: tab.tab_id_hash,
            label_utf8: item_label.as_ptr(),
            label_len: item_label.len(),
            kind: 1,
            default_bool: 1,
            default_f32: 0.0,
            min_f32: 0.0,
            max_f32: 1.0,
            step_f32: 0.1,
            priority: 10,
            _pad: 0,
        };
        let s5 = unsafe { (api.register_menu_item)(api.host_ctx, &item) };
        if s5 != SdkStatus::Ok as u32 {
            return s5;
        }

        let wrapper = unsafe { backlot_wrapper::HostApi::from_raw(&api) };
        let _ = wrapper.register_hotkey(
            "acme.rust.quick_action",
            "Sample Rust Hotkey (F6)",
            0x75,
            0,
            false,
        );

        unsafe {
            (api.register_hook)(
                api.host_ctx,
                HookKind::OnPromptSelected as u32,
                10,
                on_prompt_selected,
                std::ptr::null_mut(),
            )
        }
    }))
    .unwrap_or(SdkStatus::InternalError as u32)
}

/// Optional shutdown export invoked before library unload (ABI v0.3+).
#[no_mangle]
pub extern "C" fn plugin_shutdown() {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {}));
}
