use std::{
    collections::BTreeMap,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use backlot_bridge::{
    BridgeOp, Capability, CapabilitySet, EntityHandle, OpOutcome, OpReport, SceneInstanceId,
};

use crate::abi::{
    ActorQuerySnapshot, AppearanceSurfaceDesc, HookEvent, HookKind, HookResult, HookVerdict,
    MicroSolveContext, MutableHookEvent, PreIkAlignmentHint, SdkStatus,
};

/// Maximum number of actor handles permitted in a single `TriggerSceneMulti` request.
pub const MAX_TRIGGER_SCENE_ACTORS: usize = 32;

const MAX_PENDING_DIAGNOSTICS: usize = 128;

/// Structured diagnostic event emitted by [`HookDispatcher`] when a hook fails, panics, or trips
/// the circuit breaker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDiagnosticEvent {
    pub plugin_id: String,
    pub kind: HookKind,
    pub tick: u64,
    pub level: &'static str,
    pub message: String,
    pub circuit_breaker_tripped: bool,
}

/// Mutations requested by plugins during hook callbacks are staged here and drained
/// after the hook chain finishes, preventing re-entrancy hazards.
#[derive(Debug, Clone, PartialEq)]
pub enum DeferredPluginAction {
    AbortScene {
        scene_id: SceneInstanceId,
    },
    TriggerScene {
        scene_hash: u64,
        actor_handle: u64,
    },
    TriggerSceneMulti {
        scene_hash: u64,
        actor_handles: Vec<u64>,
        anchor_hash: u64,
    },
    SetSceneIntensity {
        scene_id: SceneInstanceId,
        intensity: f32,
    },
    SubmitSceneInput {
        scene_id: SceneInstanceId,
        role: String,
        action: String,
    },
    JumpToSceneNode {
        scene_id: SceneInstanceId,
        node_id: String,
        match_mode: u8,
    },
    SetScenePhaseWarp {
        scene: SceneInstanceId,
        profile: u8,
    },
    SetSpringBoneScale {
        scene: SceneInstanceId,
        scale: f32,
    },
    DirectTouchGrab {
        scene_id: SceneInstanceId,
        actor: u64,
        bone_name: String,
        target_world: [f32; 3],
        stiffness_scale: f32,
    },
    DirectTouchRelease {
        scene_id: SceneInstanceId,
        actor: u64,
        bone_name: String,
    },
    DirectTouchImpulse {
        scene_id: SceneInstanceId,
        actor: u64,
        bone_name: String,
        impulse_ns: [f32; 3],
    },
    UpsertXpbdTether {
        scene_id: SceneInstanceId,
        tether_id: u64,
        actor: u64,
        bone_name: String,
        anchor_world: [f32; 3],
        max_length_m: f32,
        compliance: f32,
        unilateral_slack: bool,
        visual_rope_slot: Option<u32>,
    },
    RemoveXpbdTether {
        scene_id: SceneInstanceId,
        tether_id: u64,
    },
    /// v0.12: companion body-framework directional surface metrics & dynamic socket overrides.
    UpsertAppearanceSurface {
        actor_handle: u64,
        desc: Box<AppearanceSurfaceDesc>,
    },
    /// v0.12: clear runtime companion body-framework surface override for `actor_handle`.
    ClearAppearanceSurface {
        actor_handle: u64,
    },
    SetGarmentState {
        actor: EntityHandle,
        slot: u8,
        state: u8,
    },
    SetCustomMeter {
        actor_handle: u64,
        key: String,
        value: f32,
        decay_per_sec: f32,
        min: f32,
        max: f32,
    },
    AddStatusTag {
        actor_handle: u64,
        tag: String,
        duration_sec: Option<f64>,
    },
    RemoveStatusTag {
        actor_handle: u64,
        tag: String,
    },
    EmitCustomEvent {
        sender_hash: u64,
        topic_hash: u64,
        actor_handle: u64,
        payload_hash: u64,
    },
    SetPluginData {
        plugin_id: String,
        key: String,
        value: String,
    },
    SetWearableProp {
        actor_handle: u64,
        wearable_bits: u32,
        equipped: bool,
        prop_hash: u64,
    },
    AcquireLease {
        actor_handle: u64,
        owner_hash: u64,
        scope: u8,
        priority: i32,
        ttl_sec: Option<f32>,
        emergency_mask: u32,
    },
    ReleaseOwnerLeases {
        owner_hash: u64,
    },
    ProposeConsequence {
        plugin_id_hash: u64,
        target_actor: u64,
        category_hash: u64,
        consequence_hash: u64,
        priority: i32,
        weight: f32,
        handoff_scene_hash: u64,
    },
    SetLethalInterception {
        actor_handle: u64,
        enabled: bool,
        floor_health_norm: f32,
    },
    SetBidirectionalPacify {
        actor_a: u64,
        actor_b: u64,
        pacified: bool,
        clear_combat: bool,
    },
    PromoteActorVip {
        actor_handle: u64,
        alias: Option<String>,
    },
    SetGameTimer {
        actor_handle: u64,
        key: String,
        delay_game_sec: f64,
        repeat_sec: Option<f64>,
    },
    RegisterHotkey {
        owner_id: u64,
        owner_name: String,
        action_id_hash: u64,
        label: String,
        vk_code: u32,
        modifiers: u32,
        allow_conflict: bool,
    },
    RemovePrompt {
        id_hash: u64,
    },
    SetPromptState {
        id_hash: u64,
        visible: bool,
        enabled: bool,
    },
    InjectGameEvent {
        event_hash: u32,
        source_actor: u64,
        target_actor: u64,
        pos_xyz: [f32; 3],
        radius_m: f32,
    },
    PlayClip {
        owner_id: u64,
        actor_handle: u64,
        clip_ref: String,
        looping: Option<bool>,
        rate: f32,
        blend_in_sec: f32,
        blend_out_sec: f32,
        bone_mask: u64,
        additive: Option<bool>,
        duration_sec: Option<f32>,
    },
    StopClip {
        actor_handle: u64,
        blend_out_sec: Option<f32>,
    },
    PlayAudio {
        owner_id: u64,
        request_id: u64,
        path_or_id: String,
        actor_handle: Option<u64>,
        bone_name: Option<String>,
        pos_xyz: Option<[f32; 3]>,
        volume: f32,
        pitch: f32,
        looping: bool,
        bus: String,
        lipsync: bool,
    },
    StopAudio {
        voice_id: u64,
    },
    SetRadioStation {
        station_id: Option<String>,
    },
    AskText {
        owner_id: u64,
        prompt_id: String,
        title: String,
        placeholder: String,
        initial_value: String,
        max_len: usize,
    },
    TriggerEuphoria {
        actor: u64,
        preset_hash: u64,
        duration_ms: u32,
        stiffness: f32,
    },
    ApplyActorImpulse {
        actor: u64,
        impulse_ns: [f32; 3],
        bone_name: Option<String>,
    },
    SetWantedLevel {
        level: u8,
    },
    EmitShockingEvent {
        event_type_hash: u64,
        world_pos: [f32; 3],
        radius_m: f32,
        source_actor: Option<u64>,
    },
    InstructPedReaction {
        actor: u64,
        reaction_hash: u64,
        target: Option<u64>,
    },
    AdjustWorldReputation {
        delta: i32,
    },
}

