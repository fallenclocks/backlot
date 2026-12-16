use serde::{Deserialize, Serialize};

use crate::{
    calibration::RigCalibration,
    capability::{CapabilitySet, OpReport},
    command_queue::StampedCommand,
    intercept::InterceptedGameEvent,
    ipc::{LiveNativeArg, LiveNativeCallResult, LiveNativeTraceEntry, LiveSkeletonInspectResult},
    perception::WorldPerceptionSnapshot,
    streaming::{StreamResourceKind, StreamResourceStatus},
    types::{
        AnimDictHash, EntityHandle, ProbeEntityKind, SceneInstanceId, SpatialClearance, SurfaceHit, TickId,
        WorldProbeHit, WorldProbeRequest, WorldSnapshot,
    },
};

/// What a backend is, and what it can do right now.
///
/// The four `supports_*` flags describe the backend's design tier. They are fixed for the life
/// of the bridge and only feed the boot self-test. `live` is the part that answers "can this
/// backend do X at this moment": it is recomputed on every call from real state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeCapabilities {
    pub supports_additive_bone_masks: bool,
    pub supports_two_bone_ik: bool,
    pub supports_continuous_euphoria: bool,
    pub supports_scaleform_hud: bool,
    /// The named capabilities the backend supports right now. Empty while the backend is not
    /// attached to a game or its safety gate is not confirmed.
    #[serde(default)]
    pub live: CapabilitySet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnimDictStatus {
    Unloaded,
    Loading,
    Loaded,
    Missing,
}

/// Only a verified zero-variant item may omit its state during reapplication.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExactComponentKind {
    #[default]
    Stateful,
    Stateless,
    /// Rendered tag fingerprint only. Never apply or remove it.
    Retained,
}

/// Default forward placement distance (meters) when spawning a temporary test actor.
pub const TEST_ACTOR_DEFAULT_DISTANCE_M: f32 = 1.8;
/// Minimum allowed forward placement distance (meters) for a temporary test actor.
pub const TEST_ACTOR_MIN_DISTANCE_M: f32 = 1.0;
/// Maximum allowed forward placement distance (meters) for a temporary test actor.
pub const TEST_ACTOR_MAX_DISTANCE_M: f32 = 3.0;

fn default_test_actor_distance_m() -> f32 {
    TEST_ACTOR_DEFAULT_DISTANCE_M
}

/// Engine-agnostic specification for spawning a temporary bench/test actor.
///
/// Named `preset_id` values (for example `female_default`, `male_default`, `female_heavy`,
/// `male_heavy`, `male_broad`, `female_slender`) are resolved to game-specific ped models
/// strictly inside the active game backend.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestActorPreset {
    pub preset_id: String,
    #[serde(default)]
    pub outfit_preset: i32,
    #[serde(default = "default_test_actor_distance_m")]
    pub distance_m: f32,
    #[serde(default)]
    pub lock_player_stage: bool,
}

impl TestActorPreset {
    pub fn new(preset_id: impl Into<String>) -> Self {
        Self {
            preset_id: preset_id.into(),
            outfit_preset: 0,
            distance_m: TEST_ACTOR_DEFAULT_DISTANCE_M,
            lock_player_stage: false,
        }
    }

    /// Return `distance_m` clamped to `[1.0, 3.0]`, falling back to `1.8` if non-finite.
    pub fn clamped_distance_m(&self) -> f32 {
        if self.distance_m.is_finite() {
            self.distance_m
                .clamp(TEST_ACTOR_MIN_DISTANCE_M, TEST_ACTOR_MAX_DISTANCE_M)
        } else {
            TEST_ACTOR_DEFAULT_DISTANCE_M
        }
    }
}

impl Default for TestActorPreset {
    fn default() -> Self {
        Self::new("female_default")
    }
}

/// Deterministic player stage anchor `(position, heading_deg)` used across multi-pass
/// live retargeting benchmarks so terrain, spacing, and camera framing remain identical.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchStageAnchor {
    pub pos: [f32; 3],
    pub heading_deg: f32,
}

