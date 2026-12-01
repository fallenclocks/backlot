use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{
    hash_canonical_str, ActorStateFlags, EconomyCommand, EntityHandle, PedCommand, SceneCommand,
    WorldFxCommand, WorldSnapshot,
};
use backlot_stage::{eval_conditions, ActorContextView, ConditionSpec};
use serde::{Deserialize, Serialize};

use crate::{profile::ActorSignature, profile::ProfileRegistry, sim::SimProposal};

/// How a quest [`DynamicAliasSpec`] resolves and rebinds an NPC across streaming boundaries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum DynamicAliasStrategy {
    PinnedVip {
        actor_seed: u64,
    },
    BySignature {
        signature: ActorSignature,
    },
    NearestMatching {
        #[serde(default)]
        archetype_hash: Option<u64>,
        #[serde(default)]
        origin_xyz: [f32; 3],
        #[serde(default)]
        max_radius_m: f32,
    },
    SpawnFallback {
        #[serde(default)]
        archetype_hash: u64,
        #[serde(default)]
        preferred_pos: [f32; 3],
    },
}

/// Declarative NPC/entity alias role tracked over the lifetime of a quest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DynamicAliasSpec {
    pub id: String,
    pub strategy: DynamicAliasStrategy,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub allow_dead: bool,
    #[serde(default = "default_true")]
    pub rebind_on_despawn: bool,
}

fn default_true() -> bool {
    true
}

/// Persisted binding state for a resolved quest alias.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DynamicAliasBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_seed: Option<u64>,
    #[serde(skip)]
    pub live_handle: Option<EntityHandle>,
    #[serde(default)]
    pub resolved_count: u32,
    #[serde(default)]
    pub was_dead: bool,
}

/// Tracked quest objective inside a stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestObjectiveSpec {
    pub id: String,
    pub description: String,
    #[serde(default)]
    pub optional: bool,
}

/// Declarative action executed upon entering or leaving a [`QuestStageSpec`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum QuestActionSpec {
    SetBlip {
        blip_id: String,
        #[serde(default)]
        target_alias: Option<String>,
        #[serde(default)]
        position: [f32; 3],
        #[serde(default)]
        sprite: u32,
        #[serde(default)]
        color: u32,
        label: String,
    },
    RemoveBlip {
        blip_id: String,
    },
    SetDoorLocked {
        door_hash: u64,
        locked: bool,
    },
    TriggerScene {
        scene_id: String,
        #[serde(default)]
        actor_alias: Option<String>,
    },
    AdjustCashCents {
        delta_cents: i32,
    },
    SetWantedLevel {
        level: u8,
    },
    EmitCustomEvent {
        topic: String,
        #[serde(default)]
        payload: Option<String>,
    },
}

/// Condition/event trigger causing a [`QuestStageSpec`] transition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "trigger", rename_all = "snake_case")]
pub enum QuestTriggerKind {
    Manual,
    ObjectiveComplete {
        objective_id: String,
    },
    EnterZone {
        zone_id: String,
    },
    ExitZone {
        zone_id: String,
    },
    AliasDead {
        alias_id: String,
    },
    CustomEvent {
        topic: String,
    },
    TimerElapsed {
        after_game_sec: f64,
    },
    ConditionMet,
}

/// Directed edge from a stage to a successor stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestTransitionSpec {
    pub to_stage: String,
    pub trigger: QuestTriggerKind,
    #[serde(default)]
    pub conditions: Vec<ConditionSpec>,
}

/// Single node inside a [`QuestSpec`] finite-state DAG.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestStageSpec {
    pub id: String,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub completed_status: bool,
    #[serde(default)]
    pub objectives: Vec<QuestObjectiveSpec>,
    #[serde(default)]
    pub on_enter: Vec<QuestActionSpec>,
    #[serde(default)]
    pub on_exit: Vec<QuestActionSpec>,
    #[serde(default)]
    pub transitions: Vec<QuestTransitionSpec>,
}

/// Complete persistent branching quest definition (`QuestGraph`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestSpec {
    pub id: String,
    pub title: String,
    pub initial_stage: String,
    #[serde(default)]
    pub aliases: Vec<DynamicAliasSpec>,
    pub stages: Vec<QuestStageSpec>,
}

