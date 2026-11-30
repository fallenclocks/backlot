use std::{
    collections::BTreeMap,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
};

use backlot_bridge::{
    ActorIdentitySnapshot, EntityHandle, SceneInstanceId, StateSetOptions, StateTarget, StateValue,
};

use crate::abi::{ActorQuerySnapshot, HookEvent, HookKind, HookResult, SdkStatus};

/// Maximum number of actor handles permitted in a single `TriggerSceneMulti` request.
pub const MAX_TRIGGER_SCENE_ACTORS: usize = 32;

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
    ShowSubtitle {
        text: String,
        duration_ms: u32,
    },
    AdjustPlayerCash {
        delta_cents: i32,
    },
    AdjustWorldReputation {
        delta: i32,
    },
    SetActorFollow {
        actor_handle: u64,
        target_handle: u64,
        speed: f32,
        stop_dist_m: f32,
    },
    TaskGoToCoord {
        actor_handle: u64,
        x: f32,
        y: f32,
        z: f32,
        speed: f32,
    },
    ClearActorTasks {
        actor_handle: u64,
    },
    PlayNamedAnim {
        actor_handle: u64,
        anim_dict: String,
        anim_clip: String,
        duration_ms: i32,
        flags: i32,
    },
    PlayPairedAnim {
        actor_a: u64,
        actor_b: u64,
        anim_dict: String,
        clip_a: String,
        clip_b: String,
        playlist: Option<String>,
        slot_a: Option<String>,
        slot_b: Option<String>,
    },
    RestoreActorOutfit {
        actor_handle: u64,
    },
    // Sprint A orthogonal primitives
    StateSet {
        target: StateTarget,
        key: String,
        value: StateValue,
        owner: String,
        options: StateSetOptions,
    },
    AcquireChannel {
        actor_handle: u64,
        channel_id: u8,
        owner: String,
        key: String,
        mask: u64,
        scalar: Option<f32>,
        flag: Option<bool>,
        ttl_sec: Option<f32>,
        emergency_mask: u32,
    },
    ReleaseChannel {
        actor_handle: u64,
        channel_id: u8,
        owner: String,
        key: String,
    },
    AdjustRelationship {
        actor_a: u64,
        actor_b: u64,
        affinity_delta: f32,
        trust_delta: f32,
        tension_delta: f32,
    },
    RecordRumor {
        district_hash: u64,
        actor_handle: u64,
        kind: String,
        intensity: f32,
    },
    SetStatModifier {
        actor_handle: u64,
        stat_key: String,
        mod_key: String,
        op: u8,
        value: f32,
        ttl_sec: Option<f64>,
    },
    ClearStatModifier {
        actor_handle: u64,
        stat_key: String,
        mod_key: String,
    },
    AdvanceGameClock {
        delta_sec: f64,
    },
    ResolveConsequences {
        target_actor: u64,
        category_hash: u64,
    },
    EmitStructuredEvent {
        sender_hash: u64,
        topic: String,
        topic_hash: u64,
        actor_handle: u64,
        payload_json: String,
    },
    LogMessage {
        plugin_id: String,
        level: u8,
        message: String,
    },
}

/// Pairwise relationship summary returned by [`ColdQueryProvider`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RelationshipSnapshot {
    pub affinity: f32,
    pub trust: f32,
    pub tension: f32,
    pub interaction_count: u32,
    pub last_interaction_tick: u64,
}

/// District rumor summary returned by [`ColdQueryProvider`].
#[derive(Debug, Clone, PartialEq)]
pub struct RumorSnapshot {
    pub kind: String,
    pub actor_handle: u64,
    pub intensity: f32,
    pub tick: u64,
}

/// Composed channel value snapshot returned by [`ColdQueryProvider`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ChannelQuerySnapshot {
    pub mask: u64,
    pub scalar: f32,
    pub flag: bool,
    pub owner_count: usize,
}

/// Extensible payload data attached to a hook dispatch (backs Lua `ev.payload` and C-ABI `v0.9` `get_hook_payload`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HookPayloadData {
    pub kind: u32,
    pub topic_hash: u64,
    pub payload_utf8: String,
    pub extra_u64: u64,
    pub extra_f32: f32,
}

