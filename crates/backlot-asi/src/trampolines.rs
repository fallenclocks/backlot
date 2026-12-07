//! Permanent pinned forwarding trampolines owned by `Backlot.asi`.
//!
//! Every live detour, `WndProc` subclass, and OS VEH slot points into `Backlot.asi` (which is
//! permanently pinned via `GET_MODULE_HANDLE_EX_FLAG_PIN`), never directly into `BacklotCore.dll`.
//! On Gen 2+ hot-reloads, `Backlot.asi` swaps `core_cb` atomically without re-patching `.text`.
//! Before `FreeLibrary(BacklotCore.dll)`, `detach_all_and_drain` clears all 13 `core_cb` pointers
//! and waits for every `in_flight` counter to reach `0` (aborting `FreeLibrary` if any slot stalls).

#![allow(unsafe_code)]

use core::ffi::c_void;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};

use backlot_bridge::{CoreHostError, DetourSlotId, DETOUR_SLOT_COUNT};
use backlot_native::{detour, seh, ScrNativeCallContext};

#[link(name = "user32")]
extern "system" {
    fn DefWindowProcW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> isize;
    fn GetWindowLongPtrW(h_wnd: *mut c_void, n_index: i32) -> isize;
    fn SetWindowLongPtrW(h_wnd: *mut c_void, n_index: i32, dw_new_long: isize) -> isize;
    fn CallWindowProcW(
        lp_prev_wnd_func: isize,
        h_wnd: *mut c_void,
        msg: u32,
        w_param: usize,
        l_param: isize,
    ) -> isize;
}

#[link(name = "kernel32")]
extern "system" {
    fn AddVectoredExceptionHandler(
        first: u32,
        handler: unsafe extern "system" fn(*mut c_void) -> i32,
    ) -> *mut c_void;
    fn RemoveVectoredExceptionHandler(handle: *mut c_void) -> u32;
}

const GWLP_WNDPROC: i32 = -4;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

/// Permanent process-wide latch: once `true`, every forwarding trampoline acts as a pure
/// pass-through to the game and all future core attaches/reloads are refused.
static SHIM_GATE_TRIPPED: AtomicBool = AtomicBool::new(false);

pub fn trip_shim_gate() {
    SHIM_GATE_TRIPPED.store(true, Ordering::Release);
    clear_all_core_callbacks();
}

pub fn is_shim_gate_tripped() -> bool {
    SHIM_GATE_TRIPPED.load(Ordering::Acquire)
}

struct TrampolineSlot {
    target_va: AtomicU64,
    orig_va: AtomicU64,
    core_cb: AtomicU64,
    in_flight: detour::InFlightCalls,
    lock: Mutex<()>,
}

impl TrampolineSlot {
    const fn new() -> Self {
        Self {
            target_va: AtomicU64::new(0),
            orig_va: AtomicU64::new(0),
            core_cb: AtomicU64::new(0),
            in_flight: detour::InFlightCalls::new(),
            lock: Mutex::new(()),
        }
    }
}

static SLOTS: [TrampolineSlot; DETOUR_SLOT_COUNT] = [const { TrampolineSlot::new() }; DETOUR_SLOT_COUNT];
static SUBCLASSED_HWND: AtomicU64 = AtomicU64::new(0);
static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);
static VEH_HANDLE: AtomicU64 = AtomicU64::new(0);

fn slot_ref(slot: DetourSlotId) -> &'static TrampolineSlot {
    &SLOTS[slot as usize]
}

