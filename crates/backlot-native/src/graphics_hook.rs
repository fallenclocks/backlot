//! Unified multi-API graphics hook dispatcher coordinating Backlot's dynamic DX12 (`dxgi.dll` /
//! `d3d12.dll`) and Vulkan (`vulkan-1.dll`) overlay hooks without static linkage or unwanted DLL
//! injection.

use core::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

use crate::vulkan_overlay::{
    try_install_vulkan_present_hook_with_load, uninstall_vulkan_present_hook, VulkanHookStatus,
};

/// Operator or config preference controlling which live graphics API hook(s) Backlot arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderBackendPreference {
    /// Probe currently loaded graphics DLLs (`vulkan-1.dll` vs `d3d12.dll` / `dxgi.dll`) without
    /// loading new DLLs: arm Vulkan if only Vulkan is loaded, DX12 if only DX12/DXGI is loaded,
    /// both safely if both are present, or default to DX12 when neither is loaded yet.
    #[default]
    Auto,
    /// Arm only the DX12 / DXGI `IDXGISwapChain::Present` hook.
    Dx12Only,
    /// Arm only the Vulkan `vkQueuePresentKHR` / `vkCreateSwapchainKHR` hook.
    VulkanOnly,
    /// Do not install any live graphics API hook (headless / IPC-only mode).
    Disabled,
}

impl RenderBackendPreference {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dx12Only => "dx12",
            Self::VulkanOnly => "vulkan",
            Self::Disabled => "disabled",
        }
    }

    pub fn parse_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "dx12" | "dx12_only" | "d3d12" => Some(Self::Dx12Only),
            "vulkan" | "vulkan_only" | "vk" => Some(Self::VulkanOnly),
            "disabled" | "none" | "off" => Some(Self::Disabled),
            _ => None,
        }
    }
}

/// Active rendering backend currently driving Backlot's live overlay presentation.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveRenderBackend {
    #[default]
    None = 0,
    Dx12 = 1,
    Vulkan = 2,
}

impl ActiveRenderBackend {
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Dx12,
            2 => Self::Vulkan,
            _ => Self::None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Dx12 => "dx12",
            Self::Vulkan => "vulkan",
        }
    }
}

static ACTIVE_RENDER_BACKEND: AtomicU8 = AtomicU8::new(ActiveRenderBackend::None as u8);

/// Read the process-wide active graphics rendering backend.
pub fn active_render_backend() -> ActiveRenderBackend {
    ActiveRenderBackend::from_u8(ACTIVE_RENDER_BACKEND.load(Ordering::Acquire))
}

/// Update the process-wide active graphics rendering backend atomically.
pub fn set_active_render_backend(backend: ActiveRenderBackend) {
    ACTIVE_RENDER_BACKEND.store(backend as u8, Ordering::Release);
}

/// Return `"dx12"`, `"vulkan"`, or `"none"` for telemetry, HUD banners, and Studio IPC.
pub fn active_render_backend_name() -> &'static str {
    active_render_backend().as_str()
}

/// Non-loading snapshot of graphics API modules currently mapped in the host process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphicsApiProbe {
    pub dx12_loaded: bool,
    pub dxgi_loaded: bool,
    pub vulkan_loaded: bool,
    pub recommended_backend: ActiveRenderBackend,
}

impl GraphicsApiProbe {
    /// Compute the probe summary and recommended backend from module-presence booleans.
    pub const fn from_loaded_modules(
        dx12_loaded: bool,
        dxgi_loaded: bool,
        vulkan_loaded: bool,
    ) -> Self {
        let recommended_backend = if vulkan_loaded && !dx12_loaded {
            // Even when `dxgi.dll` is loaded for monitor/adapter enumeration on Windows (common in
            // RDR2 Vulkan), `vulkan-1.dll` without `d3d12.dll` strongly indicates a Vulkan title.
            ActiveRenderBackend::Vulkan
        } else if dx12_loaded || dxgi_loaded {
            ActiveRenderBackend::Dx12
        } else if vulkan_loaded {
            ActiveRenderBackend::Vulkan
        } else {
            ActiveRenderBackend::None
        };
        Self {
            dx12_loaded,
            dxgi_loaded,
            vulkan_loaded,
            recommended_backend,
        }
    }
}

/// Pure, deterministic hook installation plan derived from [`RenderBackendPreference`] and
/// [`GraphicsApiProbe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphicsHookPlan {
    pub install_dx12: bool,
    pub install_vulkan: bool,
    pub allow_vulkan_load: bool,
}