/// Read-only pull-query interface for cold/low-frequency world & sim data.
/// Keeps [`HookQueryState`] focused on hot per-tick scalars with zero per-frame HashMap cloning.
pub trait ColdQueryProvider: Send + Sync + std::fmt::Debug {
    fn state_get(&self, _target: StateTarget, _key: &str, _reader_owner: &str) -> Option<StateValue> {
        None
    }

    fn query_channel(&self, _actor_handle: u64, _channel_id: u8) -> ChannelQuerySnapshot {
        ChannelQuerySnapshot::default()
    }

    fn has_tag_prefix(&self, _actor_handle: u64, _prefix: &str) -> bool {
        false
    }

    fn list_actor_tags(&self, _actor_handle: u64) -> Vec<String> {
        Vec::new()
    }

    fn is_body_zone_exposed(&self, _actor_handle: u64, _zone_tag: &str) -> bool {
        false
    }

    fn get_actor_identity(&self, _actor_handle: u64) -> Option<ActorIdentitySnapshot> {
        None
    }

    fn get_player_companions(&self) -> Vec<u64> {
        Vec::new()
    }

    fn list_tracked_actors(&self) -> Vec<u64> {
        Vec::new()
    }

    fn get_relationship(&self, _actor_a: u64, _actor_b: u64) -> Option<RelationshipSnapshot> {
        None
    }

    fn get_district_rumors(&self, _district_hash: u64) -> Vec<RumorSnapshot> {
        Vec::new()
    }

    fn get_effective_stat(&self, _actor_handle: u64, _stat_key: &str, base: f32) -> f32 {
        base
    }

    fn is_plugin_loaded(&self, _plugin_id: &str) -> bool {
        false
    }

    fn is_pack_loaded(&self, _pack_id: &str) -> bool {
        false
    }

    fn call_export(
        &self,
        _plugin_id: &str,
        _export_name: &str,
        _args_json: &str,
    ) -> Result<String, SdkStatus> {
        Err(SdkStatus::NotFound)
    }
}

/// No-op [`ColdQueryProvider`] used when no live host provider is attached.
#[derive(Debug, Default)]
pub struct EmptyColdQueryProvider;

impl ColdQueryProvider for EmptyColdQueryProvider {}

/// Diagnostic record emitted whenever [`HookDispatcher`] trips a plugin hook's circuit breaker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitBreakerTrip {
    pub plugin_id: String,
    pub plugin_id_hash: u64,
    pub kind: HookKind,
    pub consecutive_errors: u32,
    pub reason: String,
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

/// Read-only world, actor, vehicle, custom-meter, scene catalog, wearables, tags, and config snapshot exposed to hooks during dispatch.
#[derive(Debug, Clone, Default)]
pub struct HookQueryState {
    pub world_tick: u64,
    pub game_clock_sec: f64,
    pub time_of_day_sec: u32,
    pub player_cash_cents: i64,
    pub world_reputation: i32,
    pub delta_sec: f32,
    pub player_handle: u64,
    pub lock_on_target: u64,
    pub wanted_level: u8,
    pub police_bolo: PoliceBoloQuery,
    pub actors: BTreeMap<u64, ActorQuerySnapshot>,
    pub actor_models: BTreeMap<u64, u64>,
    pub vehicles: Vec<VehicleQuerySnapshot>,
    pub actor_wearables: BTreeMap<u64, ActorWearableSnapshot>,
    pub entity_tags: BTreeMap<u64, Vec<EntityTagEntry>>,
    pub layer_traces: BTreeMap<u64, Vec<LayerTraceSummary>>,
    pub core_meters: BTreeMap<u64, [f32; 3]>,
    pub custom_meters: BTreeMap<(u64, u64), f32>,
    pub scenes: Vec<SceneCatalogItem>,
    pub corridor_telemetry: BTreeMap<(SceneInstanceId, String), CorridorTelemetrySnapshot>,
    pub garment_states: BTreeMap<(EntityHandle, u8), u8>,
    pub plugin_data: BTreeMap<String, BTreeMap<String, String>>,
    pub config: BTreeMap<String, String>,
}

