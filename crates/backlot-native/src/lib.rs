//! Isolated RAGE 8/9 FFI backend (strictly bound to the host RAGE script fiber).
//! All Windows-specific hooking lives behind `#[cfg(target_os = "windows")]`.

use backlot_bridge::BridgeCapabilities;
use backlot_scan::SignatureChain;

/// Placeholder AoB signature table for future official GTA VI PC RAGE 9 hooking.
/// Every offset must pass `SignatureChain::resolve` (unique match) before any hook activates.
pub const RAGE9_SIGNATURE_CHAINS: &[SignatureChain] = &[
    SignatureChain {
        symbol: "rage_script_fiber_tick",
        patterns: &[],
    },
    SignatureChain {
        symbol: "rage_ped_pool",
        patterns: &[],
    },
];

/// Returns true only when compiled for Windows targets where RAGE hooking is supported.
pub const fn is_rage_target_supported() -> bool {
    cfg!(target_os = "windows")
}

/// Capabilities expected once the official PC RAGE 9 backend is wired.
pub const fn planned_rage9_capabilities() -> BridgeCapabilities {
    BridgeCapabilities {
        supports_additive_bone_masks: true,
        supports_two_bone_ik: true,
        supports_continuous_euphoria: true,
        supports_scaleform_hud: true,
    }
}