/// Serializable runtime state for a single quest persisted into `GTASIM1` cosaves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestRuntimeState {
    pub quest_id: String,
    pub current_stage: String,
    #[serde(default)]
    pub started: bool,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub failed: bool,
    #[serde(default)]
    pub stage_entered_game_sec: f64,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub completed_objectives: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub aliases: BTreeMap<String, DynamicAliasBinding>,
}

impl QuestRuntimeState {
    /// Create initial state positioned at `quest.initial_stage`.
    pub fn new(quest: &QuestSpec) -> Self {
        Self {
            quest_id: quest.id.clone(),
            current_stage: quest.initial_stage.clone(),
            started: false,
            completed: false,
            failed: false,
            stage_entered_game_sec: 0.0,
            completed_objectives: BTreeSet::new(),
            aliases: BTreeMap::new(),
        }
    }
}

/// Discrete event fed into [`QuestGraphRuntime::tick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestEventInput {
    ZoneEntered(String),
    ZoneExited(String),
    CustomEvent(String),
}

/// Output batch produced by [`QuestGraphRuntime::tick`].
#[derive(Debug, Default, Clone)]
pub struct QuestTickOutput {
    pub commands: Vec<SceneCommand>,
    pub proposals: Vec<SimProposal>,
    pub custom_events: Vec<(String, Option<String>)>,
    pub stage_changes: Vec<(String, String, String)>,
}

/// Persistent quest DAG + [`DynamicAliasSpec`] runtime manager.
#[derive(Debug, Default)]
pub struct QuestGraphRuntime {
    specs: BTreeMap<String, QuestSpec>,
    states: BTreeMap<String, QuestRuntimeState>,
    pending_enter_actions: BTreeSet<String>,
    pending_custom_events: Vec<String>,
}

impl QuestGraphRuntime {
    /// Create an empty [`QuestGraphRuntime`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Register or replace a [`QuestSpec`]. Existing persisted runtime state is preserved if IDs match.
    pub fn register_quest(&mut self, spec: QuestSpec) {
        let id = spec.id.clone();
        self.states
            .entry(id.clone())
            .or_insert_with(|| QuestRuntimeState::new(&spec));
        self.specs.insert(id, spec);
    }

    /// Start (or restart if `restart`) a registered quest and stage its `initial_stage` enter actions.
    pub fn start_quest(&mut self, quest_id: &str, game_clock_sec: f64, restart: bool) -> bool {
        let Some(spec) = self.specs.get(quest_id) else {
            return false;
        };
        if restart || !self.states.get(quest_id).is_some_and(|s| s.started) {
            let mut st = QuestRuntimeState::new(spec);
            st.started = true;
            st.stage_entered_game_sec = game_clock_sec;
            self.states.insert(quest_id.to_string(), st);
            self.pending_enter_actions.insert(quest_id.to_string());
        }
        true
    }

    /// Mark `objective_id` completed inside active `quest_id`.
    pub fn complete_objective(&mut self, quest_id: &str, objective_id: &str) -> bool {
        let Some(st) = self.states.get_mut(quest_id) else {
            return false;
        };
        if !st.started || st.completed || st.failed {
            return false;
        }
        st.completed_objectives
            .insert(objective_id.to_string())
    }

    /// Force-advance a quest to `next_stage`, scheduling its `on_exit`/`on_enter` actions on next tick.
    pub fn force_stage(&mut self, quest_id: &str, next_stage: &str, game_clock_sec: f64) -> bool {
        let Some(spec) = self.specs.get(quest_id) else {
            return false;
        };
        let Some(target) = spec.stages.iter().find(|s| s.id == next_stage) else {
            return false;
        };
        let Some(st) = self.states.get_mut(quest_id) else {
            return false;
        };
        st.started = true;
        st.current_stage = target.id.clone();
        st.stage_entered_game_sec = game_clock_sec;
        st.completed_objectives.clear();
        if target.terminal {
            if target.completed_status {
                st.completed = true;
            } else {
                st.failed = true;
            }
        }
        self.pending_enter_actions.insert(quest_id.to_string());
        true
    }

    /// Queue a named custom event topic for the next [`Self::tick`].
    pub fn push_custom_event(&mut self, topic: impl Into<String>) {
        self.pending_custom_events.push(topic.into());
    }

    /// Inspect current runtime state of `quest_id`.
    pub fn state(&self, quest_id: &str) -> Option<&QuestRuntimeState> {
        self.states.get(quest_id)
    }

