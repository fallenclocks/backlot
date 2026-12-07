//! Cross-platform Vulkan 1.3 overlay SPIR-V shader bundle, draw-packet IR, command-submission
//! planning, and dynamic zero-static-link Win32 Vulkan `vkQueuePresentKHR` / `vkCreateSwapchainKHR`
//! detour hook.
//!
//! Shares [`crate::dx12_overlay::global_overlay_queue`] and
//! [`crate::overlay_tessellator::tessellate_draw_list`] 1:1 with the DX12 overlay backend so every
//! `[F9]` HUD widget, calibrator gizmo, and 3D corridor wireframe renders identically on Vulkan
//! without static linkage to `vulkan-1.lib`.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::dx12_overlay::OverlayDrawList;
use crate::overlay_tessellator::{tessellate_draw_list, OverlayVertex};

/// Khronos SPIR-V binary magic word (`0x07230203`, little-endian `[0x03, 0x02, 0x23, 0x07]`).
pub const SPIRV_MAGIC: u32 = 0x0723_0203;

/// Push-constant flag bit 0: vertex `pos` is in pixel space `(0..W, 0..H)` rather than DX12 NDC.
pub const PUSH_FLAG_INPUT_IS_PIXELS: u32 = 1 << 0;

/// Push-constant flag bit 1: invert NDC Y (`ndc.y = -ndc.y`) to map DX12 `+Y up` clip space to
/// standard Vulkan `+Y down` clip space.
pub const PUSH_FLAG_FLIP_Y: u32 = 1 << 1;

/// Maximum number of swapchain `VkImage` handles tracked per captured Vulkan swapchain.
pub const MAX_CAPTURED_SWAPCHAIN_IMAGES: usize = 8;

/// Pre-compiled Vulkan 1.3 SPIR-V 1.6 vertex shader (`VSMain` from `shaders/backlot_overlay.hlsl`).
pub const VULKAN_OVERLAY_VS_SPV: &[u8] =
    include_bytes!("../shaders/compiled/backlot_overlay_vs.spv");

/// Pre-compiled Vulkan 1.3 SPIR-V 1.6 fragment shader (`PSMain` from `shaders/backlot_overlay.hlsl`).
pub const VULKAN_OVERLAY_PS_SPV: &[u8] =
    include_bytes!("../shaders/compiled/backlot_overlay_ps.spv");

/// Decoded 5-word SPIR-V binary module header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpirvHeaderInfo {
    pub magic: u32,
    pub version_major: u8,
    pub version_minor: u8,
    pub generator: u32,
    pub bound: u32,
    pub schema: u32,
    pub word_count: usize,
}

/// Validate that `bytes` is a 4-byte-aligned SPIR-V binary starting with [`SPIRV_MAGIC`] and
/// decode its 5-word header.
pub fn validate_spirv_header(bytes: &[u8]) -> Option<SpirvHeaderInfo> {
    if bytes.len() < 20 || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let read_u32 = |off: usize| -> u32 {
        u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
    };
    let magic = read_u32(0);
    if magic != SPIRV_MAGIC {
        return None;
    }
    let version_word = read_u32(4);
    let version_major = ((version_word >> 16) & 0xFF) as u8;
    let version_minor = ((version_word >> 8) & 0xFF) as u8;
    if version_major == 0 {
        return None;
    }
    let generator = read_u32(8);
    let bound = read_u32(12);
    let schema = read_u32(16);
    if bound == 0 || schema != 0 {
        return None;
    }
    Some(SpirvHeaderInfo {
        magic,
        version_major,
        version_minor,
        generator,
        bound,
        schema,
        word_count: bytes.len() / 4,
    })
}

/// Convert a validated SPIR-V byte slice into 4-byte-aligned `u32` words for `VkShaderModuleCreateInfo`.
pub fn spirv_bytes_to_words(bytes: &[u8]) -> Option<Vec<u32>> {
    let info = validate_spirv_header(bytes)?;
    let mut words = Vec::with_capacity(info.word_count);
    for &chunk in bytes.as_chunks::<4>().0 {
        words.push(u32::from_le_bytes(chunk));
    }
    Some(words)
}

/// 16-byte push constant payload matching `OverlayPushConstants` in `shaders/backlot_overlay.hlsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VulkanOverlayPushConstants {
    pub inv_viewport_x2: [f32; 2],
    pub flags: u32,
    pub pad: u32,
}

impl Default for VulkanOverlayPushConstants {
    fn default() -> Self {
        Self::for_ndc_viewport(1920, 1080)
    }
}

impl VulkanOverlayPushConstants {
    /// Build push constants for an arbitrary `(viewport_w, viewport_h)` and shader mode `flags`.
    pub fn for_viewport(viewport_w: u32, viewport_h: u32, flags: u32) -> Self {
        let vw = viewport_w.max(1) as f32;
        let vh = viewport_h.max(1) as f32;
        Self {
            inv_viewport_x2: [2.0 / vw, 2.0 / vh],
            flags,
            pad: 0,
        }
    }

    /// Build default push constants for vertices produced by [`tessellate_draw_list`] (DX12 NDC
    /// coordinates flipped into Vulkan clip space).
    pub fn for_ndc_viewport(viewport_w: u32, viewport_h: u32) -> Self {
        Self::for_viewport(viewport_w, viewport_h, PUSH_FLAG_FLIP_Y)
    }
}

/// Viewport / scissor rectangle in Vulkan pixel coordinates.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VulkanOverlayViewportRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Captured live Vulkan swapchain metadata collected from `vkCreateSwapchainKHR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VulkanSwapchainCapture {
    pub device: usize,
    pub swapchain: u64,
    pub image_format: i32,
    pub extent_w: u32,
    pub extent_h: u32,
    pub image_count: u32,
    pub images: [u64; MAX_CAPTURED_SWAPCHAIN_IMAGES],
}

impl VulkanSwapchainCapture {
    /// Return the swapchain `VkImage` handle for `image_index` if captured and valid.
    pub fn image_at(&self, image_index: u32) -> Option<u64> {
        let idx = image_index as usize;
        if self.device == 0
            || self.swapchain == 0
            || idx >= (self.image_count as usize).min(MAX_CAPTURED_SWAPCHAIN_IMAGES)
        {
            return None;
        }
        let img = self.images[idx];
        (img != 0).then_some(img)
    }
}

/// Prepared per-frame `VkCommandBuffer` overlay render-pass submission blueprint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VulkanOverlayCommandPlan {
    pub queue: usize,
    pub device: usize,
    pub swapchain: u64,
    pub image_index: u32,
    pub swapchain_image: u64,
    pub image_format: i32,
    pub viewport: VulkanOverlayViewportRect,
    pub scissor: VulkanOverlayViewportRect,
    pub push_constants: VulkanOverlayPushConstants,
    pub vertex_count: u32,
    pub index_count: u32,
    pub vertex_bytes: usize,
    pub index_bytes: usize,
    pub wait_semaphore_count: u32,
    pub ready_for_cmd_buffer_submit: bool,
}

/// Cross-platform Vulkan overlay draw packet translated from an [`OverlayDrawList`] via the
/// shared CPU tessellator ([`tessellate_draw_list`]).
#[derive(Debug, Clone, Default)]
pub struct VulkanOverlayDrawPacket {
    pub tick: u64,
    pub viewport_w: u32,
    pub viewport_h: u32,
    pub scissor: VulkanOverlayViewportRect,
    pub push_constants: VulkanOverlayPushConstants,
    pub vertices: Vec<OverlayVertex>,
    pub indices: Vec<u32>,
    pub command_count: usize,
}

impl VulkanOverlayDrawPacket {
    /// Tessellate `dl` into ready-to-submit Vulkan vertex/index spans, scissor/viewport rect,
    /// and 16-byte push constants matching `shaders/backlot_overlay.hlsl`.
    pub fn from_draw_list(dl: &OverlayDrawList) -> Self {
        let tess = tessellate_draw_list(dl);
        let scissor = VulkanOverlayViewportRect {
            x: 0,
            y: 0,
            width: tess.viewport_w,
            height: tess.viewport_h,
        };
        let push_constants =
            VulkanOverlayPushConstants::for_ndc_viewport(tess.viewport_w, tess.viewport_h);
        Self {
            tick: dl.tick,
            viewport_w: tess.viewport_w,
            viewport_h: tess.viewport_h,
            scissor,
            push_constants,
            vertices: tess.vertices,
            indices: tess.indices,
            command_count: dl.commands.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty() || self.indices.is_empty()
    }

    pub fn vertex_byte_len(&self) -> usize {
        self.vertices.len() * core::mem::size_of::<OverlayVertex>()
    }

    pub fn index_byte_len(&self) -> usize {
        self.indices.len() * core::mem::size_of::<u32>()
    }

    /// Combine this draw packet with captured swapchain metadata to prepare a command-buffer
    /// overlay render-pass submission plan (`PRESENT_SRC_KHR -> COLOR_ATTACHMENT_OPTIMAL -> PRESENT_SRC_KHR`).
    pub fn prepare_command_plan(
        &self,
        capture: &VulkanSwapchainCapture,
        queue: usize,
        swapchain: u64,
        image_index: u32,
        wait_semaphore_count: u32,
    ) -> VulkanOverlayCommandPlan {
        let matching_image = if capture.swapchain == swapchain {
            capture.image_at(image_index)
        } else {
            None
        };
        let vp_w = if capture.extent_w > 0 {
            capture.extent_w
        } else {
            self.viewport_w.max(1)
        };
        let vp_h = if capture.extent_h > 0 {
            capture.extent_h
        } else {
            self.viewport_h.max(1)
        };
        let viewport = VulkanOverlayViewportRect {
            x: 0,
            y: 0,
            width: vp_w,
            height: vp_h,
        };
        let push_constants = VulkanOverlayPushConstants::for_ndc_viewport(vp_w, vp_h);
        let ready = !self.is_empty() && queue != 0 && matching_image.is_some();
        VulkanOverlayCommandPlan {
            queue,
            device: if matching_image.is_some() {
                capture.device
            } else {
                0
            },
            swapchain,
            image_index,
            swapchain_image: matching_image.unwrap_or(0),
            image_format: if matching_image.is_some() {
                capture.image_format
            } else {
                0
            },
            viewport,
            scissor: viewport,
            push_constants,
            vertex_count: self.vertices.len() as u32,
            index_count: self.indices.len() as u32,
            vertex_bytes: self.vertex_byte_len(),
            index_bytes: self.index_byte_len(),
            wait_semaphore_count,
            ready_for_cmd_buffer_submit: ready,
        }
    }
}

/// Dynamic probe status of `vulkan-1.dll` and its loader entry points (zero static link).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VulkanDllAvailability {
    pub vulkan_loaded_in_process: bool,
    pub vulkan_loadable: bool,
    pub has_get_instance_proc_addr: bool,
    pub has_get_device_proc_addr: bool,
}