/// One temporary single-player test actor. Spawning never replaces an existing actor.
#[derive(Clone, Debug, PartialEq)]
pub enum TestActorCommand {
    SpawnFemale,
    SpawnMale,
    SpawnPreset(TestActorPreset),
    Poll,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestActorStatus {
    Empty,
    Loading,
    Ready(EntityHandle),
}

/// One lossless wardrobe record. An unknown wearable state is never restorable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExactComponent {
    pub kind: ExactComponentKind,
    pub component_hash: u32,
    pub category_hash: u32,
    pub wearable_state_hash: u32,
    pub drawable_hash: u32,
    pub albedo_hash: u32,
    pub normal_hash: u32,
    pub material_hash: u32,
    pub palette_hash: u32,
    pub tint0: i32,
    pub tint1: i32,
    pub tint2: i32,
    pub layer_order: u16,
}

impl ExactComponent {
    pub fn is_captured(&self) -> bool {
        let valid = |hash| !matches!(hash, 0 | u32::MAX);
        valid(self.category_hash) && match self.kind {
            ExactComponentKind::Stateful => valid(self.component_hash) && valid(self.wearable_state_hash),
            ExactComponentKind::Stateless => valid(self.component_hash) && self.wearable_state_hash == 0,
            ExactComponentKind::Retained => self.component_hash == 0 && self.wearable_state_hash == 0,
        }
    }
}

/// Canonical layer order and zeroed unused entries permit exact readback comparisons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactOutfit {
    pub model: u64,
    pub count: usize,
    pub components: [ExactComponent; 64],
}

impl Default for ExactOutfit {
    fn default() -> Self {
        Self { model: 0, count: 0, components: [ExactComponent::default(); 64] }
    }
}

/// Rendered MetaPed evidence only. Never use these hashes as an outfit restore recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderedBodySlot {
    pub category: u32,
    pub drawable: u32,
    pub albedo: u32,
    pub normal: u32,
    pub material: u32,
}

/// A missing slot means its category was absent in both complete rendered tag scans.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RenderedBodySlots {
    pub model: u32,
    pub upper: Option<RenderedBodySlot>,
    pub lower: Option<RenderedBodySlot>,
}

/// Native texture dictionary evidence only. This does not prove drawable registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamedTextureStatus {
    Missing,
    Registered,
    Loaded,
}

/// A specific live actor, not a persistent save identity.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BodyBinding {
    pub actor: EntityHandle,
    pub owner: u64,
    pub model: u32,
}

impl core::fmt::Debug for BodyBinding {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BodyBinding")
            .field("actor", &self.actor)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// IDs select an already-rendered pair. They are never passed directly to setters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodySlotSource {
    pub witness: BodyBinding,
    pub upper_drawable: u32,
    pub upper_albedo: u32,
    pub lower_drawable: u32,
    pub lower_albedo: u32,
}

/// Identity of a verified startup package. Only the first ten lowercase
/// hex digits of the manifest digest become resource names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreparedBody {
    pub stem: [u8; 10],
    pub female: bool,
}

impl PreparedBody {
    /// Upper drawable and albedo followed by lower drawable and albedo.
    pub fn ids(self) -> Option<[u32; 4]> {
        if !self.stem.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        let mut name = *b"bl_0000000000_u_ab";
        name[3..13].copy_from_slice(&self.stem);
        let ids = [(b'u', 15), (b'u', 18), (b'l', 15), (b'l', 18)].map(|(side, n)| {
            name[14] = side;
            crate::joaat(std::str::from_utf8(&name[..n]).expect("ASCII resource name"))
        });
        if ids.iter().enumerate().any(|(i, id)| {
            matches!(*id, 0 | u32::MAX) || ids[..i].contains(id)
        }) {
            return None;
        }
        Some(ids)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodySlotCommand {
    Begin(BodySlotSource),
    Change(BodySlotSource),
    /// A prepared catalog cannot authorize first use. A distinct same-model
    /// actor must already render both pairs. Preserve the target's secondary maps.
    BeginPrepared(PreparedBody, BodyBinding),
    ChangePrepared(PreparedBody, BodyBinding),
    Poll,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodySlotStatus {
    Applied,
    /// Poll on a later snapshot. No repeated application is needed.
    Pending,
    /// The original is still held. Poll for readback or explicitly retry Restore.
    RecoveryPending,
    Restored,
    /// Begin was undone, or Change was undone to the last verified pair.
    RolledBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodySlotError {
    GateClosed,
    StaleActor,
    OwnerChanged,
    Unsupported,
    Unavailable,
    Busy,
    Conflict,
}

/// Engine-agnostic contract implemented by `MockBridge` (headless CI/macOS)
/// and `backlot-native` (Windows RAGE 8/9 script fiber).
pub trait GameBridge: Send + 'static {
    /// Read-only. Unknown includes unavailable handlers and inconsistent observations.
    fn streamed_texture_status(&self, _id: u32) -> Option<StreamedTextureStatus> {
        None
    }

    /// Actor-local transaction. Never treats a package hash as proof.
    fn body_slot_transaction(&mut self, _target: BodyBinding, _command: BodySlotCommand)
        -> Result<BodySlotStatus, BodySlotError>
    {
        Err(BodySlotError::Unsupported)
    }

    fn test_actor(&mut self, _command: TestActorCommand) -> Result<TestActorStatus, &'static str> {
        Err("Unavailable")
    }

    /// Capture or restore a deterministic player stage anchor `(pos, heading_deg)` for
    /// single-session multi-body retargeting benchmarks.
    ///
    /// - Passing `None` for both arguments captures the player's current pose once (and snaps
    ///   back to that exact anchor on subsequent calls).
    /// - Passing explicit coordinates and/or heading updates the anchor and snaps the player to it.
    fn reset_bench_stage(
        &mut self,
        _anchor_pos: Option<[f32; 3]>,
        _anchor_heading_deg: Option<f32>,
    ) -> Result<BenchStageAnchor, &'static str> {
        Err("Unavailable")
    }

    fn rendered_body_slots(&self, _actor: EntityHandle) -> Result<RenderedBodySlots, &'static str> {
        Err("unsupported")
    }