/// Resolve which API hook(s) should be installed for `(pref, probe)`.
pub const fn resolve_hook_plan(
    pref: RenderBackendPreference,
    probe: GraphicsApiProbe,
) -> GraphicsHookPlan {
    match pref {
        RenderBackendPreference::Disabled => GraphicsHookPlan {
            install_dx12: false,
            install_vulkan: false,
            allow_vulkan_load: false,
        },
        RenderBackendPreference::Dx12Only => GraphicsHookPlan {
            install_dx12: true,
            install_vulkan: false,
            allow_vulkan_load: false,
        },
        RenderBackendPreference::VulkanOnly => GraphicsHookPlan {
            install_dx12: false,
            install_vulkan: true,
            allow_vulkan_load: true,
        },
        RenderBackendPreference::Auto => {
            let has_dx = probe.dx12_loaded || probe.dxgi_loaded;
            let has_vk = probe.vulkan_loaded;
            match (has_dx, has_vk) {
                (false, true) => GraphicsHookPlan {
                    install_dx12: false,
                    install_vulkan: true,
                    allow_vulkan_load: false,
                },
                (true, false) => GraphicsHookPlan {
                    install_dx12: true,
                    install_vulkan: false,
                    allow_vulkan_load: false,
                },
                (true, true) => GraphicsHookPlan {
                    // Both API DLLs are loaded (common in launchers and RDR2); arm both hooks
                    // safely and let whichever swapchain presents first claim ActiveRenderBackend.
                    install_dx12: true,
                    install_vulkan: true,
                    allow_vulkan_load: false,
                },
                (false, false) => GraphicsHookPlan {
                    // Neither API DLL is mapped yet; default to DX12.
                    install_dx12: true,
                    install_vulkan: false,
                    allow_vulkan_load: false,
                },
            }
        }
    }
}

/// Cross-platform mirror of `dx12_overlay::win32_dx12::Dx12HookStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dx12HookState {
    NotAttempted,
    Installed {
        present_addr: usize,
        resize_addr: usize,
    },
    AlreadyInstalled,
    Dx12Unavailable,
    DeviceOrSwapChainFailed,
    PrologueUnsupported,
    UnsupportedPlatform,
}

impl Dx12HookState {
    pub const fn is_installed_or_already(self) -> bool {
        matches!(self, Self::Installed { .. } | Self::AlreadyInstalled)
    }
}

#[cfg(target_os = "windows")]
impl From<crate::dx12_overlay::win32_dx12::Dx12HookStatus> for Dx12HookState {
    fn from(status: crate::dx12_overlay::win32_dx12::Dx12HookStatus) -> Self {
        use crate::dx12_overlay::win32_dx12::Dx12HookStatus;
        match status {
            Dx12HookStatus::Installed {
                present_addr,
                resize_addr,
            } => Self::Installed {
                present_addr,
                resize_addr,
            },
            Dx12HookStatus::AlreadyInstalled => Self::AlreadyInstalled,
            Dx12HookStatus::Dx12Unavailable => Self::Dx12Unavailable,
            Dx12HookStatus::DeviceOrSwapChainFailed => Self::DeviceOrSwapChainFailed,
            Dx12HookStatus::PrologueUnsupported => Self::PrologueUnsupported,
        }
    }
}

/// Combined installation outcome across DX12 and Vulkan overlay hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphicsHookSummary {
    pub preference: RenderBackendPreference,
    pub probe: GraphicsApiProbe,
    pub plan: GraphicsHookPlan,
    pub dx12_state: Dx12HookState,
    pub vulkan_status: Option<VulkanHookStatus>,
    pub active_backend: ActiveRenderBackend,
}

impl GraphicsHookSummary {
    pub const fn is_dx12_installed(&self) -> bool {
        self.dx12_state.is_installed_or_already()
    }

    pub const fn is_vulkan_installed(&self) -> bool {
        matches!(
            self.vulkan_status,
            Some(VulkanHookStatus::Installed { .. } | VulkanHookStatus::AlreadyInstalled)
        )
    }

    pub const fn is_any_hook_installed(&self) -> bool {
        self.is_dx12_installed() || self.is_vulkan_installed()
    }
}

#[cfg(target_os = "windows")]
mod win32_probe {
    #![allow(unsafe_code)]

