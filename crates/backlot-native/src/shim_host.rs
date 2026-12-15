//! Process-local registration of the `Backlot.asi` permanent shim host vtable (`BacklotCoreHostV1`).
//!
//! When `backlot-native` runs inside `BacklotCore.dll`, [`register_shim_host`] is called once
//! during `backlot_core_init` and [`clear_shim_host`] is called during `backlot_core_shutdown`.
//! When running standalone (tests, CLI, or legacy single-DLL mode), no shim host is registered
//! and every hook module falls back to its direct in-crate `write_code_patch` path.

#![allow(unsafe_code)]

use core::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU64, AtomicUsize, Ordering};

use backlot_bridge::{BacklotCoreHostV1, CoreHostError, DetourSlotId, BACKLOT_CORE_ABI_VERSION};

static SHIM_HOST_PTR: AtomicUsize = AtomicUsize::new(0);

/// Register the `Backlot.asi` host vtable for this `BacklotCore.dll` generation.
///
/// # Safety
/// `host` must remain valid and immutable until [`clear_shim_host`] is called during
/// `backlot_core_shutdown`.
pub unsafe fn register_shim_host(host: *const BacklotCoreHostV1) -> Result<(), String> {
    if host.is_null() {
        return Err("null BacklotCoreHostV1 pointer".into());
    }
    let h = &*host;
    if h.abi_version != BACKLOT_CORE_ABI_VERSION {
        return Err(format!(
            "BacklotCoreHostV1 ABI mismatch: host={}, expected={BACKLOT_CORE_ABI_VERSION}",
            h.abi_version
        ));
    }
    if (h.struct_size as usize) < core::mem::size_of::<BacklotCoreHostV1>() {
        return Err(format!(
            "BacklotCoreHostV1 struct_size too small: {} < {}",
            h.struct_size,
            core::mem::size_of::<BacklotCoreHostV1>()
        ));
    }
    SHIM_HOST_PTR.store(host as usize, Ordering::Release);
    Ok(())
}

/// Clear the registered shim host pointer during `backlot_core_shutdown`.
pub fn clear_shim_host() {
    SHIM_HOST_PTR.store(0, Ordering::Release);
}

/// Publish any trip that raced teardown before dropping the host callback.
pub fn publish_trip_and_clear_shim_host() {
    if crate::global_safety_gate().is_tripped() {
        shim_trip_process_gate();
    }
    clear_shim_host();
}

/// Returns `true` when running inside a `Backlot.asi`-hosted `BacklotCore.dll` session.
pub fn is_shim_hosted() -> bool {
    SHIM_HOST_PTR.load(Ordering::Acquire) != 0
}

fn current_host() -> Option<&'static BacklotCoreHostV1> {
    let raw = SHIM_HOST_PTR.load(Ordering::Acquire);
    if raw == 0 {
        None
    } else {
        // SAFETY: `register_shim_host` guarantees `host` remains valid until `clear_shim_host`.
        Some(unsafe { &*(raw as *const BacklotCoreHostV1) })
    }
}

fn format_host_err(op: &str, code: i32) -> String {
    match CoreHostError::from_i32(code) {
        Some(err) => format!("{op} failed: {} ({code})", err.message()),
        None => format!("{op} failed with unknown host error code {code}"),
    }
}

/// Attach a permanent forwarding detour via `Backlot.asi`, passing a raw `u64` destination slot
/// so the shim populates it atomically **before** activating `core_cb_va`.
///
/// Returns `None` if not running under the `Backlot.asi` shim (caller uses direct patching).
pub fn shim_attach_detour_into_u64(
    slot: DetourSlotId,
    target_va: u64,
    core_cb_va: u64,
    out_slot: &AtomicU64,
) -> Option<Result<u64, String>> {
    let host = current_host()?;
    let rc = unsafe {
        (host.attach_detour)(
            host.host_ctx,
            slot as u32,
            target_va,
            core_cb_va,
            out_slot.as_ptr(),
        )
    };
    let orig_va = out_slot.load(Ordering::Acquire);
    if rc == CoreHostError::Ok as i32 && orig_va != 0 {
        Some(Ok(orig_va))
    } else if rc == CoreHostError::Ok as i32 {
        Some(Err(format!(
            "attach_detour({}) returned ok with null orig_va",
            slot.as_str()
        )))
    } else {
        Some(Err(format_host_err(
            &format!("attach_detour({})", slot.as_str()),
            rc,
        )))
    }
}

/// Attach a permanent forwarding detour via `Backlot.asi`, writing the trampoline directly into
/// `out_slot` (`AtomicUsize`, Win64 only) before activating `core_cb_va`.
pub fn shim_attach_detour_into_usize(
    slot: DetourSlotId,
    target_va: u64,
    core_cb_va: u64,
    out_slot: &AtomicUsize,
) -> Option<Result<usize, String>> {
    const {
        assert!(core::mem::size_of::<usize>() == core::mem::size_of::<u64>());
        assert!(core::mem::align_of::<usize>() >= core::mem::align_of::<u64>());
    }
    let host = current_host()?;
    let out_ptr = out_slot.as_ptr().cast::<u64>();
    let rc = unsafe {
        (host.attach_detour)(host.host_ctx, slot as u32, target_va, core_cb_va, out_ptr)
    };
    let orig_va = out_slot.load(Ordering::Acquire);
    if rc == CoreHostError::Ok as i32 && orig_va != 0 {
        Some(Ok(orig_va))
    } else if rc == CoreHostError::Ok as i32 {
        Some(Err(format!(
            "attach_detour({}) returned ok with null orig_va",
            slot.as_str()
        )))
    } else {
        Some(Err(format_host_err(
            &format!("attach_detour({})", slot.as_str()),
            rc,
        )))
    }
}