/// Shared read-only AddressLib + NativeCrossmap lookup table for v0.6+ plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddressLookupTable {
    pub image_base: u64,
    pub rvas: BTreeMap<u64, u64>,
    pub native_crossmap: BTreeMap<u64, u64>,
}

impl AddressLookupTable {
    pub fn resolve_va(&self, address_id: u64) -> Option<u64> {
        self.rvas
            .get(&address_id)
            .and_then(|&rva| self.image_base.checked_add(rva))
    }

    pub fn resolve_native(&self, canonical_hash: u64) -> Option<u64> {
        self.native_crossmap.get(&canonical_hash).copied()
    }
}

/// Per-plugin hook execution latency & error stats collected by [`HookDispatcher`].
#[derive(Debug, Clone, PartialEq)]
pub struct PluginProfileStats {
    pub plugin_id: String,
    pub plugin_id_hash: u64,
    pub call_count: u64,
    pub total_ns: u64,
    pub max_ns: u64,
    pub last_ns: u64,
    pub ema_ns: f64,
    pub error_count: u64,
    pub disabled_hooks: u32,
    pub last_error: Option<String>,
}

impl PluginProfileStats {
    pub fn avg_us(&self) -> f64 {
        if self.call_count == 0 {
            0.0
        } else {
            (self.total_ns as f64 / self.call_count as f64) / 1_000.0
        }
    }

    pub fn ema_us(&self) -> f64 {
        self.ema_ns / 1_000.0
    }

    pub fn max_us(&self) -> u64 {
        self.max_ns / 1_000
    }
}

/// Per-plugin, per-`HookKind` execution latency & error stats collected by [`HookDispatcher`].
/// Allows profiling high-frequency tiers (`OnTickSim`, `OnFrame`) separately from 1 Hz / event hooks.
#[derive(Debug, Clone, PartialEq)]
pub struct HookProfileStats {
    pub plugin_id: String,
    pub plugin_id_hash: u64,
    pub kind: HookKind,
    pub call_count: u64,
    pub total_ns: u64,
    pub max_ns: u64,
    pub last_ns: u64,
    pub ema_ns: f64,
    pub error_count: u64,
    pub disabled: bool,
    pub last_error: Option<String>,
}

impl HookProfileStats {
    pub fn avg_us(&self) -> f64 {
        if self.call_count == 0 {
            0.0
        } else {
            (self.total_ns as f64 / self.call_count as f64) / 1_000.0
        }
    }

    pub fn ema_us(&self) -> f64 {
        self.ema_ns / 1_000.0
    }

    pub fn max_us(&self) -> u64 {
        self.max_ns / 1_000
    }
}

/// Lightweight summary of a loaded scene exposed to plugins via `HookQueryState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneCatalogItem {
    pub full_id: String,
    pub scene_hash: u64,
    pub pack_id: String,
    pub display_name: String,
    pub tags: Vec<String>,
    pub role_count: usize,
    pub allowed_anchors: Vec<String>,
}

/// Provenance-annotated entity tag exposed to plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityTagEntry {
    pub tag: String,
    pub pack_id: String,
    pub rule_id: String,
}

/// Per-actor RAGE 9 wearable & BOLO recognition summary exposed to plugins.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ActorWearableSnapshot {
    pub wearables_bits: u32,
    pub outfit_hash: u64,
    pub bolo_match: f32,
}

/// Active police BOLO summary exposed to plugins.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PoliceBoloQuery {
    pub active: bool,
    pub described_wearables: u32,
    pub recognition_confidence: f32,
}

/// Flattened conditional animation layer trace entry exposed to plugins for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerTraceSummary {
    pub pack_id: String,
    pub layer_id: String,
    pub slot: String,
    pub priority: u8,
    pub matched: bool,
    pub selected: bool,
    pub reason: String,
}

/// First-class vehicle summary exposed to plugins via `HookQueryState`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleQuerySnapshot {
    pub handle: u64,
    pub model_hash: u64,
    pub class_hash: u64,
    pub seat_count: u8,
    pub occupant_count: usize,
    pub pos_xyz: [f32; 3],
    pub engine_running: bool,
    pub locked: bool,
}

/// Frame-level corridor contact telemetry exposed to plugins via `HookQueryState`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CorridorTelemetrySnapshot {
    pub depth_m: f32,
    pub normalized_depth: f32,
    pub radial_offset_m: [f32; 2],
    pub radial_strain: f32,
    pub axial_velocity_mps: f32,
    pub entry_contact: bool,
}

/// Read-only environment, weather, precipitation/wetness, time-of-day, lighting, interior,
/// and ground material snapshot exposed to hooks via `host.get_environment()` (VS4).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EnvironmentQuerySnapshot {
    pub weather_hash: u64,
    pub precipitation_norm: f32,
    pub wetness_norm: f32,
    pub time_of_day_sec: u32,
    pub ambient_light_norm: f32,
    pub interior_id: u32,
    pub ground_material_hash: u64,
}

/// Read-only world, actor, vehicle, custom-meter, scene catalog, wearables, tags, and config snapshot exposed to hooks during dispatch.
#[derive(Debug, Clone, Default)]
pub struct HookQueryState {
    pub world_tick: u64,
    pub game_clock_sec: f64,
    pub delta_sec: f32,
    pub player_handle: u64,
    pub lock_on_target: u64,
    pub wanted_level: u8,
    pub police_bolo: PoliceBoloQuery,
    pub actors: BTreeMap<u64, ActorQuerySnapshot>,
    pub vehicles: Vec<VehicleQuerySnapshot>,
    pub actor_wearables: BTreeMap<u64, ActorWearableSnapshot>,
    pub entity_tags: BTreeMap<u64, Vec<EntityTagEntry>>,
    pub layer_traces: BTreeMap<u64, Vec<LayerTraceSummary>>,
    pub core_meters: BTreeMap<u64, [f32; 3]>,
    pub custom_meters: BTreeMap<(u64, u64), f32>,
    pub scenes: Vec<SceneCatalogItem>,
    pub corridor_telemetry: BTreeMap<(SceneInstanceId, String), CorridorTelemetrySnapshot>,
    pub garment_states: BTreeMap<(EntityHandle, u8), u8>,
    pub active_direct_clips: BTreeMap<u64, String>,
    pub event_payload_hash: u64,
    pub plugin_data: BTreeMap<String, BTreeMap<String, String>>,
    pub config: BTreeMap<String, String>,
    pub menu_values: BTreeMap<u64, backlot_menu::MenuConfigValue>,
    pub text_prompt_results: BTreeMap<u64, String>,
    pub environment: EnvironmentQuerySnapshot,
    pub world_reputation: i32,
    /// What the live backend can do right now, published by the host before each dispatch.
    /// `None` means the host never published a capability set (an offline harness that does
    /// not model a backend): every capability then counts as supported, so a plugin under
    /// test runs its full path.
    pub live_capabilities: Option<CapabilitySet>,
}

