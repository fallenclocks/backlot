use serde::{Deserialize, Serialize};

use crate::{
    command_queue::StampedCommand,
    intercept::InterceptedGameEvent,
    ipc::{LiveNativeArg, LiveNativeCallResult, LiveNativeTraceEntry, LiveSkeletonInspectResult},
    streaming::{StreamResourceKind, StreamResourceStatus},
    types::{AnimDictHash, EntityHandle, SpatialClearance, SurfaceHit, TickId, WorldSnapshot},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeCapabilities {
    pub supports_additive_bone_masks: bool,
    pub supports_two_bone_ik: bool,
    pub supports_continuous_euphoria: bool,
    pub supports_scaleform_hud: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnimDictStatus {
    Unloaded,
    Loading,
    Loaded,
    Missing,
}

/// Engine-agnostic contract implemented by `MockBridge` (headless CI/macOS)
/// and `backlot-native` (Windows RAGE 8/9 script fiber).
pub trait GameBridge: Send + 'static {
    fn capabilities(&self) -> BridgeCapabilities;

    /// Populate `out` in-place (reusing existing Vec capacities).
    /// Must be called strictly on the host simulation tick.
    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot);

    /// Drain and execute a batch of validated commands on the host simulation tick.
    /// Returns the number of commands dropped due to stale/invalid entity handles.
    fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32;

    /// Query streaming readiness for a requested animation dictionary.
    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus;

    /// Query streaming readiness for any tracked resource kind (`Model`, `AnimDict`, `PtfxAsset`).
    fn stream_resource_status(&self, kind: StreamResourceKind, hash: u64) -> StreamResourceStatus {
        match kind {
            StreamResourceKind::AnimDict => self.anim_dict_status(hash),
            StreamResourceKind::Model | StreamResourceKind::PtfxAsset => AnimDictStatus::Unloaded,
        }
    }

    /// Drain intercepted inbound game events collected on the previous simulation tick.
    fn drain_inbound_events(&mut self) -> Vec<InterceptedGameEvent> {
        Vec::new()
    }

    /// Drain IDs of registered native RAGE prompts completed by the player on this tick.
    fn drain_completed_prompts(&mut self) -> Vec<u64> {
        Vec::new()
    }

    /// Synchronous ground/surface raycast for anchor resolution (main tick only).
    fn raycast_surface(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        ignore: &[EntityHandle],
    ) -> Option<SurfaceHit>;

    /// Returns `true` when an online / multiplayer network session is active (fail-closed safety gate).
    fn is_online_session_active(&mut self) -> bool {
        false
    }

    /// Short human-readable label for the active execution backend (`mock`, `stub`, `scripthook`, `direct_rage`).
    fn backend_mode_label(&self) -> &'static str {
        "mock"
    }

    /// Invoke a single native by canonical name or hex hash on the live script fiber (dev/diagnostics).
    fn invoke_live_native(
        &mut self,
        name_or_hash: &str,
        _args: &[LiveNativeArg],
    ) -> LiveNativeCallResult {
        LiveNativeCallResult {
            ok: false,
            native_name: name_or_hash.to_string(),
            error: Some("live native invocation is not supported on this bridge".into()),
            ..LiveNativeCallResult::default()
        }
    }

    /// Return up to `limit` most recent live native / anim / camera trace entries.
    fn recent_native_traces(&self, _limit: usize) -> Vec<LiveNativeTraceEntry> {
        Vec::new()
    }

    /// Inspect an entity's live `crSkeleton` (read-only memory vs `GET_PED_BONE_COORDS`) and
    /// optionally toggle `crSkeleton::Update` write enablement on the live script fiber.
    fn inspect_live_skeleton(
        &mut self,
        _actor_raw: u32,
        _set_write_enabled: Option<bool>,
    ) -> LiveSkeletonInspectResult {
        LiveSkeletonInspectResult {
            ok: false,
            error: Some("live skeleton inspection is not supported on this bridge".into()),
            ..LiveSkeletonInspectResult::default()
        }
    }

    /// Synchronous ground-slope & bounding clearance probe before entering Stage 2.
    fn check_spatial_clearance(
        &self,
        origin: [f32; 3],
        _radius_m: f32,
        max_slope_deg: f32,
        ignore: &[EntityHandle],
    ) -> SpatialClearance {
        if let Some(hit) = self.raycast_surface(
            [origin[0], origin[1], origin[2] + 1.0],
            [0.0, 0.0, -1.0],
            3.0,
            ignore,
        ) {
            let slope_deg = hit.normal[2].clamp(-1.0, 1.0).acos().to_degrees();
            SpatialClearance {
                clear: slope_deg <= max_slope_deg,
                ground_slope_deg: slope_deg,
                obstruction_dist_m: None,
            }
        } else {
            SpatialClearance {
                clear: false,
                ground_slope_deg: 90.0,
                obstruction_dist_m: None,
            }
        }
    }
}