    /// Export serializable runtime states for `GTASIM1` persistence.
    pub fn snapshot_states(&self) -> BTreeMap<String, QuestRuntimeState> {
        self.states.clone()
    }

    /// Restore persisted quest states (for example after loading `GTASIM1`), keeping registered specs.
    pub fn restore_states(&mut self, loaded: BTreeMap<String, QuestRuntimeState>) {
        for (id, mut st) in loaded {
            for binding in st.aliases.values_mut() {
                binding.live_handle = None;
            }
            self.states.insert(id, st);
        }
        for (id, spec) in &self.specs {
            self.states
                .entry(id.clone())
                .or_insert_with(|| QuestRuntimeState::new(spec));
        }
        self.pending_enter_actions.clear();
    }

    /// Advance dynamic alias bindings, evaluate stage transitions, and emit quest commands/proposals.
    pub fn tick(
        &mut self,
        world: &WorldSnapshot,
        registry: &ProfileRegistry,
        actor_ctx: &dyn ActorContextView,
        events: &[QuestEventInput],
    ) -> QuestTickOutput {
        let mut out = QuestTickOutput::default();
        let queued_topics = std::mem::take(&mut self.pending_custom_events);

        let quest_ids: Vec<String> = self.specs.keys().cloned().collect();
        for quest_id in quest_ids {
            let Some(spec) = self.specs.get(&quest_id).cloned() else {
                continue;
            };
            let Some(state) = self.states.get_mut(&quest_id) else {
                continue;
            };
            if !state.started {
                continue;
            }

            // 1. Resolve & rebind dynamic aliases cleanly against current live WorldSnapshot.
            Self::refresh_aliases(&spec, state, world, registry, &mut out.proposals);

            // 2. Execute deferred `on_enter` actions when newly started/transitioned.
            if self.pending_enter_actions.remove(&quest_id) {
                if let Some(stage) = spec.stages.iter().find(|s| s.id == state.current_stage) {
                    Self::emit_actions(&stage.on_enter, state, world, &mut out);
                }
            }

            if state.completed || state.failed {
                continue;
            }

            let Some(stage) = spec.stages.iter().find(|s| s.id == state.current_stage) else {
                continue;
            };

            let mut alias_handles: BTreeMap<String, EntityHandle> = BTreeMap::new();
            for (aid, binding) in &state.aliases {
                if let Some(h) = binding.live_handle {
                    alias_handles.insert(aid.clone(), h);
                }
            }

            // 3. Evaluate outgoing transitions deterministically in authored order.
            let mut next_stage_id: Option<String> = None;
            for tr in &stage.transitions {
                let trigger_ok = match &tr.trigger {
                    QuestTriggerKind::Manual => false,
                    QuestTriggerKind::ObjectiveComplete { objective_id } => {
                        state.completed_objectives.contains(objective_id)
                    }
                    QuestTriggerKind::EnterZone { zone_id } => events
                        .iter()
                        .any(|ev| matches!(ev, QuestEventInput::ZoneEntered(z) if z == zone_id)),
                    QuestTriggerKind::ExitZone { zone_id } => events
                        .iter()
                        .any(|ev| matches!(ev, QuestEventInput::ZoneExited(z) if z == zone_id)),
                    QuestTriggerKind::AliasDead { alias_id } => state
                        .aliases
                        .get(alias_id)
                        .is_some_and(|b| b.was_dead),
                    QuestTriggerKind::CustomEvent { topic } => {
                        queued_topics.iter().any(|t| t == topic)
                            || events.iter().any(
                                |ev| matches!(ev, QuestEventInput::CustomEvent(t) if t == topic),
                            )
                    }
                    QuestTriggerKind::TimerElapsed { after_game_sec } => {
                        (world.game_clock_sec - state.stage_entered_game_sec) >= *after_game_sec
                    }
                    QuestTriggerKind::ConditionMet => true,
                };
                if trigger_ok
                    && (tr.conditions.is_empty()
                        || eval_conditions(&tr.conditions, &alias_handles, actor_ctx))
                {
                    next_stage_id = Some(tr.to_stage.clone());
                    break;
                }
            }

            if let Some(to_id) = next_stage_id {
                if let Some(next_stage) = spec.stages.iter().find(|s| s.id == to_id) {
                    let from_id = state.current_stage.clone();
                    Self::emit_actions(&stage.on_exit, state, world, &mut out);
                    state.current_stage = next_stage.id.clone();
                    state.stage_entered_game_sec = world.game_clock_sec;
                    state.completed_objectives.clear();
                    if next_stage.terminal {
                        if next_stage.completed_status {
                            state.completed = true;
                        } else {
                            state.failed = true;
                        }
                    }
                    Self::emit_actions(&next_stage.on_enter, state, world, &mut out);
                    out.proposals.push(SimProposal::QuestStageChanged {
                        quest_id: quest_id.clone(),
                        from_stage: from_id.clone(),
                        to_stage: next_stage.id.clone(),
                    });
                    out.stage_changes
                        .push((quest_id, from_id, next_stage.id.clone()));
                }
            }
        }
        out
    }