fn slot_forward_entry_va(slot: DetourSlotId) -> Option<(u64, bool)> {
    match slot {
        DetourSlotId::DirectFiber => Some((fwd_direct_fiber as *const () as usize as u64, false)),
        DetourSlotId::Dx12Present => Some((fwd_dx12_present as *const () as usize as u64, true)),
        DetourSlotId::Dx12ResizeBuffers => {
            Some((fwd_dx12_resize_buffers as *const () as usize as u64, true))
        }
        DetourSlotId::Dx12ExecuteCommandLists => Some((
            fwd_dx12_execute_command_lists as *const () as usize as u64,
            true,
        )),
        DetourSlotId::VulkanCreateSwapchain => Some((
            fwd_vulkan_create_swapchain as *const () as usize as u64,
            true,
        )),
        DetourSlotId::VulkanDestroySwapchain => Some((
            fwd_vulkan_destroy_swapchain as *const () as usize as u64,
            true,
        )),
        DetourSlotId::VulkanQueuePresent => {
            Some((fwd_vulkan_queue_present as *const () as usize as u64, true))
        }
        DetourSlotId::CrSkeletonUpdate => {
            Some((fwd_cr_skeleton_update as *const () as usize as u64, false))
        }
        DetourSlotId::CrFrameFastPose => {
            Some((fwd_cr_frame_fast_pose as *const () as usize as u64, false))
        }
        DetourSlotId::CrmtNodeExpressionsTask => {
            Some((fwd_crmt_node_expressions_task as *const () as usize as u64, false))
        }
        DetourSlotId::CrmtNodeExpressionTask => {
            Some((fwd_crmt_node_expression_task as *const () as usize as u64, false))
        }
        DetourSlotId::Dx12WndProc | DetourSlotId::VehCrashHandler => None,
    }
}

/// Attach a permanent forwarding detour (Gen 1) or rebind `core_cb` (Gen 2+), atomically
/// publishing the relocated original-function trampoline VA into `*out_orig_va` **before**
/// activating `core_cb` so multi-threaded hooks can never observe `ORIG_* == 0`.
pub fn attach_detour_slot(
    slot: DetourSlotId,
    target_va: u64,
    core_cb_va: u64,
    out_orig_va: *mut u64,
) -> Result<u64, CoreHostError> {
    if is_shim_gate_tripped() {
        return Err(CoreHostError::GateTripped);
    }
    if target_va < 0x10000 || core_cb_va < 0x10000 || out_orig_va.is_null() {
        return Err(CoreHostError::InvalidArg);
    }
    let Some((forward_va, chainable)) = slot_forward_entry_va(slot) else {
        return Err(CoreHostError::SlotUnsupported);
    };

    let s = slot_ref(slot);
    let _guard = s.lock.lock().unwrap_or_else(|p| p.into_inner());

    let existing_target = s.target_va.load(Ordering::Acquire);
    let existing_orig = s.orig_va.load(Ordering::Acquire);
    if existing_target != 0 && existing_orig != 0 {
        if existing_target != target_va {
            return Err(CoreHostError::TargetMismatch);
        }
        unsafe { AtomicU64::from_ptr(out_orig_va).store(existing_orig, Ordering::Release) };
        s.core_cb.store(core_cb_va, Ordering::Release);
        return Ok(existing_orig);
    }

    let tramp_ptr = unsafe { detour::win32::alloc_trampoline_near(target_va, 128) };
    if tramp_ptr.is_null() {
        return Err(CoreHostError::PatchFailed);
    }
    let tramp_va = tramp_ptr as usize as u64;

    let patch_res = if chainable {
        let code_slice = seh::try_seh(|| unsafe {
            let mut buf = [0u8; 64];
            core::ptr::copy_nonoverlapping(target_va as *const u8, buf.as_mut_ptr(), 64);
            buf
        })
        .map_err(|_| CoreHostError::PatchFailed)?;
        detour::build_chainable_detour(target_va, forward_va, &code_slice, tramp_va)
    } else {
        let prologue = unsafe { detour::win32::read_code_prologue_32(target_va) }
            .map_err(|_| CoreHostError::PatchFailed)?;
        detour::build_abs_jmp_detour(target_va, forward_va, &prologue, tramp_va)
    };

    let patch = patch_res.map_err(|_| CoreHostError::PatchFailed)?;
    if patch.trampoline_bytes.len() > 128 {
        return Err(CoreHostError::PatchFailed);
    }
    unsafe {
        core::ptr::copy_nonoverlapping(
            patch.trampoline_bytes.as_ptr(),
            tramp_ptr,
            patch.trampoline_bytes.len(),
        );
        if !detour::win32::finalize_trampoline_rx(tramp_ptr, 128) {
            return Err(CoreHostError::PatchFailed);
        }
    }

    // Publish orig_va (both shim and core out-slot) and core_cb BEFORE patching target_va.
    s.orig_va.store(tramp_va, Ordering::Release);
    unsafe { AtomicU64::from_ptr(out_orig_va).store(tramp_va, Ordering::Release) };
    s.core_cb.store(core_cb_va, Ordering::Release);
    if unsafe { detour::win32::write_code_patch_guarded(target_va, &patch.patch_bytes) }.is_err() {
        s.core_cb.store(0, Ordering::Release);
        s.orig_va.store(0, Ordering::Release);
        unsafe { AtomicU64::from_ptr(out_orig_va).store(0, Ordering::Release) };
        return Err(CoreHostError::PatchFailed);
    }
    s.target_va.store(target_va, Ordering::Release);
    Ok(tramp_va)
}