    /// Only return complete snapshots when both writes and exact readback are supported.
    /// The nonzero owner token must change on replacement, including handle reuse.
    fn capture_exact_outfit(&self, _actor: EntityHandle) -> Option<(u64, ExactOutfit)> {
        None
    }

    /// Number of supported garments with a verified, reversible fitting path.
    fn fitting_clothing_count(&self, _actor: EntityHandle, _owner: u64) -> Option<usize> {
        None
    }

    /// Recheck original and owner before writing. Verify the result and roll back on failure.
    fn remove_fitting_clothing(
        &mut self,
        _actor: EntityHandle,
        _owner: u64,
        _original: &ExactOutfit,
    ) -> bool {
        false
    }

    /// Read-only preflight. Require one removable coat and a verifiable remaining outfit.
    fn exact_coat_ready(&self, _actor: EntityHandle, _owner: u64) -> bool {
        false
    }

    /// Revalidate identity and generation on every write. Never touch body selections.
    fn remove_exact_coat(&mut self, _actor: EntityHandle, _owner: u64) -> bool {
        false
    }

    /// Restore and verify the previously captured components on the same owner.
    fn restore_exact_outfit(&mut self, _actor: EntityHandle, _owner: u64, _outfit: &ExactOutfit) -> bool {
        false
    }

    /// The backend's design tier and what it can do right now. Cheap: called every tick.
    fn capabilities(&self) -> BridgeCapabilities;

    /// The ops that were unsupported or failed since the last call, then forgets them.
    ///
    /// A backend that cannot tell reports nothing. Never allocates.
    fn take_op_report(&mut self) -> OpReport {
        OpReport::EMPTY
    }

