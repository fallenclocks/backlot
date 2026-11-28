//! Starter Rust `cdylib` plugin targeting the versioned `backlot-sdk` C-ABI.
//! Export `plugin_query_info` and `plugin_init` with `extern "C"`.

use backlot_bridge::hash_canonical_str;
use backlot_sdk::{
    HostApiVTable, HudMeterDesc, PluginInfo, PromptDesc, RadialEntryDesc, SdkStatus, ABI_MAJOR,
    ABI_MINOR,
};

static PLUGIN_NAME: &[u8] = b"acme.sample-rust-plugin";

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
        unsafe { (api.set_hud_meter)(api.host_ctx, &meter) }
    }))
    .unwrap_or(SdkStatus::InternalError as u32)
}