pub fn detach_detour_slot(slot: DetourSlotId) {
    slot_ref(slot).core_cb.store(0, Ordering::Release);
}

pub fn get_detour_slot_target(slot: DetourSlotId) -> u64 {
    slot_ref(slot).target_va.load(Ordering::Acquire)
}

pub fn attach_wndproc_slot(
    hwnd: usize,
    core_cb_va: u64,
    out_orig_wndproc: *mut isize,
) -> Result<isize, CoreHostError> {
    if is_shim_gate_tripped() {
        return Err(CoreHostError::GateTripped);
    }
    if hwnd == 0 || core_cb_va < 0x10000 || out_orig_wndproc.is_null() {
        return Err(CoreHostError::InvalidArg);
    }
    let s = slot_ref(DetourSlotId::Dx12WndProc);
    let _guard = s.lock.lock().unwrap_or_else(|p| p.into_inner());

    let prev_hwnd = SUBCLASSED_HWND.load(Ordering::Acquire);
    let orig = ORIG_WNDPROC.load(Ordering::Acquire);
    if prev_hwnd == hwnd as u64 && orig != 0 {
        unsafe { AtomicIsize::from_ptr(out_orig_wndproc).store(orig, Ordering::Release) };
        s.core_cb.store(core_cb_va, Ordering::Release);
        return Ok(orig);
    }

    let fwd = fwd_wnd_proc as *const () as usize as isize;
    unsafe {
        let hwnd_ptr = hwnd as *mut c_void;
        let current = GetWindowLongPtrW(hwnd_ptr, GWLP_WNDPROC);
        if current != 0 && current != fwd {
            ORIG_WNDPROC.store(current, Ordering::Release);
            AtomicIsize::from_ptr(out_orig_wndproc).store(current, Ordering::Release);
        }
        s.core_cb.store(core_cb_va, Ordering::Release);
        let prev = SetWindowLongPtrW(hwnd_ptr, GWLP_WNDPROC, fwd);
        if prev != 0 && prev != fwd {
            ORIG_WNDPROC.store(prev, Ordering::Release);
            AtomicIsize::from_ptr(out_orig_wndproc).store(prev, Ordering::Release);
        }
        let final_orig = ORIG_WNDPROC.load(Ordering::Acquire);
        if final_orig == 0 {
            s.core_cb.store(0, Ordering::Release);
            return Err(CoreHostError::PatchFailed);
        }
        SUBCLASSED_HWND.store(hwnd as u64, Ordering::Release);
        s.target_va.store(hwnd as u64, Ordering::Release);
        s.orig_va.store(final_orig as u64, Ordering::Release);
        Ok(final_orig)
    }
}

