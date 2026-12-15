//! C-ABI v1 boundary between the permanent pinned `Backlot.asi` loader shim and the
//! hot-reloadable `BacklotCore.dll` runtime.
//!
//! `Backlot.asi` owns the process-wide `DllMain` pin, permanent forwarding trampolines for all
//! live detours, the permanent `SHIM_GATE_TRIPPED` safety latch, and versioned temp-DLL staging.
//! `BacklotCore.dll` registers its per-generation callbacks through [`BacklotCoreHostV1`] and
//! cleanly detaches/drains before `FreeLibrary`.

use core::ffi::c_void;

/// ABI version validated by both `Backlot.asi` (`backlot_core_abi_version`) and
/// `BacklotCore.dll` (`BacklotCoreHostV1.abi_version`).
pub const BACKLOT_CORE_ABI_VERSION: u32 = 1;

/// `BacklotCoreHostV1.flags`: session is running on ScriptHookRDR2's script fiber.
pub const HOST_FLAG_SCRIPTHOOK_FIBER: u32 = 1 << 0;
/// `BacklotCoreHostV1.flags`: headless self-test mode (no RDR2 process hooks).
pub const HOST_FLAG_HEADLESS_TEST: u32 = 1 << 1;

/// Exported C symbol names resolved from `BacklotCore.dll` by `Backlot.asi`.
pub const SYM_CORE_ABI_VERSION: &[u8] = b"backlot_core_abi_version\0";
pub const SYM_CORE_INIT: &[u8] = b"backlot_core_init\0";
pub const SYM_CORE_ON_FIBER_TICK: &[u8] = b"backlot_core_on_fiber_tick\0";
pub const SYM_CORE_PREPARE_UNLOAD_ON_FIBER: &[u8] = b"backlot_core_prepare_unload_on_fiber\0";
/// Optional v1 extension. The supervisor calls this after fiber preparation and before
/// trampoline drain to stop skeleton arming, close its slot, and read the preparation result.
/// Older cores omit it. Older shims leave slot closure to the core shutdown fallback.
pub const SYM_CORE_PREPARATION_STATUS: &[u8] = b"backlot_core_preparation_status\0";
pub type FnCorePreparationStatus = unsafe extern "C" fn(instance: *mut c_void) -> u8;

/// Wire values for the optional preparation result. Zero denotes no acknowledgment.
pub mod preparation {
    pub const PENDING: u8 = 0;
    pub const PREPARED: u8 = 1;
    pub const TIMED_OUT: u8 = 2;
    pub const GATE_TRIPPED: u8 = 3;
    pub const RESTORE_FAILED: u8 = 4;
    pub const NOT_NEEDED: u8 = 5;
}
pub const SYM_CORE_SHUTDOWN: &[u8] = b"backlot_core_shutdown\0";
pub const SYM_CORE_HEADLESS_SELF_TEST: &[u8] = b"backlot_core_headless_self_test\0";

/// Total number of permanent forwarding trampoline slots owned by `Backlot.asi`.
pub const DETOUR_SLOT_COUNT: usize = 13;

/// Identifies one permanent forwarding trampoline slot owned by `Backlot.asi`.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetourSlotId {
    DirectFiber = 0,
    Dx12Present = 1,
    Dx12ResizeBuffers = 2,
    Dx12ExecuteCommandLists = 3,
    Dx12WndProc = 4,
    VulkanCreateSwapchain = 5,
    VulkanDestroySwapchain = 6,
    VulkanQueuePresent = 7,
    CrSkeletonUpdate = 8,
    CrFrameFastPose = 9,
    CrmtNodeExpressionsTask = 10,
    CrmtNodeExpressionTask = 11,
    VehCrashHandler = 12,
}

impl DetourSlotId {
    /// All slot variants in index order (`0..DETOUR_SLOT_COUNT`).
    pub const ALL: [Self; DETOUR_SLOT_COUNT] = [
        Self::DirectFiber,
        Self::Dx12Present,
        Self::Dx12ResizeBuffers,
        Self::Dx12ExecuteCommandLists,
        Self::Dx12WndProc,
        Self::VulkanCreateSwapchain,
        Self::VulkanDestroySwapchain,
        Self::VulkanQueuePresent,
        Self::CrSkeletonUpdate,
        Self::CrFrameFastPose,
        Self::CrmtNodeExpressionsTask,
        Self::CrmtNodeExpressionTask,
        Self::VehCrashHandler,
    ];