    fn refresh_aliases(
        spec: &QuestSpec,
        state: &mut QuestRuntimeState,
        world: &WorldSnapshot,
        registry: &ProfileRegistry,
        proposals: &mut Vec<SimProposal>,
    ) {
        for alias in &spec.aliases {
            let binding = state.aliases.entry(alias.id.clone()).or_default();
            // Clear stale live handle if despawned.
            if let Some(prev_h) = binding.live_handle {
                if !world.actors.iter().any(|a| a.handle == prev_h) {
                    binding.live_handle = None;
                }
            }
            if let Some(h) = binding.live_handle {
                if let Some(live) = world.actors.iter().find(|a| a.handle == h) {
                    binding.was_dead = live.flags.contains(ActorStateFlags::DEAD);
                }
                continue;
            }
            if binding.actor_seed.is_some() && !alias.rebind_on_despawn {
                continue;
            }

            // Try pinned or previously bound seed first.
            if let Some(seed) = match &alias.strategy {
                DynamicAliasStrategy::PinnedVip { actor_seed } => Some(*actor_seed),
                _ => binding.actor_seed,
            } {
                if let Some(actor) = world.actors.iter().find(|a| {
                    a.actor_seed == seed
                        && (alias.allow_dead || !a.flags.contains(ActorStateFlags::DEAD))
                }) {
                    let prev_seed = binding.actor_seed;
                    binding.actor_seed = Some(actor.actor_seed);
                    binding.live_handle = Some(actor.handle);
                    binding.resolved_count += 1;
                    binding.was_dead = actor.flags.contains(ActorStateFlags::DEAD);
                    if prev_seed != Some(actor.actor_seed) || binding.resolved_count > 1 {
                        proposals.push(SimProposal::QuestAliasRebound {
                            quest_id: spec.id.clone(),
                            alias_id: alias.id.clone(),
                            actor_seed: actor.actor_seed,
                        });
                    }
                    continue;
                }
            }

            match &alias.strategy {
                DynamicAliasStrategy::PinnedVip { .. } => {}
                DynamicAliasStrategy::BySignature { signature } => {
                    // Check persisted profile registry (`base_signature` survives outfit overrides!)
                    let target_seed = registry
                        .find_by_signature(signature)
                        .or_else(|| registry.find_by_base_archetype_and_skeleton(signature));
                    let found = world.actors.iter().find(|a| {
                        let dead_ok =
                            alias.allow_dead || !a.flags.contains(ActorStateFlags::DEAD);
                        if !dead_ok {
                            return false;
                        }
                        if Some(a.actor_seed) == target_seed {
                            return true;
                        }
                        a.archetype_hash == signature.archetype_hash
                            && (signature.outfit_hash == 0
                                || a.outfit_hash == signature.outfit_hash)
                    });
                    if let Some(actor) = found {
                        binding.actor_seed = Some(actor.actor_seed);
                        binding.live_handle = Some(actor.handle);
                        binding.resolved_count += 1;
                        binding.was_dead = actor.flags.contains(ActorStateFlags::DEAD);
                        proposals.push(SimProposal::QuestAliasRebound {
                            quest_id: spec.id.clone(),
                            alias_id: alias.id.clone(),
                            actor_seed: actor.actor_seed,
                        });
                    }
                }
                DynamicAliasStrategy::NearestMatching {
                    archetype_hash,
                    origin_xyz,
                    max_radius_m,
                } => {
                    let mut best: Option<(f32, &backlot_bridge::ActorSnapshot)> = None;
                    for a in &world.actors {
                        if !alias.allow_dead && a.flags.contains(ActorStateFlags::DEAD) {
                            continue;
                        }
                        if archetype_hash.is_some_and(|h| a.archetype_hash != h) {
                            continue;
                        }
                        let dx = a.root.position[0] - origin_xyz[0];
                        let dy = a.root.position[1] - origin_xyz[1];
                        let dz = a.root.position[2] - origin_xyz[2];
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if *max_radius_m > 0.0 && d2 > (*max_radius_m * *max_radius_m) {
                            continue;
                        }
                        if best.is_none_or(|(bd2, _)| d2 < bd2) {
                            best = Some((d2, a));
                        }
                    }
                    if let Some((_, actor)) = best {
                        binding.actor_seed = Some(actor.actor_seed);
                        binding.live_handle = Some(actor.handle);
                        binding.resolved_count += 1;
                        binding.was_dead = actor.flags.contains(ActorStateFlags::DEAD);
                        proposals.push(SimProposal::QuestAliasRebound {
                            quest_id: spec.id.clone(),
                            alias_id: alias.id.clone(),
                            actor_seed: actor.actor_seed,
                        });
                    }
                }
                DynamicAliasStrategy::SpawnFallback { archetype_hash, .. } => {
                    if let Some(actor) = world.actors.iter().find(|a| {
                        a.archetype_hash == *archetype_hash
                            && (alias.allow_dead || !a.flags.contains(ActorStateFlags::DEAD))
                    }) {
                        binding.actor_seed = Some(actor.actor_seed);
                        binding.live_handle = Some(actor.handle);
                        binding.resolved_count += 1;
                        binding.was_dead = actor.flags.contains(ActorStateFlags::DEAD);
                        proposals.push(SimProposal::QuestAliasRebound {
                            quest_id: spec.id.clone(),
                            alias_id: alias.id.clone(),
                            actor_seed: actor.actor_seed,
                        });
                    }
                }
            }
        }
    }