pub fn attach_veh_slot(core_cb_va: u64) -> Result<(), CoreHostError> {
    if is_shim_gate_tripped() {
        return Err(CoreHostError::GateTripped);
    }
    if core_cb_va < 0x10000 {
        return Err(CoreHostError::InvalidArg);
    }
    let s = slot_ref(DetourSlotId::VehCrashHandler);
    let _guard = s.lock.lock().unwrap_or_else(|p| p.into_inner());

    s.core_cb.store(core_cb_va, Ordering::Release);
    if VEH_HANDLE.load(Ordering::Acquire) == 0 {
        let h = unsafe { AddVectoredExceptionHandler(1, fwd_veh_handler) };
        if h.is_null() {
            s.core_cb.store(0, Ordering::Release);
            return Err(CoreHostError::PatchFailed);
        }
        VEH_HANDLE.store(h as usize as u64, Ordering::Release);
    }
    Ok(())
}

pub fn clear_all_core_callbacks() {
    for slot in &SLOTS {
        slot.core_cb.store(0, Ordering::Release);
    }
}

/// Detach every forwarding trampoline and wait up to `per_slot_timeout` for every `in_flight`
/// counter to drop to `0`.
///
/// Returns `Err(stalled_slot_names)` if any thread remained inside `BacklotCore.dll` after the
/// deadline so the caller can **abort `FreeLibrary`** instead of unmapping live code pages.
pub fn detach_all_and_drain(per_slot_timeout: Duration) -> Result<u64, Vec<&'static str>> {
    clear_all_core_callbacks();
    let started = std::time::Instant::now();
    let mut stalled = Vec::new();
    for &id in &DetourSlotId::ALL {
        let s = slot_ref(id);
        if !s.in_flight.wait_until_drained(per_slot_timeout) {
            stalled.push(id.as_str());
        }
    }
    if !stalled.is_empty() {
        return Err(stalled);
    }
    // Grace window for any thread that took a detour jump just before reading `core_cb`.
    std::thread::sleep(Duration::from_millis(20));
    Ok(started.elapsed().as_millis() as u64)
}

/// Best-effort process-exit cleanup of `WndProc` / `VEH` on `DLL_PROCESS_DETACH` (`FreeLibrary` of
/// `Backlot.asi` itself is normally blocked by pin, so this runs only if explicitly requested).
pub fn remove_veh_if_installed() {
    let h = VEH_HANDLE.swap(0, Ordering::AcqRel);
    if h != 0 {
        unsafe {
            let _ = RemoveVectoredExceptionHandler(h as usize as *mut c_void);
        }
    }
}

#[inline(always)]
fn active_core_cb(slot: DetourSlotId) -> u64 {
    if SHIM_GATE_TRIPPED.load(Ordering::Acquire) {
        0
    } else {
        slot_ref(slot).core_cb.load(Ordering::Acquire)
    }
}

// ---------------------------------------------------------------------------
// 13 Permanent Forwarding Entries (all catch_unwind-guarded)
// ---------------------------------------------------------------------------

unsafe extern "C" fn fwd_direct_fiber(ctx: *mut ScrNativeCallContext) {
    let s = slot_ref(DetourSlotId::DirectFiber);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::DirectFiber);
    if cb != 0 {
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "C" fn(*mut ScrNativeCallContext) =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut ScrNativeCallContext)>(
                    cb as usize,
                );
            f(ctx);
        }));
        if ok.is_ok() {
            return;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "C" fn(*mut ScrNativeCallContext) =
            core::mem::transmute::<usize, unsafe extern "C" fn(*mut ScrNativeCallContext)>(
                orig as usize,
            );
        f(ctx);
    }
}

unsafe extern "system" fn fwd_dx12_present(
    swap_chain: *mut c_void,
    sync_interval: u32,
    flags: u32,
) -> i32 {
    let s = slot_ref(DetourSlotId::Dx12Present);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::Dx12Present);
    if cb != 0 {
        if let Ok(rc) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "system" fn(*mut c_void, u32, u32) -> i32 = core::mem::transmute::<
                usize,
                unsafe extern "system" fn(*mut c_void, u32, u32) -> i32,
            >(cb as usize);
            f(swap_chain, sync_interval, flags)
        })) {
            return rc;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "system" fn(*mut c_void, u32, u32) -> i32 = core::mem::transmute::<
            usize,
            unsafe extern "system" fn(*mut c_void, u32, u32) -> i32,
        >(orig as usize);
        f(swap_chain, sync_interval, flags)
    } else {
        0
    }
}