    /// Convert a raw `u32` slot index into [`DetourSlotId`].
    pub const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::DirectFiber),
            1 => Some(Self::Dx12Present),
            2 => Some(Self::Dx12ResizeBuffers),
            3 => Some(Self::Dx12ExecuteCommandLists),
            4 => Some(Self::Dx12WndProc),
            5 => Some(Self::VulkanCreateSwapchain),
            6 => Some(Self::VulkanDestroySwapchain),
            7 => Some(Self::VulkanQueuePresent),
            8 => Some(Self::CrSkeletonUpdate),
            9 => Some(Self::CrFrameFastPose),
            10 => Some(Self::CrmtNodeExpressionsTask),
            11 => Some(Self::CrmtNodeExpressionTask),
            12 => Some(Self::VehCrashHandler),
            _ => None,
        }
    }

    /// Stable diagnostic slot name used in `backlot_shim.log` and drain error messages.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectFiber => "direct_fiber",
            Self::Dx12Present => "dx12_present",
            Self::Dx12ResizeBuffers => "dx12_resize_buffers",
            Self::Dx12ExecuteCommandLists => "dx12_execute_command_lists",
            Self::Dx12WndProc => "dx12_wnd_proc",
            Self::VulkanCreateSwapchain => "vulkan_create_swapchain",
            Self::VulkanDestroySwapchain => "vulkan_destroy_swapchain",
            Self::VulkanQueuePresent => "vulkan_queue_present",
            Self::CrSkeletonUpdate => "cr_skeleton_update",
            Self::CrFrameFastPose => "cr_frame_fast_pose",
            Self::CrmtNodeExpressionsTask => "crmt_node_expressions_task",
            Self::CrmtNodeExpressionTask => "crmt_node_expression_task",
            Self::VehCrashHandler => "veh_crash_handler",
        }
    }
}

/// Negative status codes returned by [`BacklotCoreHostV1`] callbacks (`0` indicates success).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreHostError {
    Ok = 0,
    InvalidArg = -1,
    GateTripped = -2,
    SlotUnsupported = -3,
    TargetMismatch = -4,
    PatchFailed = -5,
    ReloadAlreadyPending = -6,
    InvalidSourcePath = -7,
    InternalPanic = -8,
}

impl CoreHostError {
    /// Convert a raw `i32` status code to [`CoreHostError`].
    pub const fn from_i32(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Ok),
            -1 => Some(Self::InvalidArg),
            -2 => Some(Self::GateTripped),
            -3 => Some(Self::SlotUnsupported),
            -4 => Some(Self::TargetMismatch),
            -5 => Some(Self::PatchFailed),
            -6 => Some(Self::ReloadAlreadyPending),
            -7 => Some(Self::InvalidSourcePath),
            -8 => Some(Self::InternalPanic),
            _ => None,
        }
    }

    /// Human-readable error message for logs and IPC responses.
    pub const fn message(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::InvalidArg => "invalid argument",
            Self::GateTripped => "process safety gate is permanently tripped",
            Self::SlotUnsupported => "unsupported detour slot id",
            Self::TargetMismatch => "detour target VA mismatch against permanent Gen-1 slot",
            Self::PatchFailed => "x64 prologue patch or trampoline allocation failed",
            Self::ReloadAlreadyPending => "a core reload is already pending or in cooldown",
            Self::InvalidSourcePath => "invalid reload source DLL path",
            Self::InternalPanic => "internal panic inside shim host callback",
        }
    }
}

pub type FnAttachDetour = unsafe extern "C" fn(
    host_ctx: *mut c_void,
    slot: u32,
    target_va: u64,
    core_cb_va: u64,
    out_orig_va: *mut u64,
) -> i32;

pub type FnDetachDetour = unsafe extern "C" fn(host_ctx: *mut c_void, slot: u32) -> i32;

pub type FnGetDetourTarget = unsafe extern "C" fn(host_ctx: *mut c_void, slot: u32) -> u64;

pub type FnAttachWndProc = unsafe extern "C" fn(
    host_ctx: *mut c_void,
    hwnd: usize,
    core_cb_va: u64,
    out_orig_wndproc: *mut isize,
) -> i32;

pub type FnAttachVeh = unsafe extern "C" fn(host_ctx: *mut c_void, core_cb_va: u64) -> i32;

pub type FnRequestReload = unsafe extern "C" fn(
    host_ctx: *mut c_void,
    source_path_utf8: *const u8,
    source_path_len: usize,
) -> i32;

pub type FnTripProcessGate = unsafe extern "C" fn(host_ctx: *mut c_void);