/// Host staging buffer passed to hooks during dispatch.
#[derive(Debug, Default)]
pub struct HookDispatchContext {
    deferred: Vec<DeferredPluginAction>,
    valid_scenes: Vec<SceneInstanceId>,
    pub query: Arc<HookQueryState>,
    cold_query: Option<Arc<dyn ColdQueryProvider>>,
    active_payload: Option<HookPayloadData>,
}

impl HookDispatchContext {
    pub fn new(valid_scenes: Vec<SceneInstanceId>) -> Self {
        Self {
            deferred: Vec::new(),
            valid_scenes,
            query: Arc::new(HookQueryState::default()),
            cold_query: None,
            active_payload: None,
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
            cold_query: None,
            active_payload: None,
        }
    }

    pub fn with_cold_query(mut self, provider: Arc<dyn ColdQueryProvider>) -> Self {
        self.cold_query = Some(provider);
        self
    }

    pub fn set_cold_query(&mut self, provider: Option<Arc<dyn ColdQueryProvider>>) {
        self.cold_query = provider;
    }

    pub fn cold_query(&self) -> Option<&Arc<dyn ColdQueryProvider>> {
        self.cold_query.as_ref()
    }

    pub fn with_payload(mut self, payload: HookPayloadData) -> Self {
        self.active_payload = Some(payload);
        self
    }

    pub fn set_payload(&mut self, payload: Option<HookPayloadData>) {
        self.active_payload = payload;
    }

