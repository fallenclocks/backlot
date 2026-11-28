//! Starter Rust `cdylib` plugin targeting the versioned `backlot-sdk` C-ABI.
//! Export `plugin_query_info` and `plugin_init` with `extern "C"`.

use backlot_bridge::hash_canonical_str;
use backlot_sdk::{HostApiVTable, PluginInfo, SdkStatus, ABI_MAJOR, ABI_MINOR};

static PLUGIN_NAME: &[u8] = b"acme.sample-rust-plugin";

#[no_mangle]
pub unsafe extern "C" fn plugin_query_info(out_info: *mut PluginInfo, out_size: usize) -> u32 {
    if out_info.is_null() {
        return SdkStatus::InvalidHandle as u32;
    }
    if out_size < std::mem::size_of::<PluginInfo>() {
        return SdkStatus::BufferTooSmall as u32;
    }
    out_info.write(PluginInfo {
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        struct_size: std::mem::size_of::<PluginInfo>() as u32,
        plugin_id_hash: hash_canonical_str("acme.sample-rust-plugin"),
        name_utf8: PLUGIN_NAME.as_ptr(),
        name_len: PLUGIN_NAME.len(),
    });
    SdkStatus::Ok as u32
}

#[no_mangle]
pub unsafe extern "C" fn plugin_init(host: *const HostApiVTable) -> u32 {
    if host.is_null() {
        return SdkStatus::InvalidHandle as u32;
    }
    let api = &*host;
    if api.abi_major != ABI_MAJOR
        || (api.struct_size as usize) < std::mem::size_of::<HostApiVTable>()
    {
        return SdkStatus::AbiMismatch as u32;
    }
    let key = b"needs:composure";
    let _meter_key = (api.intern_str)(api.host_ctx, key.as_ptr(), key.len());
    SdkStatus::Ok as u32
}