    /// Populate `out` in-place (reusing existing Vec capacities).
    /// Must be called strictly on the host simulation tick.
    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot);

    /// Drain and execute a batch of validated commands on the host simulation tick.
    /// Returns the number of commands dropped due to stale/invalid entity handles.
    fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32;

    /// Query streaming readiness for a requested animation dictionary.
    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus;

    /// Resolve `(actor_entity_ptr, skeleton_signature)` when available. The signature
    /// is shared across actors and cannot establish vertex-buffer ownership.
    fn resolve_actor_native_binding(&self, _actor: EntityHandle) -> Option<(u64, u64)> {
        None
    }

    /// Free only this scene's pooled appearance. Never restore it onto a new occupant.
    fn discard_appearance_snapshot(&mut self, _actor: EntityHandle, _scene: SceneInstanceId) {}

    /// Forget stale per-actor scene writes without sending cleanup to the game.
    fn discard_actor_scene_state(&mut self, _actor: EntityHandle) {}

    /// Explicit, read-only wardrobe diagnostic. A matching count grants no write authority.
    fn probe_outfit_capture(
        &self,
        _actor: EntityHandle,
        _single_player_safe: bool,
    ) -> Result<usize, &'static str> {
        Err("unavailable")
    }

    /// Test an earlier CPed binding independently of drawable readiness and snapshot
    /// visibility. False proves disappearance or reuse. None defers all cleanup.
    fn actor_owner_matches(&self, actor: EntityHandle, owner: u64) -> Option<bool> {
        self.resolve_actor_native_binding(actor)
            .and_then(|(now, _)| (now != 0).then_some(now == owner))
    }

    /// Query streaming readiness for any tracked resource kind (`Model`, `AnimDict`, `PtfxAsset`).
    fn stream_resource_status(&self, kind: StreamResourceKind, hash: u64) -> StreamResourceStatus {
        match kind {
            StreamResourceKind::AnimDict => self.anim_dict_status(hash),
            StreamResourceKind::Model | StreamResourceKind::PtfxAsset => AnimDictStatus::Unloaded,
        }
    }

    /// Notify headless/mock bridges that `clip_hash` stores Canonical T-Pose overrides
    /// (`BclipFlags::TPOSE_REFERENCE`) so `default_biped_local_bones` FK simulation retargets
    /// arms accurately. Live RAGE bridges already retarget from Canonical T-Pose via
    /// `crSkeletonData` and keep this as a no-op.
    fn register_tpose_clip(&mut self, _clip_hash: crate::types::InternedId) {}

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

    /// Batched synchronous spatial probes (rays or swept spheres) for foot grounding, stairs,
    /// moving-platform frames, and contact surface resolution (main tick only).
    fn probe_world_batch(&self, requests: &[WorldProbeRequest]) -> Vec<Option<WorldProbeHit>> {
        let mut results = Vec::with_capacity(requests.len());
        for req in requests {
            let start = glam::Vec3::from_array(req.start);
            let end = glam::Vec3::from_array(req.end);
            if !start.is_finite() || !end.is_finite() {
                results.push(None);
                continue;
            }
            let delta = end - start;
            let len = delta.length();
            if !len.is_finite() || len <= 1e-6 {
                results.push(None);
                continue;
            }
            let dir = (delta / len).to_array();
            let hit = self
                .raycast_surface(req.start, dir, len, &req.ignore)
                .map(|s| WorldProbeHit {
                    position: s.position,
                    normal: s.normal,
                    distance: s.distance,
                    hit_entity: s.hit_entity,
                    entity_kind: if s.hit_entity.is_some() {
                        ProbeEntityKind::Unknown
                    } else {
                        ProbeEntityKind::StaticWorld
                    },
                    entity_transform: None,
                    material_hash: 0,
                });
            results.push(hit);
        }
        results
    }

    /// Fill one slot per request and accumulate query outcomes. A legacy
    /// provider cannot distinguish a miss from a failed or downgraded query.
    fn probe_world_batch_into(
        &self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
        counts: &mut crate::WorldProbeCounts,
    ) {
        let hits = self.probe_world_batch(requests);
        for (i, slot) in results.iter_mut().enumerate() {
            *slot = hits.get(i).copied().flatten();
        }
        counts.unknown += requests.len();
    }

    /// Returns `true` when an online / multiplayer network session is active.
    ///
    /// `false` only means "not seen". The safety gate must use [`GameBridge::probe_session`],
    /// which can also say "cannot tell".
    fn is_online_session_active(&mut self) -> bool {
        false
    }

    /// Three-valued session probe for the fail-closed safety gate.
    ///
    /// The default never claims single-player: a backend has to prove it by overriding this.
    fn probe_session(&mut self) -> crate::SessionProbe {
        if self.is_online_session_active() {
            crate::SessionProbe::Online
        } else {
            crate::SessionProbe::Unknown
        }
    }

    /// Side-effect-free admission check before the runtime relinquishes scene ownership.
    fn can_restore_game_state(&self) -> bool {
        true
    }

    /// Whether the backend still owns release commands awaiting actor verification.
    fn has_pending_scene_releases(&self) -> bool {
        false
    }

    /// How many calls this backend has refused because they came from off its script fiber
    /// (it then rejects the whole command batch). A backend without thread affinity returns 0.
    fn fiber_violations(&self) -> u64 {
        0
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

    /// Read the actual attached prop and both skeletal reference points in the
    /// post-command capture phase. Never reconstruct a pose from queued commands.
    fn observe_capture_pose(
        &self,
        _query: &crate::pose_capture::PoseQuery,
    ) -> Option<crate::pose_capture::ObservedPose> {
        None
    }

    /// Optional, post-command measurements for the strict tonic-care profile.
    fn observe_capture_rig(
        &self,
        _query: &crate::pose_capture::PoseQuery,
        _bindings: &mut crate::pose_capture::RigBindings,
    ) -> Option<crate::pose_capture::RigSample> {
        None
    }

    fn capture_fault_counters(&self) -> Option<crate::pose_capture::ProbeCounters> {
        None
    }

    /// Query one member of the independent fixed set in the same phase.
    fn observe_fixed_box(&self, _raw: u32) -> Option<crate::pose_capture::ObservedBox> {
        None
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

    /// Export full live rig calibration (`rig_calibration.json`) for Blender & cross-engine parity.
    fn export_rig_calibration(
        &mut self,
        _actor_raw: u32,
        _prop_models: &[String],
    ) -> Result<RigCalibration, String> {
        Err("rig calibration export is not supported on this bridge".into())
    }

    /// Populate engine-agnostic `WorldPerceptionSnapshot` for active scene actors.
    fn capture_world_perception(
        &mut self,
        _tick: TickId,
        _actors: &[crate::types::ActorSnapshot],
        _out: &mut WorldPerceptionSnapshot,
    ) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{WorldProbeMask, WorldProbeShape};

    struct FlatFloorBridge {
        floor_z: f32,
        hit_entity: Option<EntityHandle>,
    }

    impl GameBridge for FlatFloorBridge {
        fn capabilities(&self) -> BridgeCapabilities {
            BridgeCapabilities {
                supports_additive_bone_masks: false,
                supports_two_bone_ik: false,
                supports_continuous_euphoria: false,
                supports_scaleform_hud: false,
                live: CapabilitySet::EMPTY,
            }
        }

        fn capture_snapshot(&mut self, _tick: TickId, _out: &mut WorldSnapshot) {}

        fn execute_commands(&mut self, _tick: TickId, _cmds: &[StampedCommand]) -> u32 {
            0
        }

        fn anim_dict_status(&self, _dict: AnimDictHash) -> AnimDictStatus {
            AnimDictStatus::Unloaded
        }

        fn raycast_surface(
            &self,
            origin: [f32; 3],
            dir: [f32; 3],
            max_dist: f32,
            _ignore: &[EntityHandle],
        ) -> Option<SurfaceHit> {
            if dir[2] >= -1e-5 {
                return None;
            }
            let t = (self.floor_z - origin[2]) / dir[2];
            if t < 0.0 || t > max_dist {
                return None;
            }
            Some(SurfaceHit {
                position: [origin[0] + dir[0] * t, origin[1] + dir[1] * t, self.floor_z],
                normal: [0.0, 0.0, 1.0],
                distance: t,
                hit_entity: self.hit_entity,
            })
        }
    }

    #[test]
    fn default_probe_world_batch_delegates_to_raycast_surface_and_guards_invalid_requests() {
        let bridge = FlatFloorBridge {
            floor_z: 0.25,
            hit_entity: None,
        };
        let reqs = [
            WorldProbeRequest {
                start: [1.0, 2.0, 1.25],
                end: [1.0, 2.0, -0.25],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: Vec::new(),
            },
            // Zero-length probe must return None cleanly.
            WorldProbeRequest {
                start: [0.0, 0.0, 1.0],
                end: [0.0, 0.0, 1.0],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: Vec::new(),
            },
            // NaN probe must return None cleanly.
            WorldProbeRequest {
                start: [f32::NAN, 0.0, 1.0],
                end: [0.0, 0.0, -1.0],
                shape: WorldProbeShape::Ray,
                mask: WorldProbeMask::GROUND_DEFAULT,
                ignore: Vec::new(),
            },
        ];
        let hits = bridge.probe_world_batch(&reqs);
        assert_eq!(hits.len(), 3);
        let h0 = hits[0].expect("expected floor hit");
        assert!((h0.position[2] - 0.25).abs() < 1e-5);
        assert!((h0.distance - 1.0).abs() < 1e-5);
        assert_eq!(h0.entity_kind, ProbeEntityKind::StaticWorld);
        assert_eq!(h0.hit_entity, None);
        assert_eq!(h0.entity_transform, None);
        assert_eq!(h0.material_hash, 0);
        assert!(hits[1].is_none());
        assert!(hits[2].is_none());
    }
}