    pub fn active_payload(&self) -> Option<&HookPayloadData> {
        self.active_payload.as_ref()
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
            DeferredPluginAction::ShowSubtitle { text, .. } => {
                if text.is_empty() || text.len() > 512 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::AdjustPlayerCash { delta_cents } => {
                if *delta_cents == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::AdjustWorldReputation { delta } => {
                if *delta == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetActorFollow {
                actor_handle,
                target_handle,
                speed,
                stop_dist_m,
            } => {
                if *actor_handle == 0
                    || *target_handle == 0
                    || !speed.is_finite()
                    || *speed <= 0.0
                    || !stop_dist_m.is_finite()
                    || *stop_dist_m < 0.0
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::TaskGoToCoord {
                actor_handle,
                x,
                y,
                z,
                speed,
            } => {
                if *actor_handle == 0
                    || !x.is_finite()
                    || !y.is_finite()
                    || !z.is_finite()
                    || !speed.is_finite()
                    || *speed <= 0.0
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::ClearActorTasks { actor_handle } => {
                if *actor_handle == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::PlayNamedAnim {
                actor_handle,
                anim_dict,
                anim_clip,
                ..
            } => {
                if *actor_handle == 0 || anim_dict.is_empty() || anim_clip.is_empty() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::PlayPairedAnim {
                actor_a,
                actor_b,
                anim_dict,
                clip_a,
                clip_b,
                ..
            } => {
                if *actor_a == 0
                    || *actor_b == 0
                    || anim_dict.is_empty()
                    || clip_a.is_empty()
                    || clip_b.is_empty()
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::RestoreActorOutfit { actor_handle } => {
                if *actor_handle == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::StateSet {
                key,
                owner,
                options,
                ..
            } => {
                if key.is_empty()
                    || key.len() > 256
                    || owner.is_empty()
                    || options.ttl_sec.is_some_and(|t| !t.is_finite() || t <= 0.0)
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::AcquireChannel {
                channel_id,
                owner,
                key,
                scalar,
                ttl_sec,
                ..
            } => {
                if *channel_id > 11
                    || owner.is_empty()
                    || key.is_empty()
                    || scalar.is_some_and(|s| !s.is_finite())
                    || ttl_sec.is_some_and(|t| !t.is_finite() || t <= 0.0)
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::ReleaseChannel {
                channel_id,
                owner,
                key,
                ..
            } => {
                if *channel_id > 11 || owner.is_empty() || key.is_empty() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::AdjustRelationship {
                actor_a,
                actor_b,
                affinity_delta,
                trust_delta,
                tension_delta,
            } => {
                if *actor_a == 0
                    || *actor_b == 0
                    || !affinity_delta.is_finite()
                    || !trust_delta.is_finite()
                    || !tension_delta.is_finite()
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::RecordRumor {
                district_hash,
                kind,
                intensity,
                ..
            } => {
                if *district_hash == 0
                    || kind.is_empty()
                    || kind.len() > 128
                    || !intensity.is_finite()
                    || *intensity <= 0.0
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::SetStatModifier {
                actor_handle,
                stat_key,
                mod_key,
                op,
                value,
                ttl_sec,
            } => {
                if *actor_handle == 0
                    || stat_key.is_empty()
                    || mod_key.is_empty()
                    || *op > 2
                    || !value.is_finite()
                    || ttl_sec.is_some_and(|t| !t.is_finite() || t <= 0.0)
                {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::ClearStatModifier {
                actor_handle,
                stat_key,
                mod_key,
            } => {
                if *actor_handle == 0 || stat_key.is_empty() || mod_key.is_empty() {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::AdvanceGameClock { delta_sec } => {
                if !delta_sec.is_finite() || *delta_sec <= 0.0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::ResolveConsequences { target_actor, .. } => {
                if *target_actor == 0 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::EmitStructuredEvent {
                topic,
                topic_hash,
                payload_json,
                ..
            } => {
                if *topic_hash == 0 || topic.is_empty() || payload_json.len() > 16 * 1024 {
                    return SdkStatus::InvalidHandle;
                }
            }
            DeferredPluginAction::LogMessage {
                plugin_id,
                level,
                message,
            } => {
                if plugin_id.is_empty() || *level > 3 || message.len() > 2048 {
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

/// Priority-ordered hook dispatcher with deterministic tie-breaking, panic isolation,
/// re-entrancy protection, and automatic per-plugin circuit breaking.
#[derive(Debug)]
pub struct HookDispatcher {
    chains: BTreeMap<HookKind, Vec<RegisteredHook>>,
    profiler: BTreeMap<u64, PluginProfileStats>,
    hook_profiler: BTreeMap<(u64, HookKind), HookProfileStats>,
    recent_trips: Vec<CircuitBreakerTrip>,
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
            profiler: BTreeMap::new(),
            hook_profiler: BTreeMap::new(),
            recent_trips: Vec::new(),
            max_consecutive_errors: max_consecutive_errors.max(1),
            in_dispatch: false,
        }
    }

    pub fn drain_circuit_breaker_trips(&mut self) -> Vec<CircuitBreakerTrip> {
        std::mem::take(&mut self.recent_trips)
    }

    /// Re-enable all hooks for a plugin (e.g., after hot-reload or console recovery).
    pub fn reset_plugin_circuit_breaker(&mut self, plugin_id_hash: u64) {
        for chain in self.chains.values_mut() {
            for hook in chain.iter_mut() {
                if hook.plugin_id_hash == plugin_id_hash {
                    hook.disabled = false;
                    hook.consecutive_errors = 0;
                }
            }
        }
        if let Some(stats) = self.profiler.get_mut(&plugin_id_hash) {
            stats.disabled_hooks = 0;
        }
        for ((id_hash, _), stats) in self.hook_profiler.iter_mut() {
            if *id_hash == plugin_id_hash {
                stats.disabled = false;
            }
        }
    }

    /// Returns `true` if at least one non-disabled listener is registered for `kind`.
    /// Used by `RuntimeHost` for zero-cost idle skipping on high-frequency ticks (`OnTickSim`, `OnFrame`).
    pub fn has_active_listeners(&self, kind: HookKind) -> bool {
        self.chains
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
        let chain = self.chains.entry(kind).or_default();
        chain.push(RegisteredHook {
            plugin_id: plugin_id.into(),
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

    /// Remove all hooks registered by `plugin_id_hash` across every hook chain.
    pub fn unregister_plugin(&mut self, plugin_id_hash: u64) {
        for chain in self.chains.values_mut() {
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
    }

    /// Dispatch `event` through the priority chain, stopping immediately on `HookResult::Handled`.
    /// Catches panics and trips the circuit breaker after `max_consecutive_errors`.
    pub fn dispatch(
        &mut self,
        event: &HookEvent,
        ctx: &mut HookDispatchContext,
    ) -> Result<HookResult, SdkStatus> {
        if self.in_dispatch {
            return Err(SdkStatus::ReentrancyDenied);
        }
        let Some(kind) = event.hook_kind() else {
            return Err(SdkStatus::InvalidHandle);
        };
        self.in_dispatch = true;

        let mut final_result = HookResult::PassThrough;
        if let Some(chain) = self.chains.get_mut(&kind) {
            for hook in chain.iter_mut() {
                if hook.disabled {
                    continue;
                }
                let start = std::time::Instant::now();
                let call_res = catch_unwind(AssertUnwindSafe(|| (hook.callback)(event, ctx)));
                let elapsed_ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                let entry = self
                    .profiler
                    .entry(hook.plugin_id_hash)
                    .or_insert_with(|| PluginProfileStats {
                        plugin_id: hook.plugin_id.clone(),
                        plugin_id_hash: hook.plugin_id_hash,
                        call_count: 0,
                        total_ns: 0,
                        max_ns: 0,
                        last_ns: 0,
                        ema_ns: elapsed_ns as f64,
                        error_count: 0,
                        disabled_hooks: 0,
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

                let hook_entry = self
                    .hook_profiler
                    .entry((hook.plugin_id_hash, kind))
                    .or_insert_with(|| HookProfileStats {
                        plugin_id: hook.plugin_id.clone(),
                        plugin_id_hash: hook.plugin_id_hash,
                        kind,
                        call_count: 0,
                        total_ns: 0,
                        max_ns: 0,
                        last_ns: 0,
                        ema_ns: elapsed_ns as f64,
                        error_count: 0,
                        disabled: false,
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

                match call_res {
                    Ok(Ok(HookResult::Handled)) => {
                        hook.consecutive_errors = 0;
                        final_result = HookResult::Handled;
                        break;
                    }
                    Ok(Ok(HookResult::PassThrough)) => {
                        hook.consecutive_errors = 0;
                    }
                    Ok(Err(status)) => {
                        entry.error_count += 1;
                        hook_entry.error_count += 1;
                        hook.consecutive_errors += 1;
                        if hook.consecutive_errors >= self.max_consecutive_errors {
                            hook.disabled = true;
                            entry.disabled_hooks += 1;
                            hook_entry.disabled = true;
                            self.recent_trips.push(CircuitBreakerTrip {
                                plugin_id: hook.plugin_id.clone(),
                                plugin_id_hash: hook.plugin_id_hash,
                                kind,
                                consecutive_errors: hook.consecutive_errors,
                                reason: format!("{status:?}"),
                            });
                        }
                    }
                    Err(panic_payload) => {
                        entry.error_count += 1;
                        hook_entry.error_count += 1;
                        hook.consecutive_errors += 1;
                        if hook.consecutive_errors >= self.max_consecutive_errors {
                            hook.disabled = true;
                            entry.disabled_hooks += 1;
                            hook_entry.disabled = true;
                            let panic_msg = panic_payload
                                .downcast_ref::<&str>()
                                .map(|s| (*s).to_string())
                                .or_else(|| panic_payload.downcast_ref::<String>().cloned())
                                .unwrap_or_else(|| "panic".to_string());
                            self.recent_trips.push(CircuitBreakerTrip {
                                plugin_id: hook.plugin_id.clone(),
                                plugin_id_hash: hook.plugin_id_hash,
                                kind,
                                consecutive_errors: hook.consecutive_errors,
                                reason: format!("panic: {panic_msg}"),
                            });
                        }
                    }
                }
            }
        }

        self.in_dispatch = false;
        Ok(final_result)
    }
}