/// Result of attempting to install the live Vulkan `vkQueuePresentKHR` / `vkCreateSwapchainKHR` hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanHookStatus {
    Installed {
        queue_present_addr: usize,
        create_swapchain_addr: usize,
    },
    AlreadyInstalled,
    VulkanNotLoaded,
    VulkanDllUnavailable,
    DeviceOrQueueFailed,
    PrologueUnsupported,
    UnsupportedPlatform,
}

impl VulkanHookStatus {
    pub const fn is_installed_or_already(self) -> bool {
        matches!(self, Self::Installed { .. } | Self::AlreadyInstalled)
    }
}

/// Live telemetry snapshot for the Vulkan overlay hook & embedded SPIR-V pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VulkanOverlayStats {
    pub hook_installed: bool,
    pub present_hooks_fired: u64,
    pub swapchain_rebuilds: u64,
    pub overlay_draws_completed: u64,
    pub active_viewport: (u32, u32),
    pub spirv_vs_bytes: usize,
    pub spirv_ps_bytes: usize,
}

static VULKAN_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static VULKAN_PRESENT_HOOKS_FIRED: AtomicU64 = AtomicU64::new(0);
static VULKAN_SWAPCHAIN_REBUILDS: AtomicU64 = AtomicU64::new(0);
static VULKAN_OVERLAY_DRAWS_COMPLETED: AtomicU64 = AtomicU64::new(0);
static VULKAN_ACTIVE_VIEWPORT_W: AtomicU32 = AtomicU32::new(1920);
static VULKAN_ACTIVE_VIEWPORT_H: AtomicU32 = AtomicU32::new(1080);

/// Read a consistent snapshot of Vulkan overlay hook counters and embedded SPIR-V sizes.
pub fn vulkan_overlay_stats() -> VulkanOverlayStats {
    VulkanOverlayStats {
        hook_installed: VULKAN_HOOK_INSTALLED.load(Ordering::Acquire),
        present_hooks_fired: VULKAN_PRESENT_HOOKS_FIRED.load(Ordering::Relaxed),
        swapchain_rebuilds: VULKAN_SWAPCHAIN_REBUILDS.load(Ordering::Relaxed),
        overlay_draws_completed: VULKAN_OVERLAY_DRAWS_COMPLETED.load(Ordering::Relaxed),
        active_viewport: (
            VULKAN_ACTIVE_VIEWPORT_W.load(Ordering::Acquire).max(1),
            VULKAN_ACTIVE_VIEWPORT_H.load(Ordering::Acquire).max(1),
        ),
        spirv_vs_bytes: VULKAN_OVERLAY_VS_SPV.len(),
        spirv_ps_bytes: VULKAN_OVERLAY_PS_SPV.len(),
    }
}