unsafe extern "system" fn fwd_dx12_resize_buffers(
    swap_chain: *mut c_void,
    buffer_count: u32,
    width: u32,
    height: u32,
    new_format: u32,
    flags: u32,
) -> i32 {
    let s = slot_ref(DetourSlotId::Dx12ResizeBuffers);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::Dx12ResizeBuffers);
    if cb != 0 {
        if let Ok(rc) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> i32 =
                core::mem::transmute::<
                    usize,
                    unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> i32,
                >(cb as usize);
            f(swap_chain, buffer_count, width, height, new_format, flags)
        })) {
            return rc;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> i32 =
            core::mem::transmute::<
                usize,
                unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> i32,
            >(orig as usize);
        f(swap_chain, buffer_count, width, height, new_format, flags)
    } else {
        0
    }
}

unsafe extern "system" fn fwd_dx12_execute_command_lists(
    command_queue: *mut c_void,
    num_command_lists: u32,
    command_lists: *const *mut c_void,
) {
    let s = slot_ref(DetourSlotId::Dx12ExecuteCommandLists);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::Dx12ExecuteCommandLists);
    if cb != 0 {
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void) =
                core::mem::transmute::<
                    usize,
                    unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void),
                >(cb as usize);
            f(command_queue, num_command_lists, command_lists);
        }));
        if ok.is_ok() {
            return;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void) =
            core::mem::transmute::<
                usize,
                unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void),
            >(orig as usize);
        f(command_queue, num_command_lists, command_lists);
    }
}

unsafe extern "system" fn fwd_wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    let s = slot_ref(DetourSlotId::Dx12WndProc);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::Dx12WndProc);
    if cb != 0 {
        if let Ok(ret) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize =
                core::mem::transmute::<
                    usize,
                    unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
                >(cb as usize);
            f(hwnd, msg, wparam, lparam)
        })) {
            return ret;
        }
    }
    let orig = ORIG_WNDPROC.load(Ordering::Acquire);
    if orig != 0 {
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn fwd_vulkan_create_swapchain(
    device: *mut c_void,
    create_info: *const c_void,
    allocator: *const c_void,
    out_swapchain: *mut u64,
) -> i32 {
    let s = slot_ref(DetourSlotId::VulkanCreateSwapchain);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::VulkanCreateSwapchain);
    if cb != 0 {
        if let Ok(rc) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "system" fn(
                *mut c_void,
                *const c_void,
                *const c_void,
                *mut u64,
            ) -> i32 = core::mem::transmute::<
                usize,
                unsafe extern "system" fn(*mut c_void, *const c_void, *const c_void, *mut u64) -> i32,
            >(cb as usize);
            f(device, create_info, allocator, out_swapchain)
        })) {
            return rc;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "system" fn(
            *mut c_void,
            *const c_void,
            *const c_void,
            *mut u64,
        ) -> i32 = core::mem::transmute::<
            usize,
            unsafe extern "system" fn(*mut c_void, *const c_void, *const c_void, *mut u64) -> i32,
        >(orig as usize);
        f(device, create_info, allocator, out_swapchain)
    } else {
        -3
    }
}

unsafe extern "system" fn fwd_vulkan_destroy_swapchain(
    device: *mut c_void,
    swapchain: u64,
    allocator: *const c_void,
) {
    let s = slot_ref(DetourSlotId::VulkanDestroySwapchain);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::VulkanDestroySwapchain);
    if cb != 0 {
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "system" fn(*mut c_void, u64, *const c_void) =
                core::mem::transmute::<
                    usize,
                    unsafe extern "system" fn(*mut c_void, u64, *const c_void),
                >(cb as usize);
            f(device, swapchain, allocator);
        }));
        if ok.is_ok() {
            return;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "system" fn(*mut c_void, u64, *const c_void) =
            core::mem::transmute::<
                usize,
                unsafe extern "system" fn(*mut c_void, u64, *const c_void),
            >(orig as usize);
        f(device, swapchain, allocator);
    }
}