/// Attach a permanent forwarding detour via `Backlot.asi`.
///
/// Returns `None` if not running under the `Backlot.asi` shim (caller uses direct patching).
pub fn shim_attach_detour(
    slot: DetourSlotId,
    target_va: u64,
    core_cb_va: u64,
) -> Option<Result<u64, String>> {
    let local = AtomicU64::new(0);
    shim_attach_detour_into_u64(slot, target_va, core_cb_va, &local)
}

/// Detach this generation's callback from a permanent forwarding trampoline slot.
pub fn shim_detach_detour(slot: DetourSlotId) {
    if let Some(host) = current_host() {
        let _ = unsafe { (host.detach_detour)(host.host_ctx, slot as u32) };
    }
}

/// Query the target VA cached on Gen 1 for `slot`, or `0` if not installed / not shim-hosted.
pub fn shim_get_detour_target(slot: DetourSlotId) -> u64 {
    let Some(host) = current_host() else {
        return 0;
    };
    unsafe { (host.get_detour_target)(host.host_ctx, slot as u32) }
}

/// Subclass `hwnd` via `Backlot.asi`'s permanent `WndProc` forwarder, writing the original
/// window procedure directly into `out_slot` before activating `core_cb_va`.
pub fn shim_attach_wndproc_into(
    hwnd: usize,
    core_cb_va: u64,
    out_slot: &AtomicIsize,
) -> Option<Result<isize, String>> {
    let host = current_host()?;
    let rc = unsafe { (host.attach_wndproc)(host.host_ctx, hwnd, core_cb_va, out_slot.as_ptr()) };
    let orig_wndproc = out_slot.load(Ordering::Acquire);
    if rc == CoreHostError::Ok as i32 && orig_wndproc != 0 {
        Some(Ok(orig_wndproc))
    } else if rc == CoreHostError::Ok as i32 {
        Some(Err("attach_wndproc returned ok with null orig_wndproc".into()))
    } else {
        Some(Err(format_host_err("attach_wndproc", rc)))
    }
}

/// Subclass `hwnd` via `Backlot.asi`'s permanent `WndProc` forwarder.
pub fn shim_attach_wndproc(hwnd: usize, core_cb_va: u64) -> Option<Result<isize, String>> {
    let local = AtomicIsize::new(0);
    shim_attach_wndproc_into(hwnd, core_cb_va, &local)
}

/// Register the core's VEH crash handler through `Backlot.asi`'s permanent VEH forwarder.
pub fn shim_attach_veh(core_cb_va: u64) -> Option<Result<(), String>> {
    let host = current_host()?;
    let rc = unsafe { (host.attach_veh)(host.host_ctx, core_cb_va) };
    if rc == CoreHostError::Ok as i32 {
        Some(Ok(()))
    } else {
        Some(Err(format_host_err("attach_veh", rc)))
    }
}

/// Request the `Backlot.asi` shim supervisor to reload `BacklotCore.dll`.
pub fn shim_request_reload(source_path: Option<&str>) -> Result<(), String> {
    let Some(host) = current_host() else {
        return Err("hot-reload requires Backlot.asi shim host".into());
    };
    let (ptr, len) = match source_path {
        Some(s) if !s.trim().is_empty() => (s.as_ptr(), s.len()),
        _ => (core::ptr::null(), 0),
    };
    let rc = unsafe { (host.request_reload)(host.host_ctx, ptr, len) };
    if rc == CoreHostError::Ok as i32 {
        Ok(())
    } else {
        Err(format_host_err("request_reload", rc))
    }
}

/// Permanently latch the process-wide safety gate inside `Backlot.asi`.
pub fn shim_trip_process_gate() {
    if let Some(host) = current_host() {
        unsafe { (host.trip_process_gate)(host.host_ctx) };
    }
}

/// Returns `true` if `Backlot.asi` has permanently latched the safety gate.
pub fn shim_is_process_gate_tripped() -> bool {
    let Some(host) = current_host() else {
        return false;
    };
    unsafe { (host.is_process_gate_tripped)(host.host_ctx) != 0 }
}

/// Returns `true` if `Backlot.asi` requested shutdown (unload or core reload).
pub fn shim_is_shutdown_requested() -> bool {
    let Some(host) = current_host() else {
        return false;
    };
    unsafe { (host.is_shutdown_requested)(host.host_ctx) != 0 }
}

/// Yield the ScriptHookRDR2 fiber via `Backlot.asi`'s pinned `scriptWait` handle.
pub fn shim_scripthook_wait(ms: u32) {
    if let Some(host) = current_host() {
        unsafe { (host.scripthook_wait)(host.host_ctx, ms) };
    }
}

/// Helper to pass a typed callback pointer as `u64` safely.
pub fn cb_ptr_to_u64(ptr: *const c_void) -> u64 {
    ptr as usize as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shim_host_is_absent_by_default_in_standalone_tests() {
        clear_shim_host();
        assert!(!is_shim_hosted());
        assert_eq!(shim_get_detour_target(DetourSlotId::DirectFiber), 0);
        assert!(!shim_is_process_gate_tripped());
        assert!(shim_request_reload(None).is_err());
    }
}