impl HookQueryState {
    /// The state a plugin sees outside a hook (while it loads, in `plugin_init`). No hook is
    /// running, so nothing it asks for can be carried out and no capability is supported.
    pub fn outside_hooks() -> Self {
        Self {
            live_capabilities: Some(CapabilitySet::EMPTY),
            ..Self::default()
        }
    }

    /// Returns `true` if the live backend supports `cap` right now.
    /// See [`HookQueryState::live_capabilities`].
    pub fn supports(&self, cap: Capability) -> bool {
        self.live_capabilities
            .is_none_or(|caps| caps.contains(cap))
    }
}

/// The capability `play_clip` needs for `clip_ref`.
///
/// A reference without a `dict|clip` (or `dict:clip`) separator can only name a `.bclip`,
/// which is played by writing bones: [`Capability::SkeletonPose`]. A reference with a
/// separator may be a native animation or a pack-qualified `.bclip`; which one is only
/// known once the host resolves it, so it needs [`Capability::GameCommands`], the least
/// either kind requires.
pub fn clip_ref_capability(clip_ref: &str) -> Capability {
    if clip_ref.contains('|') || clip_ref.contains(':') {
        Capability::GameCommands
    } else {
        Capability::SkeletonPose
    }
}

/// Host staging buffer passed to hooks during dispatch.
#[derive(Debug, Default)]
pub struct HookDispatchContext {
    deferred: Vec<DeferredPluginAction>,
    valid_scenes: Vec<SceneInstanceId>,
    pub query: Arc<HookQueryState>,
    last_callback_error: Option<String>,
    /// Ops a host function refused at call time because the backend cannot do them.
    refused: OpReport,
}

impl HookDispatchContext {
    pub fn new(valid_scenes: Vec<SceneInstanceId>) -> Self {
        Self {
            deferred: Vec::new(),
            valid_scenes,
            query: Arc::new(HookQueryState::default()),
            last_callback_error: None,
            refused: OpReport::EMPTY,
        }
    }

    pub fn with_query_state(valid_scenes: Vec<SceneInstanceId>, query: HookQueryState) -> Self {
        Self::with_shared_query_state(valid_scenes, Arc::new(query))
    }

    pub fn with_shared_query_state(
        valid_scenes: Vec<SceneInstanceId>,
        query: Arc<HookQueryState>,
    ) -> Self {
        Self {
            deferred: Vec::new(),
            valid_scenes,
            query,
            last_callback_error: None,
            refused: OpReport::EMPTY,
        }
    }

    /// Records that a host function refused `op` at call time: the caller was told
    /// (`SdkStatus::Unsupported`, or `false` from Lua) and nothing was staged. The host
    /// drains these with [`HookDispatchContext::take_refused_ops`] to log each op once.
    pub fn note_refused_op(&mut self, op: BridgeOp) {
        self.refused.record(op, OpOutcome::Unsupported);
    }

    /// Adds a whole report of refused ops (see [`HookDispatchContext::note_refused_op`]).
    pub fn note_refused_ops(&mut self, report: OpReport) {
        self.refused.merge(report);
    }

    /// Takes the ops refused at call time since the last call.
    pub fn take_refused_ops(&mut self) -> OpReport {
        self.refused.take()
    }

    /// Record a rich error/traceback detail for the currently executing hook callback.
    pub fn set_last_callback_error(&mut self, msg: impl Into<String>) {
        self.last_callback_error = Some(msg.into());
    }

    /// Take and clear any rich error/traceback detail recorded by the last callback.
    pub fn take_last_callback_error(&mut self) -> Option<String> {
        self.last_callback_error.take()
    }

    pub fn queue_abort_scene(&mut self, scene_id: SceneInstanceId) -> SdkStatus {
        if !self.valid_scenes.contains(&scene_id) {
            return SdkStatus::InvalidHandle;
        }
        self.deferred
            .push(DeferredPluginAction::AbortScene { scene_id });
        SdkStatus::Ok
    }

    pub fn queue_trigger_scene(&mut self, scene_hash: u64, actor_handle: u64) -> SdkStatus {
        if scene_hash == 0 || actor_handle == 0 {
            return SdkStatus::InvalidHandle;
        }
        self.deferred.push(DeferredPluginAction::TriggerScene {
            scene_hash,
            actor_handle,
        });
        SdkStatus::Ok
    }

    pub fn queue_trigger_scene_multi(
        &mut self,
        scene_hash: u64,
        actor_handles: Vec<u64>,
        anchor_hash: u64,
    ) -> SdkStatus {
        if scene_hash == 0 || actor_handles.is_empty() || actor_handles.contains(&0) {
            return SdkStatus::InvalidHandle;
        }
        if actor_handles.len() > MAX_TRIGGER_SCENE_ACTORS {
            return SdkStatus::BudgetExceeded;
        }
        self.deferred.push(DeferredPluginAction::TriggerSceneMulti {
            scene_hash,
            actor_handles,
            anchor_hash,
        });
        SdkStatus::Ok
    }