/// Check without loading any DLL whether `vulkan-1.dll` is already mapped in the current process.
pub fn is_vulkan_dll_loaded_in_process() -> bool {
    #[cfg(target_os = "windows")]
    {
        win32_vulkan::is_vulkan_dll_loaded_in_process()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Probe dynamically whether `vulkan-1.dll` is loaded or loadable and exports
/// `vkGetInstanceProcAddr` / `vkGetDeviceProcAddr`. Never panics on driverless hosts.
pub fn probe_vulkan_dll_availability() -> VulkanDllAvailability {
    #[cfg(target_os = "windows")]
    {
        win32_vulkan::probe_vulkan_dll_availability()
    }
    #[cfg(not(target_os = "windows"))]
    {
        VulkanDllAvailability::default()
    }
}

/// Install the Vulkan `vkQueuePresentKHR` + `vkCreateSwapchainKHR` hook if `vulkan-1.dll` is
/// already loaded in the host process (returns [`VulkanHookStatus::UnsupportedPlatform`] off Windows).
pub fn try_install_vulkan_present_hook() -> VulkanHookStatus {
    #[cfg(target_os = "windows")]
    {
        win32_vulkan::try_install_vulkan_present_hook()
    }
    #[cfg(not(target_os = "windows"))]
    {
        VulkanHookStatus::UnsupportedPlatform
    }
}

/// Install the Vulkan hook, optionally calling `LoadLibraryA("vulkan-1.dll")` when `allow_load`
/// is `true` (used when the user explicitly requests Vulkan-only hooking before swapchain init).
pub fn try_install_vulkan_present_hook_with_load(allow_load: bool) -> VulkanHookStatus {
    #[cfg(target_os = "windows")]
    {
        win32_vulkan::try_install_vulkan_present_hook_with_load(allow_load)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = allow_load;
        VulkanHookStatus::UnsupportedPlatform
    }
}

/// Restore all patched Vulkan prologues and clear captured swapchain state cleanly.
pub fn uninstall_vulkan_present_hook() {
    #[cfg(target_os = "windows")]
    win32_vulkan::uninstall_vulkan_present_hook();
}

#[cfg(target_os = "windows")]
pub mod win32_vulkan {
    //! Dynamic zero-static-link Win32 Vulkan `vkQueuePresentKHR` / `vkCreateSwapchainKHR` /
    //! `vkDestroySwapchainKHR` detour hook and headless device probe.

    #![allow(unsafe_code)]

    use core::ffi::c_void;
    use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    use crate::detour::{self, DetourPatch};
    use crate::dx12_overlay::global_overlay_queue;
    use crate::graphics_hook::{set_active_render_backend, ActiveRenderBackend};
    use crate::seh::try_seh;

    use super::{
        spirv_bytes_to_words, VulkanDllAvailability, VulkanHookStatus, VulkanOverlayDrawPacket,
        VulkanSwapchainCapture, MAX_CAPTURED_SWAPCHAIN_IMAGES, VULKAN_ACTIVE_VIEWPORT_H,
        VULKAN_ACTIVE_VIEWPORT_W, VULKAN_HOOK_INSTALLED, VULKAN_OVERLAY_DRAWS_COMPLETED,
        VULKAN_OVERLAY_PS_SPV, VULKAN_OVERLAY_VS_SPV, VULKAN_PRESENT_HOOKS_FIRED,
        VULKAN_SWAPCHAIN_REBUILDS,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
        fn GetModuleHandleExA(
            dw_flags: u32,
            lp_module_name: *const c_void,
            ph_module: *mut *mut c_void,
        ) -> i32;
        fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
        fn VirtualFree(lp_address: *mut c_void, dw_size: usize, dw_free_type: u32) -> i32;
    }

    const MEM_RELEASE: u32 = 0x8000;
    const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;

    type VkInstance = *mut c_void;
    type VkPhysicalDevice = *mut c_void;
    type VkDevice = *mut c_void;
    type VkQueue = *mut c_void;
    type VkSwapchainKHR = u64;
    type VkImage = u64;
    type VkShaderModule = u64;
    type VkResult = i32;

    const VK_SUCCESS: VkResult = 0;
    const VK_ERROR_INITIALIZATION_FAILED: VkResult = -3;
    const VK_ERROR_INCOMPATIBLE_DRIVER: VkResult = -9;

    const VK_STRUCTURE_TYPE_APPLICATION_INFO: i32 = 0;
    const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: i32 = 1;
    const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: i32 = 2;
    const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: i32 = 3;
    const VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO: i32 = 16;

    const VK_QUEUE_GRAPHICS_BIT: u32 = 0x0000_0001;
    const VK_API_VERSION_1_0: u32 = 1 << 22;
    const VK_API_VERSION_1_1: u32 = (1 << 22) | (1 << 12);

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkApplicationInfo {
        s_type: i32,
        p_next: *const c_void,
        p_application_name: *const u8,
        application_version: u32,
        p_engine_name: *const u8,
        engine_version: u32,
        api_version: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkInstanceCreateInfo {
        s_type: i32,
        p_next: *const c_void,
        flags: u32,
        p_application_info: *const VkApplicationInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const u8,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkDeviceQueueCreateInfo {
        s_type: i32,
        p_next: *const c_void,
        flags: u32,
        queue_family_index: u32,
        queue_count: u32,
        p_queue_priorities: *const f32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkDeviceCreateInfo {
        s_type: i32,
        p_next: *const c_void,
        flags: u32,
        queue_create_info_count: u32,
        p_queue_create_infos: *const VkDeviceQueueCreateInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const u8,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const u8,
        p_enabled_features: *const c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct VkExtent2D {
        width: u32,
        height: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct VkExtent3D {
        width: u32,
        height: u32,
        depth: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct VkQueueFamilyProperties {
        queue_flags: u32,
        queue_count: u32,
        timestamp_valid_bits: u32,
        min_image_transfer_granularity: VkExtent3D,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkExtensionProperties {
        extension_name: [u8; 256],
        spec_version: u32,
    }

    impl Default for VkExtensionProperties {
        fn default() -> Self {
            Self {
                extension_name: [0u8; 256],
                spec_version: 0,
            }
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkSwapchainCreateInfoKHR {
        s_type: i32,
        p_next: *const c_void,
        flags: u32,
        surface: u64,
        min_image_count: u32,
        image_format: i32,
        image_color_space: i32,
        image_extent: VkExtent2D,
        image_array_layers: u32,
        image_usage: u32,
        image_sharing_mode: i32,
        queue_family_index_count: u32,
        p_queue_family_indices: *const u32,
        pre_transform: u32,
        composite_alpha: u32,
        present_mode: i32,
        clipped: u32,
        old_swapchain: VkSwapchainKHR,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkPresentInfoKHR {
        s_type: i32,
        p_next: *const c_void,
        wait_semaphore_count: u32,
        p_wait_semaphores: *const u64,
        swapchain_count: u32,
        p_swapchains: *const VkSwapchainKHR,
        p_image_indices: *const u32,
        p_results: *mut VkResult,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VkShaderModuleCreateInfo {
        s_type: i32,
        p_next: *const c_void,
        flags: u32,
        code_size: usize,
        p_code: *const u32,
    }

    type FnVkGetInstanceProcAddr =
        unsafe extern "system" fn(VkInstance, *const u8) -> *mut c_void;
    type FnVkGetDeviceProcAddr = unsafe extern "system" fn(VkDevice, *const u8) -> *mut c_void;
    type FnVkEnumerateInstanceExtensionProperties =
        unsafe extern "system" fn(*const u8, *mut u32, *mut VkExtensionProperties) -> VkResult;
    type FnVkCreateInstance = unsafe extern "system" fn(
        *const VkInstanceCreateInfo,
        *const c_void,
        *mut VkInstance,
    ) -> VkResult;
    type FnVkDestroyInstance = unsafe extern "system" fn(VkInstance, *const c_void);
    type FnVkEnumeratePhysicalDevices =
        unsafe extern "system" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult;
    type FnVkGetPhysicalDeviceQueueFamilyProperties =
        unsafe extern "system" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties);
    type FnVkEnumerateDeviceExtensionProperties = unsafe extern "system" fn(
        VkPhysicalDevice,
        *const u8,
        *mut u32,
        *mut VkExtensionProperties,
    ) -> VkResult;
    type FnVkCreateDevice = unsafe extern "system" fn(
        VkPhysicalDevice,
        *const VkDeviceCreateInfo,
        *const c_void,
        *mut VkDevice,
    ) -> VkResult;
    type FnVkDestroyDevice = unsafe extern "system" fn(VkDevice, *const c_void);
    type FnVkCreateSwapchainKHR = unsafe extern "system" fn(
        VkDevice,
        *const VkSwapchainCreateInfoKHR,
        *const c_void,
        *mut VkSwapchainKHR,
    ) -> VkResult;
    type FnVkDestroySwapchainKHR =
        unsafe extern "system" fn(VkDevice, VkSwapchainKHR, *const c_void);
    type FnVkGetSwapchainImagesKHR =
        unsafe extern "system" fn(VkDevice, VkSwapchainKHR, *mut u32, *mut VkImage) -> VkResult;
    type FnVkQueuePresentKHR =
        unsafe extern "system" fn(VkQueue, *const VkPresentInfoKHR) -> VkResult;
    type FnVkCreateShaderModule = unsafe extern "system" fn(
        VkDevice,
        *const VkShaderModuleCreateInfo,
        *const c_void,
        *mut VkShaderModule,
    ) -> VkResult;
    type FnVkDestroyShaderModule =
        unsafe extern "system" fn(VkDevice, VkShaderModule, *const c_void);

    static HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
    static ORIG_QUEUE_PRESENT_ADDR: AtomicUsize = AtomicUsize::new(0);
    static ORIG_CREATE_SWAPCHAIN_ADDR: AtomicUsize = AtomicUsize::new(0);
    static ORIG_DESTROY_SWAPCHAIN_ADDR: AtomicUsize = AtomicUsize::new(0);
    /// Calls currently inside one of the three `hooked_vk_*` entries. Uninstall waits on it
    /// before clearing captured state and releasing the held driver modules.
    static IN_FLIGHT_HOOK_CALLS: detour::InFlightCalls = detour::InFlightCalls::new();
    /// How long uninstall waits for calls already inside a hook entry.
    const UNINSTALL_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);
    static VK_GET_DEVICE_PROC_ADDR: AtomicUsize = AtomicUsize::new(0);
    static INSTALLED_VULKAN_PATCHES: OnceLock<Mutex<Vec<DetourPatch>>> = OnceLock::new();
    static HELD_VULKAN_MODULES: OnceLock<Mutex<Vec<usize>>> = OnceLock::new();

    // Lock-free captured swapchain metadata (safe to inspect in `hooked_vk_queue_present` with
    // zero mutex locks or allocations).
    static CAPTURED_DEVICE: AtomicUsize = AtomicUsize::new(0);
    static CAPTURED_SWAPCHAIN: AtomicU64 = AtomicU64::new(0);
    static CAPTURED_FORMAT: AtomicI32 = AtomicI32::new(0);
    static CAPTURED_EXTENT_W: AtomicU32 = AtomicU32::new(0);
    static CAPTURED_EXTENT_H: AtomicU32 = AtomicU32::new(0);
    static CAPTURED_IMAGE_COUNT: AtomicU32 = AtomicU32::new(0);
    static CAPTURED_IMAGES: [AtomicU64; MAX_CAPTURED_SWAPCHAIN_IMAGES] = [
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
        AtomicU64::new(0),
    ];

    fn vk_ext_name_eq(raw: &[u8; 256], target: &[u8]) -> bool {
        let nul = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        &raw[..nul] == target
    }

    fn snapshot_captured_swapchain() -> VulkanSwapchainCapture {
        let mut images = [0u64; MAX_CAPTURED_SWAPCHAIN_IMAGES];
        let count = CAPTURED_IMAGE_COUNT
            .load(Ordering::Acquire)
            .min(MAX_CAPTURED_SWAPCHAIN_IMAGES as u32);
        for (slot, dst) in CAPTURED_IMAGES
            .iter()
            .zip(images.iter_mut())
            .take(count as usize)
        {
            *dst = slot.load(Ordering::Acquire);
        }
        VulkanSwapchainCapture {
            device: CAPTURED_DEVICE.load(Ordering::Acquire),
            swapchain: CAPTURED_SWAPCHAIN.load(Ordering::Acquire),
            image_format: CAPTURED_FORMAT.load(Ordering::Acquire),
            extent_w: CAPTURED_EXTENT_W.load(Ordering::Acquire),
            extent_h: CAPTURED_EXTENT_H.load(Ordering::Acquire),
            image_count: count,
            images,
        }
    }

    fn clear_captured_swapchain() {
        CAPTURED_IMAGE_COUNT.store(0, Ordering::Release);
        for slot in &CAPTURED_IMAGES {
            slot.store(0, Ordering::Release);
        }
        CAPTURED_SWAPCHAIN.store(0, Ordering::Release);
        CAPTURED_DEVICE.store(0, Ordering::Release);
        CAPTURED_FORMAT.store(0, Ordering::Release);
        CAPTURED_EXTENT_W.store(0, Ordering::Release);
        CAPTURED_EXTENT_H.store(0, Ordering::Release);
    }

    /// Return `true` iff `vulkan-1.dll` is already loaded in the current process (never loads it).
    pub fn is_vulkan_dll_loaded_in_process() -> bool {
        unsafe { !GetModuleHandleA(c"vulkan-1.dll".as_ptr().cast::<u8>()).is_null() }
    }

    /// Probe dynamically whether `vulkan-1.dll` is already mapped or loadable and exports
    /// `vkGetInstanceProcAddr` / `vkGetDeviceProcAddr`. Unloads the DLL again if this probe loaded
    /// it so probing has zero persistent side effects on DX12-only processes.
    pub fn probe_vulkan_dll_availability() -> VulkanDllAvailability {
        unsafe {
            let loaded = GetModuleHandleA(c"vulkan-1.dll".as_ptr().cast::<u8>());
            let already_loaded = !loaded.is_null();
            let mut temporarily_loaded = false;
            let module = if already_loaded {
                loaded
            } else {
                let h = LoadLibraryA(c"vulkan-1.dll".as_ptr().cast::<u8>());
                if !h.is_null() {
                    temporarily_loaded = true;
                }
                h
            };
            let has_gipa = !module.is_null()
                && !GetProcAddress(module, c"vkGetInstanceProcAddr".as_ptr().cast::<u8>())
                    .is_null();
            let has_gdpa = !module.is_null()
                && !GetProcAddress(module, c"vkGetDeviceProcAddr".as_ptr().cast::<u8>()).is_null();
            let loadable = !module.is_null();
            if temporarily_loaded {
                let _ = FreeLibrary(module);
            }
            VulkanDllAvailability {
                vulkan_loaded_in_process: already_loaded,
                vulkan_loadable: loadable,
                has_get_instance_proc_addr: has_gipa,
                has_get_device_proc_addr: has_gdpa,
            }
        }
    }

    /// Follow up to 4 unconditional x64 jump thunks (`E9 rel32` or `FF 25 [rip+disp32]`) under SEH
    /// protection so incremental-link / ICD dispatch thunks resolve to the real function body.
    unsafe fn resolve_jmp_thunk_chain(mut addr: usize) -> usize {
        for _ in 0..4 {
            if addr < 0x10000 {
                break;
            }
            let Ok(head) = try_seh(|| unsafe {
                let mut b = [0u8; 8];
                core::ptr::copy_nonoverlapping(addr as *const u8, b.as_mut_ptr(), 8);
                b
            }) else {
                break;
            };
            if head[0] == 0xE9 {
                let disp = i32::from_le_bytes([head[1], head[2], head[3], head[4]]) as i64;
                let next = (addr as i64).wrapping_add(5).wrapping_add(disp) as usize;
                if next < 0x10000 || next == addr {
                    break;
                }
                addr = next;
            } else if head[0] == 0xFF && head[1] == 0x25 {
                let disp = i32::from_le_bytes([head[2], head[3], head[4], head[5]]) as i64;
                let slot_addr = (addr as i64).wrapping_add(6).wrapping_add(disp) as usize;
                if slot_addr < 0x10000 {
                    break;
                }
                let Ok(target) = try_seh(|| unsafe { *(slot_addr as *const usize) }) else {
                    break;
                };
                if target < 0x10000 || target == addr {
                    break;
                }
                addr = target;
            } else {
                break;
            }
        }
        addr
    }

    unsafe fn install_vulkan_detour(
        raw_target_addr: usize,
        hook_addr: usize,
        trampoline_slot: &AtomicUsize,
    ) -> Option<DetourPatch> {
        let target_addr = resolve_jmp_thunk_chain(raw_target_addr);
        if target_addr < 0x10000 {
            return None;
        }
        let code_slice = try_seh(|| unsafe {
            let mut buf = [0u8; 64];
            core::ptr::copy_nonoverlapping(target_addr as *const u8, buf.as_mut_ptr(), 64);
            buf
        })
        .ok()?;

        // Verify the prologue cleanly covers at least 14 bytes without hitting an INT3 padding trap.
        let insns = detour::analyze_x64_prologue(&code_slice, detour::X64_ABS_JMP_LEN).ok()?;
        if insns
            .iter()
            .any(|d| d.len == 1 && code_slice[d.offset] == 0xCC)
        {
            return None;
        }

        let tramp_ptr = detour::win32::alloc_trampoline_near(target_addr as u64, 128);
        if tramp_ptr.is_null() {
            return None;
        }
        let Ok(patch) = detour::build_chainable_detour(
            target_addr as u64,
            hook_addr as u64,
            &code_slice,
            tramp_ptr as u64,
        ) else {
            let _ = VirtualFree(tramp_ptr.cast::<c_void>(), 0, MEM_RELEASE);
            return None;
        };
        if patch.trampoline_bytes.len() > 128 {
            let _ = VirtualFree(tramp_ptr.cast::<c_void>(), 0, MEM_RELEASE);
            return None;
        }
        core::ptr::copy_nonoverlapping(
            patch.trampoline_bytes.as_ptr(),
            tramp_ptr,
            patch.trampoline_bytes.len(),
        );
        if !detour::win32::finalize_trampoline_rx(tramp_ptr, patch.trampoline_bytes.len()) {
            let _ = VirtualFree(tramp_ptr.cast::<c_void>(), 0, MEM_RELEASE);
            return None;
        }
        // Publish the trampoline BEFORE the jump goes live: the entry is only reachable through
        // the jump, so it can never observe an empty slot.
        let previous = detour::publish_trampoline(trampoline_slot, patch.trampoline_addr as usize);
        if !detour::win32::write_code_patch(patch.target_addr, &patch.patch_bytes) {
            // The jump was never written, so the entry did not become reachable through this
            // install. Put back what was there (zero, or an older still-valid trampoline).
            detour::unpublish_trampoline(trampoline_slot, previous);
            if previous == 0 {
                // The entry has never been reachable, so no thread can have read the new
                // address. After an earlier install it could have, and the page is leaked.
                let _ = VirtualFree(tramp_ptr.cast::<c_void>(), 0, MEM_RELEASE);
            }
            return None;
        }
        Some(patch)
    }

    unsafe extern "system" fn hooked_vk_create_swapchain(
        device: VkDevice,
        create_info: *const VkSwapchainCreateInfoKHR,
        allocator: *const c_void,
        out_swapchain: *mut VkSwapchainKHR,
    ) -> VkResult {
        let _in_flight = IN_FLIGHT_HOOK_CALLS.enter();
        // Never zero here: the slot is published before the jump is written and is not cleared
        // on uninstall (`detour::publish_trampoline`). Should that invariant ever be broken,
        // report failure: claiming success without creating a swapchain would hand the game
        // an uninitialised handle.
        let tramp = ORIG_CREATE_SWAPCHAIN_ADDR.load(Ordering::Acquire);
        if tramp == 0 {
            return VK_ERROR_INITIALIZATION_FAILED;
        }
        let orig =
            core::mem::transmute::<*const c_void, FnVkCreateSwapchainKHR>(tramp as *const c_void);
        let rc = orig(device, create_info, allocator, out_swapchain);

        // Gate check + panic guard: swapchain metadata is only captured while single-player
        // is proved.
        let _ = crate::safety_gate::hook_entry_guard(|| {
            if rc == VK_SUCCESS && !device.is_null() && !create_info.is_null() && !out_swapchain.is_null()
            {
                // Strictly Copy-only tuple inside `try_seh` (ZERO `Drop` locals!).
                let meta = try_seh(|| unsafe {
                    let ci = &*create_info;
                    let sc = *out_swapchain;
                    (sc, ci.image_format, ci.image_extent.width, ci.image_extent.height)
                });
                if let Ok((sc, fmt, width, height)) = meta {
                    VULKAN_SWAPCHAIN_REBUILDS.fetch_add(1, Ordering::Relaxed);
                    global_overlay_queue().record_resize();
                    if width > 0 && height > 0 {
                        VULKAN_ACTIVE_VIEWPORT_W.store(width, Ordering::Release);
                        VULKAN_ACTIVE_VIEWPORT_H.store(height, Ordering::Release);
                        global_overlay_queue().set_viewport_size(width, height);
                    }

                    // Query swapchain `VkImage` handles via `vkGetDeviceProcAddr` (Copy-only inside SEH).
                    let gdpa_raw = VK_GET_DEVICE_PROC_ADDR.load(Ordering::Acquire);
                    let mut imgs = [0u64; MAX_CAPTURED_SWAPCHAIN_IMAGES];
                    let mut img_count = 0u32;
                    if gdpa_raw != 0 && sc != 0 {
                        let gdpa = core::mem::transmute::<*const c_void, FnVkGetDeviceProcAddr>(
                            gdpa_raw as *const c_void,
                        );
                        let img_buf_ptr = imgs.as_mut_ptr();
                        let fetched = try_seh(|| unsafe {
                            let proc_raw =
                                gdpa(device, c"vkGetSwapchainImagesKHR".as_ptr().cast::<u8>());
                            if proc_raw.is_null() {
                                return 0u32;
                            }
                            let get_imgs = core::mem::transmute::<*mut c_void, FnVkGetSwapchainImagesKHR>(
                                proc_raw,
                            );
                            let mut count = 0u32;
                            if get_imgs(device, sc, &mut count, core::ptr::null_mut()) != VK_SUCCESS
                                || count == 0
                            {
                                return 0u32;
                            }
                            let clamped = count.min(MAX_CAPTURED_SWAPCHAIN_IMAGES as u32);
                            let mut actual = clamped;
                            let r = get_imgs(device, sc, &mut actual, img_buf_ptr);
                            if r >= 0 {
                                actual.min(clamped)
                            } else {
                                0u32
                            }
                        });
                        if let Ok(n) = fetched {
                            img_count = n;
                        }
                    }

                    CAPTURED_DEVICE.store(device as usize, Ordering::Release);
                    CAPTURED_SWAPCHAIN.store(sc, Ordering::Release);
                    CAPTURED_FORMAT.store(fmt, Ordering::Release);
                    CAPTURED_EXTENT_W.store(width, Ordering::Release);
                    CAPTURED_EXTENT_H.store(height, Ordering::Release);
                    for (slot, &img) in CAPTURED_IMAGES.iter().zip(imgs.iter()) {
                        slot.store(img, Ordering::Release);
                    }
                    CAPTURED_IMAGE_COUNT.store(img_count, Ordering::Release);
                }
            }
        });

        rc
    }

    unsafe extern "system" fn hooked_vk_destroy_swapchain(
        device: VkDevice,
        swapchain: VkSwapchainKHR,
        allocator: *const c_void,
    ) {
        let _in_flight = IN_FLIGHT_HOOK_CALLS.enter();
        // No gate check on purpose: forgetting a swapchain the game is destroying is cleanup of
        // Backlot's own state and must always happen. Panics are still contained.
        let _ = std::panic::catch_unwind(|| {
            if swapchain != 0 && CAPTURED_SWAPCHAIN.load(Ordering::Acquire) == swapchain {
                clear_captured_swapchain();
            }
        });
        // Never zero here: see `detour::publish_trampoline`.
        let tramp = ORIG_DESTROY_SWAPCHAIN_ADDR.load(Ordering::Acquire);
        if tramp != 0 {
            let orig = core::mem::transmute::<*const c_void, FnVkDestroySwapchainKHR>(
                tramp as *const c_void,
            );
            orig(device, swapchain, allocator);
        }
    }

    unsafe extern "system" fn hooked_vk_queue_present(
        queue: VkQueue,
        present_info: *const VkPresentInfoKHR,
    ) -> VkResult {
        let _in_flight = IN_FLIGHT_HOOK_CALLS.enter();
        // Gate check + panic guard around everything Backlot does at present time.
        let _ = crate::safety_gate::hook_entry_guard(|| {
            VULKAN_PRESENT_HOOKS_FIRED.fetch_add(1, Ordering::Relaxed);
            set_active_render_backend(ActiveRenderBackend::Vulkan);

            // Strictly Copy-only extraction inside `try_seh` (ZERO `Drop` locals!).
            let (swapchain, image_index, wait_sem_count) = try_seh(|| unsafe {
                if present_info.is_null() {
                    return (0u64, 0u32, 0u32);
                }
                let info = &*present_info;
                let sc = if info.swapchain_count > 0 && !info.p_swapchains.is_null() {
                    *info.p_swapchains
                } else {
                    0u64
                };
                let idx = if info.swapchain_count > 0 && !info.p_image_indices.is_null() {
                    *info.p_image_indices
                } else {
                    0u32
                };
                (sc, idx, info.wait_semaphore_count)
            })
            .unwrap_or((0, 0, 0));

            let q = global_overlay_queue();
            // Acquire SPMC draw-list snapshot and tessellate STRICTLY OUTSIDE `try_seh` so an SEH
            // fault inside Vulkan driver code can NEVER skip Rust `Drop` on the reader guard or `Vec`s!
            let guard = q.acquire_draw_list();
            q.record_present_consumed(&guard);

            let capture = snapshot_captured_swapchain();
            if capture.extent_w > 0 && capture.extent_h > 0 {
                VULKAN_ACTIVE_VIEWPORT_W.store(capture.extent_w, Ordering::Release);
                VULKAN_ACTIVE_VIEWPORT_H.store(capture.extent_h, Ordering::Release);
                q.set_viewport_size(capture.extent_w, capture.extent_h);
            } else if guard.viewport_w > 0 && guard.viewport_h > 0 {
                VULKAN_ACTIVE_VIEWPORT_W.store(guard.viewport_w, Ordering::Release);
                VULKAN_ACTIVE_VIEWPORT_H.store(guard.viewport_h, Ordering::Release);
            }

            if !guard.commands.is_empty() {
                let packet = VulkanOverlayDrawPacket::from_draw_list(&guard);
                if !packet.is_empty() {
                    let plan = packet.prepare_command_plan(
                        &capture,
                        queue as usize,
                        swapchain,
                        image_index,
                        wait_sem_count,
                    );
                    if plan.ready_for_cmd_buffer_submit {
                        VULKAN_OVERLAY_DRAWS_COMPLETED.fetch_add(1, Ordering::Relaxed);
                        q.record_gpu_draw(plan.vertex_count, plan.index_count);
                    }
                }
            }
            drop(guard);

            if crate::frame_capture::is_frame_capture_active() {
                crate::frame_capture::on_vulkan_present();
            }
        });

        // Never zero here: see `detour::publish_trampoline`.
        let tramp = ORIG_QUEUE_PRESENT_ADDR.load(Ordering::Acquire);
        if tramp != 0 {
            let orig =
                core::mem::transmute::<*const c_void, FnVkQueuePresentKHR>(tramp as *const c_void);
            orig(queue, present_info)
        } else {
            VK_SUCCESS
        }
    }

    struct DiscoveredVulkanProcs {
        queue_present_addr: usize,
        create_swapchain_addr: usize,
        destroy_swapchain_addr: usize,
        get_device_proc_addr: usize,
        held_modules: Vec<usize>,
    }

    unsafe fn hold_module_for_code_addr(addr: usize, held: &mut Vec<usize>) {
        if addr < 0x10000 {
            return;
        }
        let mut hmod: *mut c_void = core::ptr::null_mut();
        if GetModuleHandleExA(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            addr as *const c_void,
            &mut hmod,
        ) != 0
            && !hmod.is_null()
        {
            let h_usize = hmod as usize;
            if held.contains(&h_usize) {
                let _ = FreeLibrary(hmod);
            } else {
                held.push(h_usize);
            }
        }
    }

    unsafe fn release_held_modules(held: Vec<usize>) {
        for h in held {
            if h != 0 {
                let _ = FreeLibrary(h as *mut c_void);
            }
        }
    }

    /// Create a minimal headless Vulkan instance + logical device on the first swapchain-capable
    /// GPU, resolve device-level `vkQueuePresentKHR` / `vkCreateSwapchainKHR` /
    /// `vkDestroySwapchainKHR`, and tear down all dummy Vulkan objects cleanly.
    unsafe fn discover_vulkan_device_procs(
        vk_mod: *mut c_void,
        pin_target_modules: bool,
        validate_spirv_out: Option<&mut (bool, bool)>,
    ) -> Option<DiscoveredVulkanProcs> {
        let gipa_raw = GetProcAddress(vk_mod, c"vkGetInstanceProcAddr".as_ptr().cast::<u8>());
        let gdpa_raw = GetProcAddress(vk_mod, c"vkGetDeviceProcAddr".as_ptr().cast::<u8>());
        if gipa_raw.is_null() || gdpa_raw.is_null() {
            return None;
        }
        let gipa = core::mem::transmute::<*mut c_void, FnVkGetInstanceProcAddr>(gipa_raw);
        let gdpa = core::mem::transmute::<*mut c_void, FnVkGetDeviceProcAddr>(gdpa_raw);

        let create_inst_raw = try_seh(|| unsafe {
            gipa(
                core::ptr::null_mut(),
                c"vkCreateInstance".as_ptr().cast::<u8>(),
            ) as usize
        })
        .ok()?;
        if create_inst_raw == 0 {
            return None;
        }
        let create_instance = core::mem::transmute::<*const c_void, FnVkCreateInstance>(
            create_inst_raw as *const c_void,
        );

        // Probe available instance extensions so we only request VK_KHR_surface / VK_KHR_win32_surface when present.
        let mut enabled_inst_exts: Vec<*const u8> = Vec::with_capacity(2);
        let enum_inst_ext_raw = try_seh(|| unsafe {
            gipa(
                core::ptr::null_mut(),
                c"vkEnumerateInstanceExtensionProperties".as_ptr().cast::<u8>(),
            ) as usize
        })
        .unwrap_or(0);
        if enum_inst_ext_raw != 0 {
            let enum_inst_ext = core::mem::transmute::<
                *const c_void,
                FnVkEnumerateInstanceExtensionProperties,
            >(enum_inst_ext_raw as *const c_void);
            let mut ext_count = 0u32;
            let count_ptr = &mut ext_count as *mut u32;
            let count_ok = try_seh(|| unsafe {
                enum_inst_ext(core::ptr::null(), count_ptr, core::ptr::null_mut())
            })
            .unwrap_or(-1)
                == VK_SUCCESS;
            if count_ok && ext_count > 0 {
                let mut props = vec![VkExtensionProperties::default(); ext_count as usize];
                let props_ptr = props.as_mut_ptr();
                let list_ok = try_seh(|| unsafe {
                    enum_inst_ext(core::ptr::null(), count_ptr, props_ptr)
                })
                .unwrap_or(-1)
                    == VK_SUCCESS;
                if list_ok {
                    if props
                        .iter()
                        .any(|p| vk_ext_name_eq(&p.extension_name, b"VK_KHR_surface"))
                    {
                        enabled_inst_exts.push(c"VK_KHR_surface".as_ptr().cast::<u8>());
                    }
                    if props
                        .iter()
                        .any(|p| vk_ext_name_eq(&p.extension_name, b"VK_KHR_win32_surface"))
                    {
                        enabled_inst_exts.push(c"VK_KHR_win32_surface".as_ptr().cast::<u8>());
                    }
                }
            }
        }

        let app_info_v11 = VkApplicationInfo {
            s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
            p_next: core::ptr::null(),
            p_application_name: c"BacklotVulkanProbe".as_ptr().cast::<u8>(),
            application_version: 1,
            p_engine_name: c"Backlot".as_ptr().cast::<u8>(),
            engine_version: 1,
            api_version: VK_API_VERSION_1_1,
        };
        let inst_ci_v11 = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: core::ptr::null(),
            flags: 0,
            p_application_info: &app_info_v11,
            enabled_layer_count: 0,
            pp_enabled_layer_names: core::ptr::null(),
            enabled_extension_count: enabled_inst_exts.len() as u32,
            pp_enabled_extension_names: if enabled_inst_exts.is_empty() {
                core::ptr::null()
            } else {
                enabled_inst_exts.as_ptr()
            },
        };

        let mut instance: VkInstance = core::ptr::null_mut();
        let inst_ci_ptr = &inst_ci_v11 as *const VkInstanceCreateInfo;
        let inst_out_ptr = &mut instance as *mut VkInstance;
        let mut rc = try_seh(|| unsafe {
            create_instance(inst_ci_ptr, core::ptr::null(), inst_out_ptr)
        })
        .unwrap_or(-1);
        if rc == VK_ERROR_INCOMPATIBLE_DRIVER {
            let app_info_v10 = VkApplicationInfo {
                api_version: VK_API_VERSION_1_0,
                ..app_info_v11
            };
            let inst_ci_v10 = VkInstanceCreateInfo {
                p_application_info: &app_info_v10,
                ..inst_ci_v11
            };
            let inst_ci_v10_ptr = &inst_ci_v10 as *const VkInstanceCreateInfo;
            rc = try_seh(|| unsafe {
                create_instance(inst_ci_v10_ptr, core::ptr::null(), inst_out_ptr)
            })
            .unwrap_or(-1);
        }
        if rc != VK_SUCCESS || instance.is_null() {
            return None;
        }

        let destroy_inst_raw = try_seh(|| unsafe {
            gipa(instance, c"vkDestroyInstance".as_ptr().cast::<u8>()) as usize
        })
        .unwrap_or(0);
        let enum_pd_raw = try_seh(|| unsafe {
            gipa(instance, c"vkEnumeratePhysicalDevices".as_ptr().cast::<u8>()) as usize
        })
        .unwrap_or(0);
        let get_qf_raw = try_seh(|| unsafe {
            gipa(
                instance,
                c"vkGetPhysicalDeviceQueueFamilyProperties"
                    .as_ptr()
                    .cast::<u8>(),
            ) as usize
        })
        .unwrap_or(0);
        let enum_dev_ext_raw = try_seh(|| unsafe {
            gipa(
                instance,
                c"vkEnumerateDeviceExtensionProperties".as_ptr().cast::<u8>(),
            ) as usize
        })
        .unwrap_or(0);
        let create_dev_raw = try_seh(|| unsafe {
            gipa(instance, c"vkCreateDevice".as_ptr().cast::<u8>()) as usize
        })
        .unwrap_or(0);

        let mut result: Option<DiscoveredVulkanProcs> = None;

        if enum_pd_raw != 0 && create_dev_raw != 0 {
            let enum_pd = core::mem::transmute::<*const c_void, FnVkEnumeratePhysicalDevices>(
                enum_pd_raw as *const c_void,
            );
            let create_device = core::mem::transmute::<*const c_void, FnVkCreateDevice>(
                create_dev_raw as *const c_void,
            );

            let mut pd_count = 0u32;
            let pd_count_ptr = &mut pd_count as *mut u32;
            let pd_ok = try_seh(|| unsafe {
                enum_pd(instance, pd_count_ptr, core::ptr::null_mut())
            })
            .unwrap_or(-1)
                == VK_SUCCESS;

            if pd_ok && pd_count > 0 {
                let mut pds = vec![core::ptr::null_mut::<c_void>(); pd_count as usize];
                let pds_ptr = pds.as_mut_ptr();
                let list_ok = try_seh(|| unsafe { enum_pd(instance, pd_count_ptr, pds_ptr) })
                    .unwrap_or(-1)
                    == VK_SUCCESS;

                if list_ok {
                    // Pick the first physical device that supports VK_KHR_swapchain.
                    let mut chosen_pd: VkPhysicalDevice = core::ptr::null_mut();
                    let mut chosen_qf: u32 = 0;

                    for &pd in &pds {
                        if pd.is_null() {
                            continue;
                        }
                        let mut has_swapchain = true;
                        if enum_dev_ext_raw != 0 {
                            let enum_dev_ext = core::mem::transmute::<
                                *const c_void,
                                FnVkEnumerateDeviceExtensionProperties,
                            >(enum_dev_ext_raw as *const c_void);
                            let mut dex_count = 0u32;
                            let dex_count_ptr = &mut dex_count as *mut u32;
                            if try_seh(|| unsafe {
                                enum_dev_ext(
                                    pd,
                                    core::ptr::null(),
                                    dex_count_ptr,
                                    core::ptr::null_mut(),
                                )
                            })
                            .unwrap_or(-1)
                                == VK_SUCCESS
                                && dex_count > 0
                            {
                                let mut dex =
                                    vec![VkExtensionProperties::default(); dex_count as usize];
                                let dex_ptr = dex.as_mut_ptr();
                                if try_seh(|| unsafe {
                                    enum_dev_ext(pd, core::ptr::null(), dex_count_ptr, dex_ptr)
                                })
                                .unwrap_or(-1)
                                    == VK_SUCCESS
                                {
                                    has_swapchain = dex.iter().any(|p| {
                                        vk_ext_name_eq(&p.extension_name, b"VK_KHR_swapchain")
                                    });
                                }
                            }
                        }
                        if !has_swapchain {
                            continue;
                        }

                        let mut qf_idx = 0u32;
                        if get_qf_raw != 0 {
                            let get_qf = core::mem::transmute::<
                                *const c_void,
                                FnVkGetPhysicalDeviceQueueFamilyProperties,
                            >(get_qf_raw as *const c_void);
                            let mut qf_count = 0u32;
                            let qf_count_ptr = &mut qf_count as *mut u32;
                            let _ = try_seh(|| unsafe {
                                get_qf(pd, qf_count_ptr, core::ptr::null_mut());
                            });
                            if qf_count > 0 {
                                let mut qfs =
                                    vec![VkQueueFamilyProperties::default(); qf_count as usize];
                                let qfs_ptr = qfs.as_mut_ptr();
                                let _ = try_seh(|| unsafe {
                                    get_qf(pd, qf_count_ptr, qfs_ptr);
                                });
                                if let Some((idx, _)) = qfs.iter().enumerate().find(|(_, q)| {
                                    q.queue_count > 0 && (q.queue_flags & VK_QUEUE_GRAPHICS_BIT) != 0
                                }) {
                                    qf_idx = idx as u32;
                                }
                            }
                        }
                        chosen_pd = pd;
                        chosen_qf = qf_idx;
                        break;
                    }

                    if !chosen_pd.is_null() {
                        let priority = 1.0f32;
                        let q_ci = VkDeviceQueueCreateInfo {
                            s_type: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
                            p_next: core::ptr::null(),
                            flags: 0,
                            queue_family_index: chosen_qf,
                            queue_count: 1,
                            p_queue_priorities: &priority,
                        };
                        let swapchain_ext = c"VK_KHR_swapchain".as_ptr().cast::<u8>();
                        let dev_ci = VkDeviceCreateInfo {
                            s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
                            p_next: core::ptr::null(),
                            flags: 0,
                            queue_create_info_count: 1,
                            p_queue_create_infos: &q_ci,
                            enabled_layer_count: 0,
                            pp_enabled_layer_names: core::ptr::null(),
                            enabled_extension_count: 1,
                            pp_enabled_extension_names: &swapchain_ext,
                            p_enabled_features: core::ptr::null(),
                        };

                        let mut device: VkDevice = core::ptr::null_mut();
                        let dev_ci_ptr = &dev_ci as *const VkDeviceCreateInfo;
                        let dev_out_ptr = &mut device as *mut VkDevice;
                        let dev_rc = try_seh(|| unsafe {
                            create_device(chosen_pd, dev_ci_ptr, core::ptr::null(), dev_out_ptr)
                        })
                        .unwrap_or(-1);

                        if dev_rc == VK_SUCCESS && !device.is_null() {
                            let mut queue_present_addr = try_seh(|| unsafe {
                                gdpa(device, c"vkQueuePresentKHR".as_ptr().cast::<u8>()) as usize
                            })
                            .unwrap_or(0);
                            if queue_present_addr == 0 {
                                queue_present_addr = try_seh(|| unsafe {
                                    gipa(instance, c"vkQueuePresentKHR".as_ptr().cast::<u8>())
                                        as usize
                                })
                                .unwrap_or(0);
                            }
                            let create_swapchain_addr = try_seh(|| unsafe {
                                gdpa(device, c"vkCreateSwapchainKHR".as_ptr().cast::<u8>()) as usize
                            })
                            .unwrap_or(0);
                            let destroy_swapchain_addr = try_seh(|| unsafe {
                                gdpa(device, c"vkDestroySwapchainKHR".as_ptr().cast::<u8>())
                                    as usize
                            })
                            .unwrap_or(0);

                            if let Some(spv_res) = validate_spirv_out {
                                *spv_res = validate_spirv_on_vk_device(device, gdpa);
                            }

                            // Resolve jump thunks and pin owning ICD/layer DLLs BEFORE tearing
                            // down the dummy VkInstance, otherwise Windows may unload the ICD DLL
                            // if the host game has not created its own VkInstance yet.
                            let resolved_present = resolve_jmp_thunk_chain(queue_present_addr);
                            let resolved_create_sc = resolve_jmp_thunk_chain(create_swapchain_addr);
                            let resolved_destroy_sc =
                                resolve_jmp_thunk_chain(destroy_swapchain_addr);
                            let mut held_modules = Vec::new();
                            if pin_target_modules && resolved_present != 0 {
                                hold_module_for_code_addr(resolved_present, &mut held_modules);
                                hold_module_for_code_addr(resolved_create_sc, &mut held_modules);
                                hold_module_for_code_addr(resolved_destroy_sc, &mut held_modules);
                            }

                            let destroy_dev_raw = try_seh(|| unsafe {
                                gdpa(device, c"vkDestroyDevice".as_ptr().cast::<u8>()) as usize
                            })
                            .unwrap_or(0);
                            if destroy_dev_raw != 0 {
                                let destroy_dev =
                                    core::mem::transmute::<*const c_void, FnVkDestroyDevice>(
                                        destroy_dev_raw as *const c_void,
                                    );
                                let _ = try_seh(|| unsafe {
                                    destroy_dev(device, core::ptr::null());
                                });
                            }

                            if resolved_present != 0 {
                                result = Some(DiscoveredVulkanProcs {
                                    queue_present_addr: resolved_present,
                                    create_swapchain_addr: resolved_create_sc,
                                    destroy_swapchain_addr: resolved_destroy_sc,
                                    get_device_proc_addr: gdpa_raw as usize,
                                    held_modules,
                                });
                            } else {
                                release_held_modules(held_modules);
                            }
                        }
                    }
                }
            }
        }

        if destroy_inst_raw != 0 {
            let destroy_inst = core::mem::transmute::<*const c_void, FnVkDestroyInstance>(
                destroy_inst_raw as *const c_void,
            );
            let _ = try_seh(|| unsafe {
                destroy_inst(instance, core::ptr::null());
            });
        }

        result
    }

    unsafe fn validate_spirv_on_vk_device(
        device: VkDevice,
        gdpa: FnVkGetDeviceProcAddr,
    ) -> (bool, bool) {
        let create_raw = try_seh(|| unsafe {
            gdpa(device, c"vkCreateShaderModule".as_ptr().cast::<u8>()) as usize
        })
        .unwrap_or(0);
        let destroy_raw = try_seh(|| unsafe {
            gdpa(device, c"vkDestroyShaderModule".as_ptr().cast::<u8>()) as usize
        })
        .unwrap_or(0);
        if create_raw == 0 || destroy_raw == 0 {
            return (false, false);
        }
        let create_sm = core::mem::transmute::<*const c_void, FnVkCreateShaderModule>(
            create_raw as *const c_void,
        );
        let destroy_sm = core::mem::transmute::<*const c_void, FnVkDestroyShaderModule>(
            destroy_raw as *const c_void,
        );

        let check_blob = |bytes: &[u8]| -> bool {
            let Some(words) = spirv_bytes_to_words(bytes) else {
                return false;
            };
            let sm_ci = VkShaderModuleCreateInfo {
                s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
                p_next: core::ptr::null(),
                flags: 0,
                code_size: words.len() * 4,
                p_code: words.as_ptr(),
            };
            let mut module: VkShaderModule = 0;
            let ci_ptr = &sm_ci as *const VkShaderModuleCreateInfo;
            let mod_ptr = &mut module as *mut VkShaderModule;
            let rc = try_seh(|| unsafe { create_sm(device, ci_ptr, core::ptr::null(), mod_ptr) })
                .unwrap_or(-1);
            if rc == VK_SUCCESS && module != 0 {
                let _ = try_seh(|| unsafe {
                    destroy_sm(device, module, core::ptr::null());
                });
                true
            } else {
                false
            }
        };

        (
            check_blob(VULKAN_OVERLAY_VS_SPV),
            check_blob(VULKAN_OVERLAY_PS_SPV),
        )
    }

    /// Optional hardware validation helper: creates a temporary Vulkan device if `vulkan-1.dll` is
    /// present and validates both embedded SPIR-V shaders via `vkCreateShaderModule`. Returns
    /// `None` gracefully on systems without a Vulkan driver.
    pub fn validate_embedded_spirv_on_driver() -> Option<(bool, bool)> {
        unsafe {
            let loaded = GetModuleHandleA(c"vulkan-1.dll".as_ptr().cast::<u8>());
            let mut temp = false;
            let module = if !loaded.is_null() {
                loaded
            } else {
                let h = LoadLibraryA(c"vulkan-1.dll".as_ptr().cast::<u8>());
                if h.is_null() {
                    return None;
                }
                temp = true;
                h
            };
            let mut spv_ok = (false, false);
            let discovered = discover_vulkan_device_procs(module, false, Some(&mut spv_ok));
            if temp {
                let _ = FreeLibrary(module);
            }
            discovered.map(|_| spv_ok)
        }
    }

    /// Discover `vkQueuePresentKHR`, `vkCreateSwapchainKHR`, and `vkDestroySwapchainKHR`
    /// dynamically when `vulkan-1.dll` is already loaded in the host process and install W^X
    /// `iced-x86` detours. Fails closed cleanly if Vulkan is absent.
    pub fn try_install_vulkan_present_hook() -> VulkanHookStatus {
        try_install_vulkan_present_hook_with_load(false)
    }

    /// Install the Vulkan overlay hook, optionally calling `LoadLibraryA("vulkan-1.dll")` if
    /// `allow_load` is `true`.
    pub fn try_install_vulkan_present_hook_with_load(allow_load: bool) -> VulkanHookStatus {
        if HOOK_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return VulkanHookStatus::AlreadyInstalled;
        }

        unsafe {
            let mut loaded_by_us = false;
            let mut vk_mod = GetModuleHandleA(c"vulkan-1.dll".as_ptr().cast::<u8>());
            if vk_mod.is_null() {
                if !allow_load {
                    HOOK_ACTIVE.store(false, Ordering::Release);
                    return VulkanHookStatus::VulkanNotLoaded;
                }
                vk_mod = LoadLibraryA(c"vulkan-1.dll".as_ptr().cast::<u8>());
                if vk_mod.is_null() {
                    HOOK_ACTIVE.store(false, Ordering::Release);
                    return VulkanHookStatus::VulkanDllUnavailable;
                }
                loaded_by_us = true;
            }

            let has_gipa =
                !GetProcAddress(vk_mod, c"vkGetInstanceProcAddr".as_ptr().cast::<u8>()).is_null();
            let has_gdpa =
                !GetProcAddress(vk_mod, c"vkGetDeviceProcAddr".as_ptr().cast::<u8>()).is_null();
            if !has_gipa || !has_gdpa {
                if loaded_by_us {
                    let _ = FreeLibrary(vk_mod);
                }
                HOOK_ACTIVE.store(false, Ordering::Release);
                return VulkanHookStatus::VulkanDllUnavailable;
            }

            let Some(mut procs) = discover_vulkan_device_procs(vk_mod, true, None) else {
                if loaded_by_us {
                    let _ = FreeLibrary(vk_mod);
                }
                HOOK_ACTIVE.store(false, Ordering::Release);
                return VulkanHookStatus::DeviceOrQueueFailed;
            };
            if loaded_by_us && !procs.held_modules.contains(&(vk_mod as usize)) {
                procs.held_modules.push(vk_mod as usize);
            } else if loaded_by_us {
                let _ = FreeLibrary(vk_mod);
            }

            VK_GET_DEVICE_PROC_ADDR.store(procs.get_device_proc_addr, Ordering::Release);

            if crate::shim_host::is_shim_hosted() {
                let cached_present = crate::shim_host::shim_get_detour_target(
                    backlot_bridge::DetourSlotId::VulkanQueuePresent,
                ) as usize;
                let target_present = if cached_present != 0 {
                    cached_present
                } else {
                    resolve_jmp_thunk_chain(procs.queue_present_addr)
                };
                let Some(Ok(_)) = crate::shim_host::shim_attach_detour_into_usize(
                    backlot_bridge::DetourSlotId::VulkanQueuePresent,
                    target_present as u64,
                    hooked_vk_queue_present as *const () as usize as u64,
                    &ORIG_QUEUE_PRESENT_ADDR,
                ) else {
                    release_held_modules(procs.held_modules);
                    VK_GET_DEVICE_PROC_ADDR.store(0, Ordering::Release);
                    HOOK_ACTIVE.store(false, Ordering::Release);
                    return VulkanHookStatus::PrologueUnsupported;
                };

                let mut resolved_create_sc_addr = 0usize;
                let cached_sc = crate::shim_host::shim_get_detour_target(
                    backlot_bridge::DetourSlotId::VulkanCreateSwapchain,
                ) as usize;
                let target_sc = if cached_sc != 0 {
                    cached_sc
                } else if procs.create_swapchain_addr != 0 {
                    resolve_jmp_thunk_chain(procs.create_swapchain_addr)
                } else {
                    0
                };
                if target_sc != 0 && target_sc != target_present {
                    if let Some(Ok(_)) = crate::shim_host::shim_attach_detour_into_usize(
                        backlot_bridge::DetourSlotId::VulkanCreateSwapchain,
                        target_sc as u64,
                        hooked_vk_create_swapchain as *const () as usize as u64,
                        &ORIG_CREATE_SWAPCHAIN_ADDR,
                    ) {
                        resolved_create_sc_addr = target_sc;
                    }
                }

                let cached_dsc = crate::shim_host::shim_get_detour_target(
                    backlot_bridge::DetourSlotId::VulkanDestroySwapchain,
                ) as usize;
                let target_dsc = if cached_dsc != 0 {
                    cached_dsc
                } else if procs.destroy_swapchain_addr != 0 {
                    resolve_jmp_thunk_chain(procs.destroy_swapchain_addr)
                } else {
                    0
                };
                if target_dsc != 0 && target_dsc != target_present && target_dsc != target_sc {
                    let _ = crate::shim_host::shim_attach_detour_into_usize(
                        backlot_bridge::DetourSlotId::VulkanDestroySwapchain,
                        target_dsc as u64,
                        hooked_vk_destroy_swapchain as *const () as usize as u64,
                        &ORIG_DESTROY_SWAPCHAIN_ADDR,
                    );
                }

                let mod_lock = HELD_VULKAN_MODULES.get_or_init(|| Mutex::new(Vec::new()));
                if let Ok(mut guard) = mod_lock.lock() {
                    guard.extend(procs.held_modules);
                }
                VULKAN_HOOK_INSTALLED.store(true, Ordering::Release);
                global_overlay_queue().set_hook_installed(true);
                return VulkanHookStatus::Installed {
                    queue_present_addr: target_present,
                    create_swapchain_addr: resolved_create_sc_addr,
                };
            }

            let Some(present_patch) = install_vulkan_detour(
                procs.queue_present_addr,
                hooked_vk_queue_present as *const () as usize,
                &ORIG_QUEUE_PRESENT_ADDR,
            ) else {
                release_held_modules(procs.held_modules);
                VK_GET_DEVICE_PROC_ADDR.store(0, Ordering::Release);
                HOOK_ACTIVE.store(false, Ordering::Release);
                return VulkanHookStatus::PrologueUnsupported;
            };

            let resolved_present_addr = present_patch.target_addr as usize;
            let mut patches = vec![present_patch];
            let mut resolved_create_sc_addr = 0usize;

            if procs.create_swapchain_addr != 0
                && procs.create_swapchain_addr != procs.queue_present_addr
            {
                if let Some(sc_patch) = install_vulkan_detour(
                    procs.create_swapchain_addr,
                    hooked_vk_create_swapchain as *const () as usize,
                    &ORIG_CREATE_SWAPCHAIN_ADDR,
                ) {
                    resolved_create_sc_addr = sc_patch.target_addr as usize;
                    patches.push(sc_patch);
                }
            }

            if procs.destroy_swapchain_addr != 0
                && procs.destroy_swapchain_addr != procs.queue_present_addr
                && procs.destroy_swapchain_addr != procs.create_swapchain_addr
            {
                if let Some(dsc_patch) = install_vulkan_detour(
                    procs.destroy_swapchain_addr,
                    hooked_vk_destroy_swapchain as *const () as usize,
                    &ORIG_DESTROY_SWAPCHAIN_ADDR,
                ) {
                    patches.push(dsc_patch);
                }
            }

            let lock = INSTALLED_VULKAN_PATCHES.get_or_init(|| Mutex::new(Vec::new()));
            if let Ok(mut guard) = lock.lock() {
                guard.extend(patches);
            }
            let mod_lock = HELD_VULKAN_MODULES.get_or_init(|| Mutex::new(Vec::new()));
            if let Ok(mut guard) = mod_lock.lock() {
                guard.extend(procs.held_modules);
            }
            VULKAN_HOOK_INSTALLED.store(true, Ordering::Release);
            global_overlay_queue().set_hook_installed(true);

            VulkanHookStatus::Installed {
                queue_present_addr: resolved_present_addr,
                create_swapchain_addr: resolved_create_sc_addr,
            }
        }
    }

    /// Restore all original Vulkan function prologue bytes and clear captured swapchain state.
    pub fn uninstall_vulkan_present_hook() {
        if !HOOK_ACTIVE.swap(false, Ordering::AcqRel) {
            return;
        }
        unsafe {
            let mut restore_pending = false;
            if crate::shim_host::is_shim_hosted() {
                crate::shim_host::shim_detach_detour(
                    backlot_bridge::DetourSlotId::VulkanQueuePresent,
                );
                crate::shim_host::shim_detach_detour(
                    backlot_bridge::DetourSlotId::VulkanCreateSwapchain,
                );
                crate::shim_host::shim_detach_detour(
                    backlot_bridge::DetourSlotId::VulkanDestroySwapchain,
                );
            } else {
                // 1. Restore the original bytes first, so no new call can enter a hook entry. A
                //    patch whose restore was refused stays recorded for a later retry.
                if let Some(lock) = INSTALLED_VULKAN_PATCHES.get() {
                    if let Ok(mut patches) = lock.lock() {
                        patches.retain(|patch| {
                            !detour::win32::write_code_patch(patch.target_addr, &patch.original_bytes)
                        });
                        restore_pending = !patches.is_empty();
                    }
                }
            }

            // 2. Let calls that are already inside an entry finish. Bounded: a present blocked
            //    in the driver must not hang shutdown.
            let _ = IN_FLIGHT_HOOK_CALLS.wait_until_drained(UNINSTALL_DRAIN_TIMEOUT);

            clear_captured_swapchain();
            // 3. The `ORIG_*_ADDR` trampoline slots are deliberately NOT cleared and the
            //    trampolines are not freed: a thread that took a detour jump just before the
            //    restore, but has not been counted yet, still needs them to reach the driver's
            //    function (`detour::publish_trampoline`, rule 2).
            VK_GET_DEVICE_PROC_ADDR.store(0, Ordering::Release);
            VULKAN_HOOK_INSTALLED.store(false, Ordering::Release);
            global_overlay_queue().set_hook_installed(false);
            if restore_pending {
                // A detour is still live in driver code: keep the hook marked active so a later
                // install cannot stack a second detour on it, and keep the modules it lives in
                // loaded.
                HOOK_ACTIVE.store(true, Ordering::Release);
                return;
            }
            if let Some(mod_lock) = HELD_VULKAN_MODULES.get() {
                if let Ok(mut mods) = mod_lock.lock() {
                    let drained: Vec<usize> = mods.drain(..).collect();
                    release_held_modules(drained);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dx12_overlay::{
        push_world_box_3d, CameraProjection, OverlayColor, OverlayDrawList,
    };

    #[test]
    fn embedded_spirv_vs_and_ps_have_valid_magic_alignment_and_header_version() {
        assert!(!VULKAN_OVERLAY_VS_SPV.is_empty());
        assert!(!VULKAN_OVERLAY_PS_SPV.is_empty());
        assert_eq!(VULKAN_OVERLAY_VS_SPV.len() % 4, 0);
        assert_eq!(VULKAN_OVERLAY_PS_SPV.len() % 4, 0);
        assert_eq!(&VULKAN_OVERLAY_VS_SPV[0..4], &[0x03, 0x02, 0x23, 0x07]);
        assert_eq!(&VULKAN_OVERLAY_PS_SPV[0..4], &[0x03, 0x02, 0x23, 0x07]);

        let vs_hdr = validate_spirv_header(VULKAN_OVERLAY_VS_SPV).expect("valid VS SPIR-V header");
        let ps_hdr = validate_spirv_header(VULKAN_OVERLAY_PS_SPV).expect("valid PS SPIR-V header");
        assert_eq!(vs_hdr.magic, SPIRV_MAGIC);
        assert_eq!(ps_hdr.magic, SPIRV_MAGIC);
        assert_eq!(vs_hdr.version_major, 1);
        assert_eq!(ps_hdr.version_major, 1);
        assert!(vs_hdr.version_minor >= 5, "expected SPIR-V 1.5+, got 1.{}", vs_hdr.version_minor);
        assert!(ps_hdr.version_minor >= 5, "expected SPIR-V 1.5+, got 1.{}", ps_hdr.version_minor);
        assert!(vs_hdr.bound > 10);
        assert!(ps_hdr.bound > 10);

        let vs_words = spirv_bytes_to_words(VULKAN_OVERLAY_VS_SPV).expect("VS words");
        let ps_words = spirv_bytes_to_words(VULKAN_OVERLAY_PS_SPV).expect("PS words");
        assert_eq!(vs_words[0], SPIRV_MAGIC);
        assert_eq!(ps_words[0], SPIRV_MAGIC);

        // Corrupt magic or unaligned buffer must be rejected cleanly.
        assert!(validate_spirv_header(&[0x00, 0x01, 0x02, 0x03]).is_none());
        assert!(validate_spirv_header(&VULKAN_OVERLAY_VS_SPV[..19]).is_none());
    }

    #[test]
    fn vulkan_push_constants_match_16_byte_shader_abi() {
        assert_eq!(core::mem::size_of::<VulkanOverlayPushConstants>(), 16);
        assert_eq!(core::mem::align_of::<VulkanOverlayPushConstants>(), 4);
        assert_eq!(core::mem::size_of::<OverlayVertex>(), 32);

        let pc = VulkanOverlayPushConstants::for_ndc_viewport(1920, 1080);
        assert!((pc.inv_viewport_x2[0] - (2.0 / 1920.0)).abs() < 1e-7);
        assert!((pc.inv_viewport_x2[1] - (2.0 / 1080.0)).abs() < 1e-7);
        assert_eq!(pc.flags, PUSH_FLAG_FLIP_Y);
        assert_eq!(pc.pad, 0);

        // Zero viewport clamps safely to 1x1 without producing NaN/Inf.
        let clamped = VulkanOverlayPushConstants::for_viewport(0, 0, PUSH_FLAG_INPUT_IS_PIXELS);
        assert!(clamped.inv_viewport_x2[0].is_finite());
        assert!(clamped.inv_viewport_x2[1].is_finite());
        assert_eq!(clamped.inv_viewport_x2, [2.0, 2.0]);
        assert_eq!(clamped.flags, PUSH_FLAG_INPUT_IS_PIXELS);
    }

    #[test]
    fn vulkan_draw_packet_matches_tessellator_for_hud_panel_and_3d_corridor_wireframe() {
        let proj = CameraProjection::from_pose(
            [0.0, -6.0, 2.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            60.0,
            1920,
            1080,
        );
        let mut draw = OverlayDrawList::default();
        draw.clear_for_tick(42, 1920, 1080);
        draw.push_filled_rect(24.0, 24.0, 320.0, 140.0, OverlayColor::PANEL_BG);
        draw.push_rect_outline(24.0, 24.0, 320.0, 140.0, 2.0, OverlayColor::ACCENT);
        draw.push_text(36.0, 34.0, 1.0, OverlayColor::WHITE, "BACKLOT VK");
        let corridor_edges = push_world_box_3d(
            &mut draw,
            &proj,
            [0.0, 4.0, 1.0],
            [1.0, 2.5, 1.2],
            2.0,
            OverlayColor::CYAN,
        );
        assert_eq!(corridor_edges, 12);

        let tess = tessellate_draw_list(&draw);
        let packet = VulkanOverlayDrawPacket::from_draw_list(&draw);

        assert_eq!(packet.tick, 42);
        assert_eq!(packet.viewport_w, 1920);
        assert_eq!(packet.viewport_h, 1080);
        assert_eq!(packet.command_count, draw.len());
        assert_eq!(packet.vertices.len(), tess.vertices.len());
        assert_eq!(packet.indices.len(), tess.indices.len());
        assert_eq!(packet.vertex_byte_len(), tess.vertices.len() * 32);
        assert_eq!(packet.index_byte_len(), tess.indices.len() * 4);
        assert_eq!(
            packet.scissor,
            VulkanOverlayViewportRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }
        );
        assert_eq!(
            packet.push_constants,
            VulkanOverlayPushConstants::for_ndc_viewport(1920, 1080)
        );
        assert!(!packet.is_empty());

        // Without captured swapchain metadata, plan fails closed (does not mark ready).
        let empty_cap = VulkanSwapchainCapture::default();
        let unready = packet.prepare_command_plan(&empty_cap, 0x1000, 0xABCD, 0, 1);
        assert!(!unready.ready_for_cmd_buffer_submit);

        // With captured swapchain + matching image index, plan marks ready with exact geometry.
        let mut cap = VulkanSwapchainCapture {
            device: 0x2000,
            swapchain: 0xABCD,
            image_format: 44, // VK_FORMAT_B8G8R8A8_UNORM
            extent_w: 2560,
            extent_h: 1440,
            image_count: 2,
            images: [0; MAX_CAPTURED_SWAPCHAIN_IMAGES],
        };
        cap.images[0] = 0x9001;
        cap.images[1] = 0x9002;

        let ready = packet.prepare_command_plan(&cap, 0x1000, 0xABCD, 1, 1);
        assert!(ready.ready_for_cmd_buffer_submit);
        assert_eq!(ready.device, 0x2000);
        assert_eq!(ready.swapchain_image, 0x9002);
        assert_eq!(ready.image_format, 44);
        assert_eq!(ready.viewport.width, 2560);
        assert_eq!(ready.viewport.height, 1440);
        assert_eq!(ready.vertex_count, tess.vertices.len() as u32);
        assert_eq!(ready.index_count, tess.indices.len() as u32);

        // Out-of-range image index fails closed cleanly.
        let oob = packet.prepare_command_plan(&cap, 0x1000, 0xABCD, 5, 1);
        assert!(!oob.ready_for_cmd_buffer_submit);
    }

    #[test]
    fn vulkan_stats_report_embedded_spirv_sizes() {
        let stats = vulkan_overlay_stats();
        assert_eq!(stats.spirv_vs_bytes, VULKAN_OVERLAY_VS_SPV.len());
        assert_eq!(stats.spirv_ps_bytes, VULKAN_OVERLAY_PS_SPV.len());
        assert!(stats.active_viewport.0 >= 1);
        assert!(stats.active_viewport.1 >= 1);
    }

    #[test]
    fn dynamic_vulkan_dll_probe_never_panics_regardless_of_driver_presence() {
        let avail = probe_vulkan_dll_availability();
        if avail.vulkan_loadable {
            assert!(
                avail.has_get_instance_proc_addr,
                "loadable vulkan-1.dll should export vkGetInstanceProcAddr"
            );
            assert!(
                avail.has_get_device_proc_addr,
                "loadable vulkan-1.dll should export vkGetDeviceProcAddr"
            );
        } else {
            assert!(!avail.vulkan_loaded_in_process);
            assert!(!avail.has_get_instance_proc_addr);
            assert!(!avail.has_get_device_proc_addr);
        }

        // If a real Vulkan driver is present on Windows, verify our SPIR-V shaders load cleanly.
        #[cfg(target_os = "windows")]
        if let Some((vs_ok, ps_ok)) = win32_vulkan::validate_embedded_spirv_on_driver() {
            assert!(vs_ok, "hardware Vulkan driver rejected backlot_overlay_vs.spv");
            assert!(ps_ok, "hardware Vulkan driver rejected backlot_overlay_ps.spv");
        }
    }
}