    fn emit_actions(
        actions: &[QuestActionSpec],
        state: &QuestRuntimeState,
        world: &WorldSnapshot,
        out: &mut QuestTickOutput,
    ) {
        for act in actions {
            match act {
                QuestActionSpec::SetBlip {
                    blip_id,
                    target_alias,
                    position,
                    sprite,
                    color,
                    label,
                } => {
                    let target_entity = target_alias
                        .as_deref()
                        .and_then(|aid| state.aliases.get(aid))
                        .and_then(|b| b.live_handle);
                    let resolved_pos = target_entity
                        .and_then(|h| world.actors.iter().find(|a| a.handle == h))
                        .map(|a| a.root.position)
                        .unwrap_or(*position);
                    out.commands.push(
                        WorldFxCommand::SetBlip {
                            blip_id: hash_canonical_str(blip_id),
                            position: resolved_pos,
                            target_entity,
                            sprite: *sprite,
                            color: *color,
                            label: label.clone(),
                        }
                        .into(),
                    );
                }
                QuestActionSpec::RemoveBlip { blip_id } => {
                    out.commands.push(
                        WorldFxCommand::RemoveBlip {
                            blip_id: hash_canonical_str(blip_id),
                        }
                        .into(),
                    );
                }
                QuestActionSpec::SetDoorLocked { door_hash, locked } => {
                    out.commands.push(
                        WorldFxCommand::SetDoorLocked {
                            door_hash: *door_hash,
                            locked: *locked,
                        }
                        .into(),
                    );
                }
                QuestActionSpec::TriggerScene {
                    scene_id,
                    actor_alias,
                } => {
                    let _ = (scene_id, actor_alias);
                    out.custom_events.push((
                        "backlot:quest_trigger_scene".to_string(),
                        Some(scene_id.clone()),
                    ));
                }
                QuestActionSpec::AdjustCashCents { delta_cents } => {
                    out.commands.push(
                        EconomyCommand::AdjustCashCents {
                            delta_cents: *delta_cents,
                        }
                        .into(),
                    );
                }
                QuestActionSpec::SetWantedLevel { level } => {
                    out.commands
                        .push(PedCommand::SetWantedLevel { level: *level }.into());
                }
                QuestActionSpec::EmitCustomEvent { topic, payload } => {
                    out.custom_events.push((topic.clone(), payload.clone()));
                }
            }
        }
    }
}