    use core::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
    }

    pub fn is_module_loaded(name: &core::ffi::CStr) -> bool {
        unsafe { !GetModuleHandleA(name.as_ptr().cast::<u8>()).is_null() }
    }
}

/// Inspect which graphics API DLLs are already loaded in the current process using strictly
/// non-loading `GetModuleHandleA` checks on Windows (never injects unused DLLs into the game).
pub fn probe_loaded_graphics_apis() -> GraphicsApiProbe {
    #[cfg(target_os = "windows")]
    {
        let dx12_loaded = win32_probe::is_module_loaded(c"d3d12.dll");
        let dxgi_loaded = win32_probe::is_module_loaded(c"dxgi.dll");
        let vulkan_loaded = win32_probe::is_module_loaded(c"vulkan-1.dll");
        GraphicsApiProbe::from_loaded_modules(dx12_loaded, dxgi_loaded, vulkan_loaded)
    }
    #[cfg(not(target_os = "windows"))]
    {
        GraphicsApiProbe::from_loaded_modules(false, false, false)
    }
}

/// Probe the host process and install the DX12 and/or Vulkan overlay hook(s) according to `pref`.
pub fn try_install_graphics_hooks(pref: RenderBackendPreference) -> GraphicsHookSummary {
    let probe = probe_loaded_graphics_apis();
    let plan = resolve_hook_plan(pref, probe);

    let vulkan_status = if plan.install_vulkan {
        Some(try_install_vulkan_present_hook_with_load(
            plan.allow_vulkan_load,
        ))
    } else {
        None
    };

    let dx12_state = if plan.install_dx12 {
        #[cfg(target_os = "windows")]
        {
            crate::dx12_overlay::win32_dx12::try_install_dx12_present_hook().into()
        }
        #[cfg(not(target_os = "windows"))]
        {
            Dx12HookState::UnsupportedPlatform
        }
    } else {
        Dx12HookState::NotAttempted
    };

    let dx12_ok = dx12_state.is_installed_or_already();
    let vk_ok = matches!(
        vulkan_status,
        Some(VulkanHookStatus::Installed { .. } | VulkanHookStatus::AlreadyInstalled)
    );

    match (dx12_ok, vk_ok) {
        (true, false) => set_active_render_backend(ActiveRenderBackend::Dx12),
        (false, true) => set_active_render_backend(ActiveRenderBackend::Vulkan),
        (true, true) => {
            // Both hooks armed safely; preserve any live backend already claimed by a Present
            // call, otherwise wait until the first swapchain presents.
        }
        (false, false) => {
            if pref == RenderBackendPreference::Disabled {
                set_active_render_backend(ActiveRenderBackend::None);
            }
        }
    }

    GraphicsHookSummary {
        preference: pref,
        probe,
        plan,
        dx12_state,
        vulkan_status,
        active_backend: active_render_backend(),
    }
}