unsafe extern "system" fn fwd_vulkan_queue_present(
    queue: *mut c_void,
    present_info: *const c_void,
) -> i32 {
    let s = slot_ref(DetourSlotId::VulkanQueuePresent);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::VulkanQueuePresent);
    if cb != 0 {
        if let Ok(rc) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "system" fn(*mut c_void, *const c_void) -> i32 =
                core::mem::transmute::<
                    usize,
                    unsafe extern "system" fn(*mut c_void, *const c_void) -> i32,
                >(cb as usize);
            f(queue, present_info)
        })) {
            return rc;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "system" fn(*mut c_void, *const c_void) -> i32 =
            core::mem::transmute::<
                usize,
                unsafe extern "system" fn(*mut c_void, *const c_void) -> i32,
            >(orig as usize);
        f(queue, present_info)
    } else {
        0
    }
}

unsafe extern "C" fn fwd_cr_skeleton_update(skel: *mut c_void) {
    let s = slot_ref(DetourSlotId::CrSkeletonUpdate);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::CrSkeletonUpdate);
    if cb != 0 {
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "C" fn(*mut c_void) =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void)>(cb as usize);
            f(skel);
        }));
        if ok.is_ok() {
            return;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "C" fn(*mut c_void) =
            core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void)>(orig as usize);
        f(skel);
    }
}

unsafe extern "C" fn fwd_cr_frame_fast_pose(
    skel: *mut c_void,
    frame_data: *const c_void,
    accel: *const c_void,
) {
    let s = slot_ref(DetourSlotId::CrFrameFastPose);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::CrFrameFastPose);
    if cb != 0 {
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) =
                core::mem::transmute::<
                    usize,
                    unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void),
                >(cb as usize);
            f(skel, frame_data, accel);
        }));
        if ok.is_ok() {
            return;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) =
            core::mem::transmute::<
                usize,
                unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void),
            >(orig as usize);
        f(skel, frame_data, accel);
    }
}

unsafe extern "C" fn fwd_crmt_node_expressions_task(task: *mut c_void) -> u8 {
    let s = slot_ref(DetourSlotId::CrmtNodeExpressionsTask);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::CrmtNodeExpressionsTask);
    if cb != 0 {
        if let Ok(ret) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "C" fn(*mut c_void) -> u8 =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> u8>(cb as usize);
            f(task)
        })) {
            return ret;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "C" fn(*mut c_void) -> u8 =
            core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> u8>(orig as usize);
        f(task)
    } else {
        1
    }
}

unsafe extern "C" fn fwd_crmt_node_expression_task(task: *mut c_void) -> u8 {
    let s = slot_ref(DetourSlotId::CrmtNodeExpressionTask);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::CrmtNodeExpressionTask);
    if cb != 0 {
        if let Ok(ret) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "C" fn(*mut c_void) -> u8 =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> u8>(cb as usize);
            f(task)
        })) {
            return ret;
        }
    }
    let orig = s.orig_va.load(Ordering::Acquire);
    if orig != 0 {
        let f: unsafe extern "C" fn(*mut c_void) -> u8 =
            core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> u8>(orig as usize);
        f(task)
    } else {
        1
    }
}

unsafe extern "system" fn fwd_veh_handler(info: *mut c_void) -> i32 {
    let s = slot_ref(DetourSlotId::VehCrashHandler);
    let _in_flight = s.in_flight.enter();
    let cb = active_core_cb(DetourSlotId::VehCrashHandler);
    if cb != 0 {
        if let Ok(ret) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let f: unsafe extern "system" fn(*mut c_void) -> i32 =
                core::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void) -> i32>(
                    cb as usize,
                );
            f(info)
        })) {
            return ret;
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}