    pub fn queue_deferred_action(&mut self, action: DeferredPluginAction) -> SdkStatus {
        match &action {
            DeferredPluginAction::AbortScene { scene_id } => {
                return self.queue_abort_scene(*scene_id);
            }
            DeferredPluginAction::TriggerScene {
                scene_hash,
                actor_handle,
            } => {
                return self.queue_trigger_scene(*scene_hash, *actor_handle);
            }
            DeferredPluginAction::TriggerSceneMulti {
                scene_hash,
                actor_handles,
                anchor_hash,
            } => {
                return self.queue_trigger_scene_multi(
                    *scene_hash,
                    actor_handles.clone(),
                    *anchor_hash,
                );
            }
            DeferredPluginAction::SetSceneIntensity {
                scene_id,
                intensity,
            } => {
                if !self.valid_scenes.contains(scene_id) || !intensity.is_finite() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SubmitSceneInput {
                scene_id, action, ..
            } => {
                if !self.valid_scenes.contains(scene_id) || action.is_empty() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::JumpToSceneNode {
                scene_id,
                node_id,
                match_mode,
            } => {
                if !self.valid_scenes.contains(scene_id) || node_id.is_empty() || *match_mode > 2 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetScenePhaseWarp { scene, profile } => {
                if !self.valid_scenes.contains(scene) || *profile > 3 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetSpringBoneScale { scene, scale } => {
                if !self.valid_scenes.contains(scene) || !scale.is_finite() || *scale < 0.0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::DirectTouchGrab {
                scene_id,
                actor,
                bone_name,
                target_world,
                stiffness_scale,
            } => {
                if !self.valid_scenes.contains(scene_id)
                    || *actor == 0
                    || bone_name.is_empty()
                    || !target_world.iter().all(|v| v.is_finite())
                    || !stiffness_scale.is_finite()
                    || *stiffness_scale <= 0.0
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::DirectTouchRelease {
                scene_id,
                actor,
                bone_name,
            } => {
                if !self.valid_scenes.contains(scene_id) || *actor == 0 || bone_name.is_empty() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::DirectTouchImpulse {
                scene_id,
                actor,
                bone_name,
                impulse_ns,
            } => {
                if !self.valid_scenes.contains(scene_id)
                    || *actor == 0
                    || bone_name.is_empty()
                    || !impulse_ns.iter().all(|v| v.is_finite())
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::UpsertXpbdTether {
                scene_id,
                actor,
                bone_name,
                anchor_world,
                max_length_m,
                compliance,
                ..
            } => {
                if !self.valid_scenes.contains(scene_id)
                    || *actor == 0
                    || bone_name.is_empty()
                    || !anchor_world.iter().all(|v| v.is_finite())
                    || !max_length_m.is_finite()
                    || *max_length_m < 0.0
                    || !compliance.is_finite()
                    || *compliance < 0.0
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::RemoveXpbdTether { scene_id, .. } => {
                if !self.valid_scenes.contains(scene_id) {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::UpsertAppearanceSurface { actor_handle, .. }
            | DeferredPluginAction::ClearAppearanceSurface { actor_handle } => {
                if *actor_handle == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetGarmentState { actor, slot, state } => {
                if !actor.is_valid() || *slot > 10 || *state > 3 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetCustomMeter {
                actor_handle,
                key,
                value,
                decay_per_sec,
                min,
                max,
            } => {
                if *actor_handle == 0
                    || key.is_empty()
                    || !value.is_finite()
                    || !decay_per_sec.is_finite()
                    || !min.is_finite()
                    || !max.is_finite()
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::AddStatusTag {
                actor_handle,
                tag,
                duration_sec,
            } => {
                if *actor_handle == 0
                    || tag.is_empty()
                    || duration_sec.is_some_and(|d| !d.is_finite() || d <= 0.0)
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::RemoveStatusTag { actor_handle, tag } => {
                if *actor_handle == 0 || tag.is_empty() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::EmitCustomEvent { topic_hash, .. } => {
                if *topic_hash == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetPluginData { plugin_id, key, .. } => {
                if plugin_id.is_empty() || key.is_empty() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetWearableProp {
                actor_handle,
                wearable_bits,
                ..
            } => {
                if *actor_handle == 0 || *wearable_bits == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::AcquireLease {
                actor_handle,
                owner_hash,
                ttl_sec,
                ..
            } => {
                if *actor_handle == 0
                    || *owner_hash == 0
                    || ttl_sec.is_some_and(|t| !t.is_finite() || t <= 0.0)
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::ReleaseOwnerLeases { owner_hash } => {
                if *owner_hash == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::ProposeConsequence {
                target_actor,
                consequence_hash,
                weight,
                ..
            } => {
                if *target_actor == 0
                    || *consequence_hash == 0
                    || !weight.is_finite()
                    || *weight <= 0.0
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetLethalInterception {
                actor_handle,
                floor_health_norm,
                ..
            } => {
                if *actor_handle == 0 || !floor_health_norm.is_finite() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetBidirectionalPacify {
                actor_a, actor_b, ..
            } => {
                if *actor_a == 0 || *actor_b == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::PromoteActorVip { actor_handle, .. } => {
                if *actor_handle == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetGameTimer {
                actor_handle,
                key,
                delay_game_sec,
                repeat_sec,
            } => {
                if *actor_handle == 0
                    || key.is_empty()
                    || !delay_game_sec.is_finite()
                    || *delay_game_sec <= 0.0
                    || repeat_sec.is_some_and(|r| !r.is_finite() || r <= 0.0)
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::RegisterHotkey {
                action_id_hash,
                label,
                ..
            } => {
                if *action_id_hash == 0 || label.is_empty() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::RemovePrompt { id_hash }
            | DeferredPluginAction::SetPromptState { id_hash, .. } => {
                if *id_hash == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::InjectGameEvent {
                event_hash,
                pos_xyz,
                radius_m,
                ..
            } => {
                if *event_hash == 0
                    || !radius_m.is_finite()
                    || *radius_m < 0.0
                    || !pos_xyz.iter().all(|v| v.is_finite())
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::PlayClip {
                actor_handle,
                clip_ref,
                rate,
                blend_in_sec,
                blend_out_sec,
                duration_sec,
                ..
            } => {
                if *actor_handle == 0
                    || clip_ref.trim().is_empty()
                    || !rate.is_finite()
                    || *rate <= 0.0
                    || !blend_in_sec.is_finite()
                    || *blend_in_sec < 0.0
                    || !blend_out_sec.is_finite()
                    || *blend_out_sec < 0.0
                    || duration_sec.is_some_and(|d| !d.is_finite() || d <= 0.0)
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::StopClip {
                actor_handle,
                blend_out_sec,
            } => {
                if *actor_handle == 0
                    || blend_out_sec.is_some_and(|b| !b.is_finite() || b < 0.0)
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::PlayAudio {
                request_id,
                path_or_id,
                volume,
                pitch,
                pos_xyz,
                ..
            } => {
                if *request_id == 0
                    || path_or_id.trim().is_empty()
                    || !volume.is_finite()
                    || *volume < 0.0
                    || !pitch.is_finite()
                    || *pitch <= 0.0
                    || pos_xyz.is_some_and(|p| !p.iter().all(|v| v.is_finite()))
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::StopAudio { voice_id } => {
                if *voice_id == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetRadioStation { .. } => {}
            DeferredPluginAction::AskText {
                prompt_id,
                title,
                max_len,
                ..
            } => {
                if prompt_id.trim().is_empty() || title.trim().is_empty() || *max_len == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::TriggerEuphoria {
                actor,
                preset_hash,
                duration_ms,
                stiffness,
            } => {
                if *actor == 0
                    || *preset_hash == 0
                    || *duration_ms == 0
                    || *duration_ms > 30_000
                    || !stiffness.is_finite()
                    || *stiffness < 0.0
                    || *stiffness > 1.0
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::ApplyActorImpulse {
                actor, impulse_ns, ..
            } => {
                if *actor == 0 || !impulse_ns.iter().all(|v| v.is_finite()) {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetWantedLevel { level } => {
                if *level > 6 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::EmitShockingEvent {
                event_type_hash,
                world_pos,
                radius_m,
                ..
            } => {
                if *event_type_hash == 0
                    || !world_pos.iter().all(|v| v.is_finite())
                    || !radius_m.is_finite()
                    || *radius_m <= 0.0
                    || *radius_m > 250.0
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::InstructPedReaction {
                actor,
                reaction_hash,
                ..
            } => {
                if *actor == 0 || *reaction_hash == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::AdjustWorldReputation { delta } => {
                if *delta == 0 || delta.abs() > 1000 {
                    return SdkStatus::InvalidHandle;
                }
            }
        }
        self.deferred.push(action);
        SdkStatus::Ok
    }

    pub fn query_actor(&self, actor_handle: u64) -> Option<ActorQuerySnapshot> {
        self.query.actors.get(&actor_handle).copied()
    }

    pub fn get_custom_meter(&self, actor_handle: u64, meter_key_hash: u64) -> Option<f32> {
        self.query
            .custom_meters
            .get(&(actor_handle, meter_key_hash))
            .copied()
    }

    pub fn get_config(&self, key: &str) -> Option<&str> {
        self.query.config.get(key).map(String::as_str)
    }

    pub fn drain_actions(&mut self) -> Vec<DeferredPluginAction> {
        std::mem::take(&mut self.deferred)
    }
}

pub type HookCallback =
    Box<dyn FnMut(&HookEvent, &mut HookDispatchContext) -> Result<HookResult, SdkStatus> + Send>;

pub type MutableHookCallback = Box<
    dyn FnMut(&mut MutableHookEvent, &mut HookDispatchContext) -> Result<HookVerdict, SdkStatus>
        + Send,
>;

struct RegisteredHook {
    plugin_id: String,
    plugin_id_hash: u64,
    priority: i32,
    consecutive_errors: u32,
    disabled: bool,
    callback: HookCallback,
}

impl std::fmt::Debug for RegisteredHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisteredHook")
            .field("plugin_id", &self.plugin_id)
            .field("priority", &self.priority)
            .field("consecutive_errors", &self.consecutive_errors)
            .field("disabled", &self.disabled)
            .finish()
    }
}

struct RegisteredMutableHook {
    plugin_id: String,
    plugin_id_hash: u64,
    priority: i32,
    consecutive_errors: u32,
    disabled: bool,
    callback: MutableHookCallback,
}

impl std::fmt::Debug for RegisteredMutableHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisteredMutableHook")
            .field("plugin_id", &self.plugin_id)
            .field("priority", &self.priority)
            .field("consecutive_errors", &self.consecutive_errors)
            .field("disabled", &self.disabled)
            .finish()
    }
}

/// Dedicated zero-allocation, lock-free hot-path entry for C-ABI v0.12 companion micro-solve
/// hooks (`on_scene_intent`, `on_pre_ik`, `on_post_ik`), pre-sorted by priority descending.
pub type MicroSceneIntentCallback = Box<dyn Fn(&MicroSolveContext) + Send + Sync>;
pub type MicroPreIkCallback = Box<dyn Fn(&MicroSolveContext, &mut PreIkAlignmentHint) + Send + Sync>;
pub type MicroPostIkCallback = Box<dyn Fn(&MicroSolveContext) + Send + Sync>;

struct RegisteredMicroSolveHook {
    plugin_id: String,
    plugin_id_hash: u64,
    priority: i32,
    tripped: AtomicBool,
    on_scene_intent: Option<MicroSceneIntentCallback>,
    on_pre_ik: Option<MicroPreIkCallback>,
    on_post_ik: Option<MicroPostIkCallback>,
}

impl std::fmt::Debug for RegisteredMicroSolveHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisteredMicroSolveHook")
            .field("plugin_id", &self.plugin_id)
            .field("priority", &self.priority)
            .field("tripped", &self.tripped.load(Ordering::Relaxed))
            .finish()
    }
}

/// Priority-ordered hook dispatcher with deterministic tie-breaking, panic isolation,
/// re-entrancy protection, and automatic per-plugin circuit breaking.
#[derive(Debug)]
pub struct HookDispatcher {
    chains: BTreeMap<HookKind, Vec<RegisteredHook>>,
    mutable_chains: BTreeMap<HookKind, Vec<RegisteredMutableHook>>,
    micro_solve_hooks: Vec<RegisteredMicroSolveHook>,
    profiler: BTreeMap<u64, PluginProfileStats>,
    hook_profiler: BTreeMap<(u64, HookKind), HookProfileStats>,
    pending_diagnostics: Vec<HookDiagnosticEvent>,
    max_consecutive_errors: u32,
    in_dispatch: bool,
}

impl Default for HookDispatcher {
    fn default() -> Self {
        Self::new(3)
    }
}

impl HookDispatcher {
    pub fn new(max_consecutive_errors: u32) -> Self {
        Self {
            chains: BTreeMap::new(),
            mutable_chains: BTreeMap::new(),
            micro_solve_hooks: Vec::new(),
            profiler: BTreeMap::new(),
            hook_profiler: BTreeMap::new(),
            pending_diagnostics: Vec::new(),
            max_consecutive_errors: max_consecutive_errors.max(1),
            in_dispatch: false,
        }
    }

    /// Returns `true` when at least one non-tripped C-ABI v0.12 micro-solve hook is registered.
    #[inline]
    pub fn has_micro_solve_hooks(&self) -> bool {
        self.micro_solve_hooks
            .iter()
            .any(|h| !h.tripped.load(Ordering::Relaxed))
    }

    /// Register a priority-ordered zero-allocation C-ABI v0.12 micro-solve hook bundle.
    pub fn register_micro_solve_hooks(
        &mut self,
        plugin_id: impl Into<String>,
        plugin_id_hash: u64,
        priority: i32,
        on_scene_intent: Option<MicroSceneIntentCallback>,
        on_pre_ik: Option<MicroPreIkCallback>,
        on_post_ik: Option<MicroPostIkCallback>,
    ) {
        let plugin_id = plugin_id.into();
        backlot_bridge::register_veh_plugin_name(plugin_id_hash, &plugin_id);
        self.micro_solve_hooks.push(RegisteredMicroSolveHook {
            plugin_id,
            plugin_id_hash,
            priority,
            tripped: AtomicBool::new(false),
            on_scene_intent,
            on_pre_ik,
            on_post_ik,
        });
        self.micro_solve_hooks.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.plugin_id_hash.cmp(&b.plugin_id_hash))
        });
    }

    /// Hot-path zero-allocation dispatch for `on_scene_intent` across pre-sorted plugins.
    pub fn dispatch_micro_scene_intent(&self, ctx: &MicroSolveContext) {
        for hook in &self.micro_solve_hooks {
            if hook.tripped.load(Ordering::Relaxed) {
                continue;
            }
            if let Some(cb) = &hook.on_scene_intent {
                let _veh = backlot_bridge::enter_plugin_veh_scope(hook.plugin_id_hash);
                if catch_unwind(AssertUnwindSafe(|| cb(ctx))).is_err() {
                    hook.tripped.store(true, Ordering::Release);
                }
            }
        }
    }

    /// Hot-path zero-allocation dispatch for `on_pre_ik`, returning the highest-priority
    /// plugin's populated [`PreIkAlignmentHint`].
    pub fn dispatch_micro_pre_ik(&self, ctx: &MicroSolveContext) -> PreIkAlignmentHint {
        let mut out = PreIkAlignmentHint {
            struct_size: std::mem::size_of::<PreIkAlignmentHint>() as u32,
            ..PreIkAlignmentHint::default()
        };
        for hook in &self.micro_solve_hooks {
            if hook.tripped.load(Ordering::Relaxed) {
                continue;
            }
            if let Some(cb) = &hook.on_pre_ik {
                let _veh = backlot_bridge::enter_plugin_veh_scope(hook.plugin_id_hash);
                if catch_unwind(AssertUnwindSafe(|| cb(ctx, &mut out))).is_err() {
                    hook.tripped.store(true, Ordering::Release);
                }
            }
        }
        out
    }

    /// Hot-path zero-allocation dispatch for `on_post_ik` on the script fiber after Step D.
    pub fn dispatch_micro_post_ik(&self, ctx: &MicroSolveContext) {
        for hook in &self.micro_solve_hooks {
            if hook.tripped.load(Ordering::Relaxed) {
                continue;
            }
            if let Some(cb) = &hook.on_post_ik {
                let _veh = backlot_bridge::enter_plugin_veh_scope(hook.plugin_id_hash);
                if catch_unwind(AssertUnwindSafe(|| cb(ctx))).is_err() {
                    hook.tripped.store(true, Ordering::Release);
                }
            }
        }
    }

    /// Drain pending hook failure, panic, and circuit-breaker diagnostics for host logging.
    pub fn drain_diagnostics(&mut self) -> Vec<HookDiagnosticEvent> {
        std::mem::take(&mut self.pending_diagnostics)
    }

    /// Returns `true` if at least one non-disabled listener is registered for `kind`.
    /// Used by `RuntimeHost` for zero-cost idle skipping on high-frequency ticks (`OnTickSim`, `OnFrame`).
    pub fn has_active_listeners(&self, kind: HookKind) -> bool {
        self.chains
            .get(&kind)
            .is_some_and(|chain| chain.iter().any(|h| !h.disabled))
    }

    /// Returns `true` if at least one non-disabled mutable hook listener is registered for `kind`.
    pub fn has_active_mutable_listeners(&self, kind: HookKind) -> bool {
        self.mutable_chains
            .get(&kind)
            .is_some_and(|chain| chain.iter().any(|h| !h.disabled))
    }

    pub fn register(
        &mut self,
        kind: HookKind,
        plugin_id: impl Into<String>,
        plugin_id_hash: u64,
        priority: i32,
        callback: HookCallback,
    ) {
        let plugin_id = plugin_id.into();
        backlot_bridge::register_veh_plugin_name(plugin_id_hash, &plugin_id);
        let chain = self.chains.entry(kind).or_default();
        chain.push(RegisteredHook {
            plugin_id,
            plugin_id_hash,
            priority,
            consecutive_errors: 0,
            disabled: false,
            callback,
        });
        // Higher priority runs first; deterministic tie-breaker by ascending plugin_id_hash.
        chain.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.plugin_id_hash.cmp(&b.plugin_id_hash))
        });
    }

    /// Register a priority-ordered pre-resolution mutable hook callback (ABI v0.9+).
    pub fn register_mutable(
        &mut self,
        kind: HookKind,
        plugin_id: impl Into<String>,
        plugin_id_hash: u64,
        priority: i32,
        callback: MutableHookCallback,
    ) {
        let plugin_id = plugin_id.into();
        backlot_bridge::register_veh_plugin_name(plugin_id_hash, &plugin_id);
        let chain = self.mutable_chains.entry(kind).or_default();
        chain.push(RegisteredMutableHook {
            plugin_id,
            plugin_id_hash,
            priority,
            consecutive_errors: 0,
            disabled: false,
            callback,
        });
        chain.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.plugin_id_hash.cmp(&b.plugin_id_hash))
        });
    }

    /// Remove all hooks registered by `plugin_id_hash` across every hook chain.
    pub fn unregister_plugin(&mut self, plugin_id_hash: u64) {
        for chain in self.chains.values_mut() {
            chain.retain(|h| h.plugin_id_hash != plugin_id_hash);
        }
        for chain in self.mutable_chains.values_mut() {
            chain.retain(|h| h.plugin_id_hash != plugin_id_hash);
        }
        self.profiler.remove(&plugin_id_hash);
        self.hook_profiler
            .retain(|(id_hash, _), _| *id_hash != plugin_id_hash);
    }

    pub fn profiler_snapshot(&self) -> Vec<PluginProfileStats> {
        let mut out: Vec<PluginProfileStats> = self.profiler.values().cloned().collect();
        out.sort_by(|a, b| {
            b.ema_ns
                .total_cmp(&a.ema_ns)
                .then_with(|| a.plugin_id_hash.cmp(&b.plugin_id_hash))
        });
        out
    }

    pub fn hook_profiler_snapshot(&self) -> Vec<HookProfileStats> {
        let mut out: Vec<HookProfileStats> = self.hook_profiler.values().cloned().collect();
        out.sort_by(|a, b| {
            b.ema_ns
                .total_cmp(&a.ema_ns)
                .then_with(|| a.plugin_id_hash.cmp(&b.plugin_id_hash))
                .then_with(|| a.kind.cmp(&b.kind))
        });
        out
    }

    pub fn hook_profiler_snapshot_for_kind(&self, kind: HookKind) -> Vec<HookProfileStats> {
        let mut out: Vec<HookProfileStats> = self
            .hook_profiler
            .values()
            .filter(|s| s.kind == kind)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.ema_ns
                .total_cmp(&a.ema_ns)
                .then_with(|| a.plugin_id_hash.cmp(&b.plugin_id_hash))
        });
        out
    }

    pub fn reset_profiler(&mut self) {
        self.profiler.clear();
        self.hook_profiler.clear();
    }

    pub fn is_plugin_disabled(&self, kind: HookKind, plugin_id: &str) -> bool {
        self.chains
            .get(&kind)
            .and_then(|c| c.iter().find(|h| h.plugin_id == plugin_id))
            .is_some_and(|h| h.disabled)
            || self
                .mutable_chains
                .get(&kind)
                .and_then(|c| c.iter().find(|h| h.plugin_id == plugin_id))
                .is_some_and(|h| h.disabled)
    }

    fn record_profile_timing(
        profiler: &mut BTreeMap<u64, PluginProfileStats>,
        hook_profiler: &mut BTreeMap<(u64, HookKind), HookProfileStats>,
        plugin_id: &str,
        plugin_id_hash: u64,
        kind: HookKind,
        elapsed_ns: u64,
        error_detail: Option<(bool, &str)>,
    ) {
        let entry = profiler
            .entry(plugin_id_hash)
            .or_insert_with(|| PluginProfileStats {
                plugin_id: plugin_id.to_string(),
                plugin_id_hash,
                call_count: 0,
                total_ns: 0,
                max_ns: 0,
                last_ns: 0,
                ema_ns: elapsed_ns as f64,
                error_count: 0,
                disabled_hooks: 0,
                last_error: None,
            });
        entry.call_count += 1;
        entry.total_ns = entry.total_ns.saturating_add(elapsed_ns);
        entry.max_ns = entry.max_ns.max(elapsed_ns);
        entry.last_ns = elapsed_ns;
        entry.ema_ns = if entry.call_count == 1 {
            elapsed_ns as f64
        } else {
            0.8 * entry.ema_ns + 0.2 * (elapsed_ns as f64)
        };

        let hook_entry = hook_profiler
            .entry((plugin_id_hash, kind))
            .or_insert_with(|| HookProfileStats {
                plugin_id: plugin_id.to_string(),
                plugin_id_hash,
                kind,
                call_count: 0,
                total_ns: 0,
                max_ns: 0,
                last_ns: 0,
                ema_ns: elapsed_ns as f64,
                error_count: 0,
                disabled: false,
                last_error: None,
            });
        hook_entry.call_count += 1;
        hook_entry.total_ns = hook_entry.total_ns.saturating_add(elapsed_ns);
        hook_entry.max_ns = hook_entry.max_ns.max(elapsed_ns);
        hook_entry.last_ns = elapsed_ns;
        hook_entry.ema_ns = if hook_entry.call_count == 1 {
            elapsed_ns as f64
        } else {
            0.8 * hook_entry.ema_ns + 0.2 * (elapsed_ns as f64)
        };

        if let Some((tripped, msg)) = error_detail {
            entry.error_count += 1;
            entry.last_error = Some(msg.to_string());
            hook_entry.error_count += 1;
            hook_entry.last_error = Some(msg.to_string());
            if tripped {
                entry.disabled_hooks += 1;
                hook_entry.disabled = true;
            }
        }
    }

    fn format_failure_message(
        kind: HookKind,
        status: Option<SdkStatus>,
        panic_payload: Option<&(dyn std::any::Any + Send)>,
        ctx: &mut HookDispatchContext,
    ) -> String {
        if let Some(payload) = panic_payload {
            let panic_msg = if let Some(s) = payload.downcast_ref::<&str>() {
                *s
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.as_str()
            } else {
                "unknown panic payload"
            };
            let _ = ctx.take_last_callback_error();
            return format!("panic in hook {kind:?}: {panic_msg}");
        }
        ctx.take_last_callback_error().unwrap_or_else(|| match status {
            Some(st) => format!("hook {kind:?} returned {st:?}"),
            None => format!("hook {kind:?} failed"),
        })
    }

    fn push_diagnostic_event(&mut self, event: HookDiagnosticEvent) {
        if self.pending_diagnostics.len() < MAX_PENDING_DIAGNOSTICS {
            self.pending_diagnostics.push(event);
        }
    }

    /// Dispatch `event` through the priority chain, stopping immediately on `HookResult::Handled`.
    /// Catches panics and trips the circuit breaker after `max_consecutive_errors`.
    pub fn dispatch(
        &mut self,
        event: &HookEvent,
        ctx: &mut HookDispatchContext,
    ) -> Result<HookResult, SdkStatus> {
        self.dispatch_preferred_owner(event, ctx, None)
    }

    /// Dispatch `event`, prioritizing hooks owned by `preferred_owner_hash` before falling back
    /// to other plugins (preventing higher-priority unrelated mods from hijacking prompt clicks).
    pub fn dispatch_preferred_owner(
        &mut self,
        event: &HookEvent,
        ctx: &mut HookDispatchContext,
        preferred_owner_hash: Option<u64>,
    ) -> Result<HookResult, SdkStatus> {
        if self.in_dispatch {
            return Err(SdkStatus::ReentrancyDenied);
        }
        let Some(kind) = event.hook_kind() else {
            return Err(SdkStatus::InvalidHandle);
        };
        let mut _dispatch_guard = InDispatchGuard::enter(&mut self.in_dispatch);

        let mut final_result = HookResult::PassThrough;
        let mut new_diags = Vec::new();
        let owner_filter = preferred_owner_hash.filter(|&h| h != 0);
        if let Some(chain) = self.chains.get_mut(&kind) {
            let mut order: Vec<usize> = Vec::with_capacity(chain.len());
            if let Some(owner) = owner_filter {
                for (idx, hook) in chain.iter().enumerate() {
                    if hook.plugin_id_hash == owner {
                        order.push(idx);
                    }
                }
                for (idx, hook) in chain.iter().enumerate() {
                    if hook.plugin_id_hash != owner {
                        order.push(idx);
                    }
                }
            } else {
                order.extend(0..chain.len());
            }

            for idx in order {
                let hook = &mut chain[idx];
                if hook.disabled {
                    continue;
                }
                let _ = ctx.take_last_callback_error();
                let start = std::time::Instant::now();
                let call_res = {
                    let _veh_guard = backlot_bridge::enter_plugin_veh_scope(hook.plugin_id_hash);
                    catch_unwind(AssertUnwindSafe(|| (hook.callback)(event, ctx)))
                };
                let elapsed_ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;

                let mut failure_msg: Option<(bool, String)> = None;
                let mut handled = false;
                match call_res {
                    Ok(Ok(HookResult::Handled)) => {
                        hook.consecutive_errors = 0;
                        handled = true;
                    }
                    Ok(Ok(HookResult::PassThrough)) => {
                        hook.consecutive_errors = 0;
                    }
                    Ok(Err(status)) => {
                        hook.consecutive_errors += 1;
                        let tri = hook.consecutive_errors >= self.max_consecutive_errors;
                        if tri {
                            hook.disabled = true;
                        }
                        let msg = Self::format_failure_message(kind, Some(status), None, ctx);
                        failure_msg = Some((tri, msg));
                    }
                    Err(payload) => {
                        hook.consecutive_errors += 1;
                        let tri = hook.consecutive_errors >= self.max_consecutive_errors;
                        if tri {
                            hook.disabled = true;
                        }
                        let msg =
                            Self::format_failure_message(kind, None, Some(payload.as_ref()), ctx);
                        failure_msg = Some((tri, msg));
                    }
                }
                let error_detail = failure_msg.as_ref().map(|(tri, msg)| (*tri, msg.as_str()));
                Self::record_profile_timing(
                    &mut self.profiler,
                    &mut self.hook_profiler,
                    &hook.plugin_id,
                    hook.plugin_id_hash,
                    kind,
                    elapsed_ns,
                    error_detail,
                );
                if let Some((tri, msg)) = failure_msg {
                    new_diags.push(HookDiagnosticEvent {
                        plugin_id: hook.plugin_id.clone(),
                        kind,
                        tick: event.tick,
                        level: if tri { "ERROR" } else { "WARN" },
                        message: if tri {
                            format!("{msg} [circuit breaker tripped — hook disabled]")
                        } else {
                            msg
                        },
                        circuit_breaker_tripped: tri,
                    });
                }
                if handled {
                    final_result = HookResult::Handled;
                    break;
                }
            }
        }
        drop(_dispatch_guard);
        for d in new_diags {
            self.push_diagnostic_event(d);
        }

        Ok(final_result)
    }

    /// Dispatch a mutable pre-resolution event across the priority chain.
    ///
    /// Plugins may modify fields and return `Modify`, stop propagation with `Cancel`,
    /// or `Allow`. Errors or panics roll `event` back to its pre-callback state and trip
    /// the per-plugin circuit breaker after `max_consecutive_errors`.
    pub fn dispatch_mutable(
        &mut self,
        event: &mut MutableHookEvent,
        ctx: &mut HookDispatchContext,
    ) -> Result<HookVerdict, SdkStatus> {
        if self.in_dispatch {
            return Err(SdkStatus::ReentrancyDenied);
        }
        let Some(kind) = event.hook_kind() else {
            return Err(SdkStatus::InvalidHandle);
        };
        let _dispatch_guard = InDispatchGuard::enter(&mut self.in_dispatch);

        let mut final_verdict = HookVerdict::Allow;
        let mut new_diags = Vec::new();
        if let Some(chain) = self.mutable_chains.get_mut(&kind) {
            for hook in chain.iter_mut() {
                if hook.disabled {
                    continue;
                }
                let _ = ctx.take_last_callback_error();
                let prev_event = *event;
                let start = std::time::Instant::now();
                let call_res = {
                    let _veh_guard = backlot_bridge::enter_plugin_veh_scope(hook.plugin_id_hash);
                    catch_unwind(AssertUnwindSafe(|| (hook.callback)(event, ctx)))
                };
                let elapsed_ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;

                let mut failure_msg: Option<(bool, String)> = None;
                let mut cancel = false;
                match call_res {
                    Ok(Ok(HookVerdict::Cancel)) => {
                        hook.consecutive_errors = 0;
                        final_verdict = HookVerdict::Cancel;
                        cancel = true;
                    }
                    Ok(Ok(HookVerdict::Modify)) => {
                        hook.consecutive_errors = 0;
                        if final_verdict == HookVerdict::Allow {
                            final_verdict = HookVerdict::Modify;
                        }
                    }
                    Ok(Ok(HookVerdict::Allow)) => {
                        hook.consecutive_errors = 0;
                    }
                    Ok(Err(status)) => {
                        *event = prev_event;
                        hook.consecutive_errors += 1;
                        let tri = hook.consecutive_errors >= self.max_consecutive_errors;
                        if tri {
                            hook.disabled = true;
                        }
                        let msg = Self::format_failure_message(kind, Some(status), None, ctx);
                        failure_msg = Some((tri, msg));
                    }
                    Err(payload) => {
                        *event = prev_event;
                        hook.consecutive_errors += 1;
                        let tri = hook.consecutive_errors >= self.max_consecutive_errors;
                        if tri {
                            hook.disabled = true;
                        }
                        let msg =
                            Self::format_failure_message(kind, None, Some(payload.as_ref()), ctx);
                        failure_msg = Some((tri, msg));
                    }
                }
                let error_detail = failure_msg.as_ref().map(|(tri, msg)| (*tri, msg.as_str()));
                Self::record_profile_timing(
                    &mut self.profiler,
                    &mut self.hook_profiler,
                    &hook.plugin_id,
                    hook.plugin_id_hash,
                    kind,
                    elapsed_ns,
                    error_detail,
                );
                if let Some((tri, msg)) = failure_msg {
                    new_diags.push(HookDiagnosticEvent {
                        plugin_id: hook.plugin_id.clone(),
                        kind,
                        tick: prev_event.tick,
                        level: if tri { "ERROR" } else { "WARN" },
                        message: if tri {
                            format!("{msg} [circuit breaker tripped — hook disabled]")
                        } else {
                            msg
                        },
                        circuit_breaker_tripped: tri,
                    });
                }
                if cancel {
                    break;
                }
            }
        }
        drop(_dispatch_guard);
        for d in new_diags {
            self.push_diagnostic_event(d);
        }

        Ok(final_verdict)
    }
}

struct InDispatchGuard<'a>(&'a mut bool);

impl<'a> InDispatchGuard<'a> {
    fn enter(slot: &'a mut bool) -> Self {
        *slot = true;
        Self(slot)
    }
}

impl Drop for InDispatchGuard<'_> {
    fn drop(&mut self) {
        *self.0 = false;
    }
}