/// Uninstall any active DX12 and Vulkan overlay hooks and reset [`active_render_backend`] to
/// [`ActiveRenderBackend::None`].
pub fn uninstall_graphics_hooks() {
    uninstall_vulkan_present_hook();
    #[cfg(target_os = "windows")]
    crate::dx12_overlay::win32_dx12::uninstall_dx12_present_hook();
    set_active_render_backend(ActiveRenderBackend::None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static BACKEND_STATE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn resolve_hook_plan_covers_all_auto_and_explicit_combinations() {
        // 1. Vulkan only loaded
        let p_vk_only = GraphicsApiProbe::from_loaded_modules(false, false, true);
        assert_eq!(p_vk_only.recommended_backend, ActiveRenderBackend::Vulkan);
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::Auto, p_vk_only),
            GraphicsHookPlan {
                install_dx12: false,
                install_vulkan: true,
                allow_vulkan_load: false,
            }
        );

        // 2. DX12 only loaded
        let p_dx12_only = GraphicsApiProbe::from_loaded_modules(true, false, false);
        assert_eq!(p_dx12_only.recommended_backend, ActiveRenderBackend::Dx12);
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::Auto, p_dx12_only),
            GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: false,
                allow_vulkan_load: false,
            }
        );

        // 3. DXGI only loaded (no d3d12 yet, no vulkan)
        let p_dxgi_only = GraphicsApiProbe::from_loaded_modules(false, true, false);
        assert_eq!(p_dxgi_only.recommended_backend, ActiveRenderBackend::Dx12);
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::Auto, p_dxgi_only),
            GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: false,
                allow_vulkan_load: false,
            }
        );

        // 4. Both DX12/DXGI and Vulkan loaded (common in launchers / RDR2)
        let p_both_d3d12_vk = GraphicsApiProbe::from_loaded_modules(true, true, true);
        assert_eq!(p_both_d3d12_vk.recommended_backend, ActiveRenderBackend::Dx12);
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::Auto, p_both_d3d12_vk),
            GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: true,
                allow_vulkan_load: false,
            }
        );

        let p_dxgi_and_vk = GraphicsApiProbe::from_loaded_modules(false, true, true);
        assert_eq!(p_dxgi_and_vk.recommended_backend, ActiveRenderBackend::Vulkan);
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::Auto, p_dxgi_and_vk),
            GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: true,
                allow_vulkan_load: false,
            }
        );

        // 5. Neither loaded yet -> defaults safely to DX12
        let p_neither = GraphicsApiProbe::from_loaded_modules(false, false, false);
        assert_eq!(p_neither.recommended_backend, ActiveRenderBackend::None);
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::Auto, p_neither),
            GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: false,
                allow_vulkan_load: false,
            }
        );

        // 6. Explicit Dx12Only overrides probe
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::Dx12Only, p_vk_only),
            GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: false,
                allow_vulkan_load: false,
            }
        );

        // 7. Explicit VulkanOnly overrides probe and allows loading vulkan-1.dll
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::VulkanOnly, p_dx12_only),
            GraphicsHookPlan {
                install_dx12: false,
                install_vulkan: true,
                allow_vulkan_load: true,
            }
        );

        // 8. Explicit Disabled arms neither backend regardless of loaded DLLs
        assert_eq!(
            resolve_hook_plan(RenderBackendPreference::Disabled, p_both_d3d12_vk),
            GraphicsHookPlan {
                install_dx12: false,
                install_vulkan: false,
                allow_vulkan_load: false,
            }
        );
    }

    #[test]
    fn active_render_backend_atomic_transitions_and_names_work() {
        let _guard = BACKEND_STATE_TEST_LOCK.lock().unwrap();

        set_active_render_backend(ActiveRenderBackend::None);
        assert_eq!(active_render_backend(), ActiveRenderBackend::None);
        assert_eq!(active_render_backend_name(), "none");

        set_active_render_backend(ActiveRenderBackend::Dx12);
        assert_eq!(active_render_backend(), ActiveRenderBackend::Dx12);
        assert_eq!(active_render_backend_name(), "dx12");

        set_active_render_backend(ActiveRenderBackend::Vulkan);
        assert_eq!(active_render_backend(), ActiveRenderBackend::Vulkan);
        assert_eq!(active_render_backend_name(), "vulkan");

        // Unknown raw discriminants decode safely to None.
        assert_eq!(ActiveRenderBackend::from_u8(99), ActiveRenderBackend::None);

        set_active_render_backend(ActiveRenderBackend::None);
        assert_eq!(active_render_backend_name(), "none");
    }

    #[test]
    fn preference_parsing_and_disabled_install_never_inject_hooks() {
        let _guard = BACKEND_STATE_TEST_LOCK.lock().unwrap();

        assert_eq!(
            RenderBackendPreference::parse_str("AUTO"),
            Some(RenderBackendPreference::Auto)
        );
        assert_eq!(
            RenderBackendPreference::parse_str("dx12"),
            Some(RenderBackendPreference::Dx12Only)
        );
        assert_eq!(
            RenderBackendPreference::parse_str("vk"),
            Some(RenderBackendPreference::VulkanOnly)
        );
        assert_eq!(
            RenderBackendPreference::parse_str("disabled"),
            Some(RenderBackendPreference::Disabled)
        );
        assert_eq!(RenderBackendPreference::parse_str("opengl"), None);

        let summary = try_install_graphics_hooks(RenderBackendPreference::Disabled);
        assert_eq!(summary.preference, RenderBackendPreference::Disabled);
        assert_eq!(summary.dx12_state, Dx12HookState::NotAttempted);
        assert_eq!(summary.vulkan_status, None);
        assert!(!summary.is_any_hook_installed());
        assert_eq!(summary.active_backend, ActiveRenderBackend::None);
    }

    #[test]
    fn probe_loaded_graphics_apis_is_non_loading_and_consistent() {
        let first = probe_loaded_graphics_apis();
        let second = probe_loaded_graphics_apis();
        assert_eq!(first, second);
    }
}