pub type FnIsProcessGateTripped = unsafe extern "C" fn(host_ctx: *mut c_void) -> u8;

pub type FnIsShutdownRequested = unsafe extern "C" fn(host_ctx: *mut c_void) -> u8;

pub type FnScriptHookWait = unsafe extern "C" fn(host_ctx: *mut c_void, ms: u32);

/// Host vtable passed by `Backlot.asi` into `backlot_core_init` for each loaded core generation.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct BacklotCoreHostV1 {
    pub abi_version: u32,
    pub struct_size: u32,
    pub core_generation: u32,
    pub flags: u32,
    pub host_ctx: *mut c_void,
    pub game_root_utf8: *const u8,
    pub game_root_len: usize,
    pub exe_name_utf8: *const u8,
    pub exe_name_len: usize,
    pub core_dll_path_utf8: *const u8,
    pub core_dll_path_len: usize,
    pub last_reload_error_utf8: *const u8,
    pub last_reload_error_len: usize,
    pub loaded_unix_ms: u64,
    pub attach_detour: FnAttachDetour,
    pub detach_detour: FnDetachDetour,
    pub get_detour_target: FnGetDetourTarget,
    pub attach_wndproc: FnAttachWndProc,
    pub attach_veh: FnAttachVeh,
    pub request_reload: FnRequestReload,
    pub trip_process_gate: FnTripProcessGate,
    pub is_process_gate_tripped: FnIsProcessGateTripped,
    pub is_shutdown_requested: FnIsShutdownRequested,
    pub scripthook_wait: FnScriptHookWait,
}

/// Core export function pointer signatures implemented by `BacklotCore.dll`.
pub type FnCoreAbiVersion = unsafe extern "C" fn() -> u32;
pub type FnCoreInit = unsafe extern "C" fn(host: *const BacklotCoreHostV1) -> *mut c_void;
pub type FnCoreOnFiberTick = unsafe extern "C" fn(instance: *mut c_void, player_ped: u32);
pub type FnCorePrepareUnloadOnFiber = unsafe extern "C" fn(instance: *mut c_void);
pub type FnCoreShutdown = unsafe extern "C" fn(instance: *mut c_void);
pub type FnCoreHeadlessSelfTest = unsafe extern "C" fn(host: *const BacklotCoreHostV1) -> i32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detour_slot_ids_cover_dense_range_and_names() {
        assert_eq!(DetourSlotId::ALL.len(), DETOUR_SLOT_COUNT);
        for (idx, &slot) in DetourSlotId::ALL.iter().enumerate() {
            assert_eq!(slot as usize, idx);
            assert_eq!(DetourSlotId::from_u32(idx as u32), Some(slot));
            assert!(!slot.as_str().is_empty());
        }
        assert_eq!(DetourSlotId::from_u32(DETOUR_SLOT_COUNT as u32), None);
    }

    #[test]
    fn core_host_error_codes_roundtrip() {
        for err in [
            CoreHostError::Ok,
            CoreHostError::InvalidArg,
            CoreHostError::GateTripped,
            CoreHostError::SlotUnsupported,
            CoreHostError::TargetMismatch,
            CoreHostError::PatchFailed,
            CoreHostError::ReloadAlreadyPending,
            CoreHostError::InvalidSourcePath,
            CoreHostError::InternalPanic,
        ] {
            assert_eq!(CoreHostError::from_i32(err as i32), Some(err));
            assert!(!err.message().is_empty());
        }
        assert_eq!(CoreHostError::from_i32(-999), None);
    }

    #[test]
    fn core_host_v1_abi_constants_and_alignment_are_stable() {
        assert_eq!(BACKLOT_CORE_ABI_VERSION, 1);
        assert!(core::mem::size_of::<BacklotCoreHostV1>() > 0);
        assert!(core::mem::align_of::<BacklotCoreHostV1>() >= core::mem::align_of::<usize>());
        assert!(SYM_CORE_ABI_VERSION.ends_with(b"\0"));
        assert!(SYM_CORE_INIT.ends_with(b"\0"));
        assert!(SYM_CORE_ON_FIBER_TICK.ends_with(b"\0"));
        assert!(SYM_CORE_PREPARE_UNLOAD_ON_FIBER.ends_with(b"\0"));
        assert!(SYM_CORE_PREPARATION_STATUS.ends_with(b"\0"));
        assert!(SYM_CORE_SHUTDOWN.ends_with(b"\0"));
        assert!(SYM_CORE_HEADLESS_SELF_TEST.ends_with(b"\0"));
    }
}
