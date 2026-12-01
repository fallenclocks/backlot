use std::collections::BTreeMap;

use backlot_bridge::{
    hash_canonical_str, ActorStateFlags, EntityHandle, InternedId, SceneCommand, TickId,
    WearableFlags, WorldSnapshot,
};
use glam::Vec3;
use backlot_stage::{ActorContextView, CoreMeter, RelMetric, WillingnessResult};
use serde::{Deserialize, Serialize};

use crate::{
    chronicle::WorldChronicle,
    persistence::{
        MAX_PLUGIN_COSAVE_KEYS, MAX_PLUGIN_COSAVE_PLUGINS, MAX_PLUGIN_COSAVE_VAL_BYTES,
    },
    profile::{ActorSignature, ActorTier, CustomMeterState, ProfileRegistry},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LodRing {
    Active,      // <= 15m from player
    NearAmbient, // <= 50m from player
    FarAmbient,  // > 50m from player
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SimProposal {
    /// Suggest an emergency abort because a participating actor entered combat, ragdoll, downed, or died.
    EmergencyAbortActor {
        actor: EntityHandle,
        reason: String,
    },
    /// Native-first witness escalation emitted when a bystander observes a flagged scene.
    WitnessReported {
        witness: EntityHandle,
        subject: EntityHandle,
        tag: InternedId,
    },
    /// In-game clock timer fired (survives save/load and multi-hour time skips).
    GameTimerFired {
        actor_seed: u64,
        timer_key: String,
    },
    /// Quest stage transitioned inside [`crate::QuestGraphRuntime`].
    QuestStageChanged {
        quest_id: String,
        from_stage: String,
        to_stage: String,
    },
    /// Quest dynamic alias bound or rebound to a live NPC seed.
    QuestAliasRebound {
        quest_id: String,
        alias_id: String,
        actor_seed: u64,
    },
}

const WITNESS_COOLDOWN_SEC: f64 = 10.0;

fn sanitize_meter_state(mut state: CustomMeterState) -> CustomMeterState {
    if !state.min.is_finite() {
        state.min = 0.0;
    }
    if !state.max.is_finite() {
        state.max = state.min.max(1.0);
    }
    if state.min > state.max {
        std::mem::swap(&mut state.min, &mut state.max);
    }
    if !state.decay_per_sec.is_finite() {
        state.decay_per_sec = 0.0;
    }
    if !state.value.is_finite() {
        state.value = state.min;
    } else {
        state.value = state.value.clamp(state.min, state.max);
    }
    state
}

/// Off-thread-ready 1Hz ambient NPC simulation implementing `backlot_stage::ActorContextView`.
#[derive(Debug)]
pub struct ActorSim {
    pub registry: ProfileRegistry,
    pub chronicle: WorldChronicle,
    pub plugin_data: BTreeMap<String, BTreeMap<String, String>>,
    last_tick: TickId,
    last_sim_time_sec: Option<f64>,
    last_game_clock_sec: Option<f64>,
    handle_to_seed: BTreeMap<EntityHandle, u64>,
    witness_cooldowns: BTreeMap<(EntityHandle, EntityHandle, InternedId), f64>,
}

fn write_plugin_data_entry(
    plugin_data: &mut BTreeMap<String, BTreeMap<String, String>>,
    plugin_id: &str,
    key: &str,
    value: String,
) -> bool {
    if plugin_id.is_empty()
        || plugin_id.len() > 128
        || key.is_empty()
        || key.len() > 256
        || value.len() > MAX_PLUGIN_COSAVE_VAL_BYTES
    {
        return false;
    }
    if !plugin_data.contains_key(plugin_id) && plugin_data.len() >= MAX_PLUGIN_COSAVE_PLUGINS {
        return false;
    }
    let kv = plugin_data.entry(plugin_id.to_string()).or_default();
    if !kv.contains_key(key) && kv.len() >= MAX_PLUGIN_COSAVE_KEYS {
        return false;
    }
    kv.insert(key.to_string(), value);
    true
}

impl Default for ActorSim {
    fn default() -> Self {
        Self::new(1024)
    }
}

impl ActorSim {
    pub fn new(max_profiles: usize) -> Self {
        Self {
            registry: ProfileRegistry::new(max_profiles),
            chronicle: WorldChronicle::default(),
            plugin_data: BTreeMap::new(),
            last_tick: 0,
            last_sim_time_sec: None,
            last_game_clock_sec: None,
            handle_to_seed: BTreeMap::new(),
            witness_cooldowns: BTreeMap::new(),
        }
    }

    pub fn set_custom_meter(
        &mut self,
        actor_seed: u64,
        canonical_key: &str,
        state: CustomMeterState,
    ) -> InternedId {
        let prof = self.registry.get_or_create_mut(actor_seed, self.last_tick);
        prof.custom_meters
            .insert(canonical_key.to_string(), sanitize_meter_state(state));
        self.registry.register_key(canonical_key)
    }

    pub fn load_from_sidecar(
        &mut self,
        env: &crate::persistence::SidecarEnvelope,
        current_tick: TickId,
    ) {
        self.registry = ProfileRegistry::new(
            env.payload
                .profiles
                .len()
                .clamp(1024, crate::persistence::MAX_SIDECAR_PROFILES),
        );
        for profile in &env.payload.profiles {
            self.registry.insert_loaded(profile.clone(), current_tick);
        }
        self.last_tick = current_tick;
        self.last_sim_time_sec = if env.saved_at_sim_sec.is_finite() {
            Some(env.saved_at_sim_sec)
        } else {
            None
        };
        self.plugin_data = env.payload.plugin_data.clone();
        self.handle_to_seed.clear();
        self.witness_cooldowns.clear();
    }

    pub fn snapshot_read_view(&self) -> CastReadView {
        CastReadView {
            last_tick: self.last_tick,
            last_sim_time_sec: self.last_sim_time_sec,
            registry: self.registry.clone(),
            handle_to_seed: self.handle_to_seed.clone(),
            plugin_data: self.plugin_data.clone(),
        }
    }

    pub fn add_status_tag(
        &mut self,
        actor_seed: u64,
        canonical_tag: &str,
        expires_at_sim_sec: Option<f64>,
    ) -> InternedId {
        let prof = self.registry.get_or_create_mut(actor_seed, self.last_tick);
        prof.status_tags
            .insert(canonical_tag.to_string(), expires_at_sim_sec);
        self.registry.register_key(canonical_tag)
    }

    pub fn remove_status_tag(&mut self, actor_seed: u64, canonical_tag: &str) -> bool {
        self.registry
            .get_mut(actor_seed, self.last_tick)
            .is_some_and(|prof| prof.status_tags.remove(canonical_tag).is_some())
    }

    pub fn set_plugin_data(&mut self, plugin_id: &str, key: &str, value: String) -> bool {
        write_plugin_data_entry(&mut self.plugin_data, plugin_id, key, value)
    }

    pub fn get_plugin_data(&self, plugin_id: &str, key: &str) -> Option<&str> {
        self.plugin_data
            .get(plugin_id)
            .and_then(|kv| kv.get(key))
            .map(String::as_str)
    }

    pub fn actor_seed_for_handle(&self, actor: EntityHandle) -> Option<u64> {
        self.handle_to_seed.get(&actor).copied()
    }

    pub fn promote_actor(
        &mut self,
        actor_seed: u64,
        tier: crate::profile::ActorTier,
        signature: Option<crate::profile::ActorSignature>,
    ) {
        self.registry
            .promote_actor(actor_seed, tier, signature, self.last_tick);
    }

    pub fn set_game_timer(
        &mut self,
        actor_seed: u64,
        key: &str,
        delay_game_sec: f64,
        repeat_interval_sec: Option<f64>,
    ) -> bool {
        if key.is_empty()
            || !delay_game_sec.is_finite()
            || delay_game_sec <= 0.0
            || repeat_interval_sec.is_some_and(|r| !r.is_finite() || r <= 0.0)
        {
            return false;
        }
        let base = self.last_game_clock_sec.unwrap_or(0.0);
        let prof = self.registry.get_or_create_mut(actor_seed, self.last_tick);
        prof.game_timers.insert(
            key.to_string(),
            crate::profile::GameClockTimer {
                expires_at_game_sec: base + delay_game_sec,
                repeat_interval_sec,
            },
        );
        true
    }

    pub fn record_outcome(
        &mut self,
        a: EntityHandle,
        b: EntityHandle,
        familiarity_delta: f32,
        trust_delta: f32,
        grudge_delta: f32,
    ) {
        let (Some(&seed_a), Some(&seed_b)) =
            (self.handle_to_seed.get(&a), self.handle_to_seed.get(&b))
        else {
            return;
        };
        let prof = self.registry.get_or_create_mut(seed_a, self.last_tick);
        let rel = prof.relationships.entry(seed_b).or_default();
        rel.familiarity = (rel.familiarity + familiarity_delta).clamp(0.0, 1.0);
        rel.trust = (rel.trust + trust_delta).clamp(-1.0, 1.0);
        rel.grudge = (rel.grudge + grudge_delta).clamp(0.0, 1.0);
    }

    /// Classify an actor's ambient LOD ring relative to the player's position.
    pub fn classify_lod(player_pos: [f32; 3], actor_pos: [f32; 3]) -> LodRing {
        let dist = Vec3::from_array(player_pos).distance(Vec3::from_array(actor_pos));
        if dist <= 15.0 {
            LodRing::Active
        } else if dist <= 50.0 {
            LodRing::NearAmbient
        } else {
            LodRing::FarAmbient
        }
    }

    /// Run a 1Hz ambient simulation sweep over `world`, updating meters, expiring tags,
    /// firing native witness alerts, and flagging emergency aborts for active scene participants.
    pub fn tick_1hz(
        &mut self,
        world: &WorldSnapshot,
        active_scene_actors: &[EntityHandle],
        active_scene_flag_tag: Option<InternedId>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Vec<SimProposal> {
        let actor_tags: Vec<(EntityHandle, Option<InternedId>)> = active_scene_actors
            .iter()
            .map(|&actor| (actor, active_scene_flag_tag))
            .collect();
        self.tick_1hz_with_actor_tags(world, &actor_tags, out_cmds)
    }

    /// Run a 1Hz ambient simulation sweep where each active scene participant carries
    /// its own scene visibility flag tag, preventing cross-scene witness tag bleed.
    pub fn tick_1hz_with_actor_tags(
        &mut self,
        world: &WorldSnapshot,
        active_actor_tags: &[(EntityHandle, Option<InternedId>)],
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Vec<SimProposal> {
        let now_sec = if world.sim_time_sec.is_finite() {
            world.sim_time_sec
        } else {
            self.last_sim_time_sec.unwrap_or(0.0)
        };
        let dt_sec = match self.last_sim_time_sec {
            Some(prev) => (now_sec - prev).max(0.0) as f32,
            None => 0.0,
        };
        self.last_tick = world.tick;
        self.last_sim_time_sec = Some(now_sec);
        if world.game_clock_sec.is_finite() && world.game_clock_sec > 0.0 {
            self.last_game_clock_sec = Some(world.game_clock_sec);
        }

        self.handle_to_seed.clear();
        let mut proposals = Vec::new();

        for actor in &world.actors {
            self.handle_to_seed.insert(actor.handle, actor.actor_seed);
            let prof = self
                .registry
                .get_or_create_mut(actor.actor_seed, world.tick);
            if actor.stamina_norm.is_finite() {
                prof.stamina = actor.stamina_norm.clamp(0.0, 1.0);
            }

            // Decay/regen custom meters (sanitizing bounds) and expire timed status tags.
            for meter in prof.custom_meters.values_mut() {
                *meter = sanitize_meter_state(*meter);
                if meter.decay_per_sec.abs() > 1e-6 && dt_sec > 0.0 {
                    meter.value = (meter.value - meter.decay_per_sec * dt_sec)
                        .clamp(meter.min, meter.max);
                }
            }
            prof.status_tags
                .retain(|_, exp| exp.is_none_or(|t| now_sec < t));

            if let Some(now_game) = self.last_game_clock_sec {
                let mut fired = Vec::new();
                for (tkey, timer) in &mut prof.game_timers {
                    if timer.expires_at_game_sec <= now_game {
                        fired.push((tkey.clone(), timer.repeat_interval_sec));
                    }
                }
                for (tkey, rep) in fired {
                    proposals.push(SimProposal::GameTimerFired {
                        actor_seed: actor.actor_seed,
                        timer_key: tkey.clone(),
                    });
                    if let Some(interval) = rep {
                        if let Some(t) = prof.game_timers.get_mut(&tkey) {
                            while t.expires_at_game_sec <= now_game {
                                t.expires_at_game_sec += interval;
                            }
                        }
                    } else {
                        prof.game_timers.remove(&tkey);
                    }
                }
            }

            // Emergency interrupt check for any actor currently participating in a scene.
            if active_actor_tags.iter().any(|(h, _)| *h == actor.handle) {
                let reason = if actor.flags.contains(ActorStateFlags::DEAD)
                    || (actor.health_norm.is_finite() && actor.health_norm <= 0.0)
                {
                    Some("actor_dead")
                } else if actor.flags.contains(ActorStateFlags::DOWNED) {
                    Some("actor_downed")
                } else if actor.flags.contains(ActorStateFlags::RAGDOLL) {
                    Some("actor_ragdoll")
                } else if actor.flags.contains(ActorStateFlags::IN_COMBAT) {
                    Some("actor_entered_combat")
                } else {
                    None
                };
                if let Some(r) = reason {
                    proposals.push(SimProposal::EmergencyAbortActor {
                        actor: actor.handle,
                        reason: r.to_string(),
                    });
                }
            }
        }

        // Also report emergency aborts for active scene actors missing/despawned from world.actors.
        for &(scene_actor, _) in active_actor_tags {
            if !self.handle_to_seed.contains_key(&scene_actor) {
                proposals.push(SimProposal::EmergencyAbortActor {
                    actor: scene_actor,
                    reason: "actor_despawned".to_string(),
                });
            }
        }

        // Prune expired witness cooldowns and emit filtered native-first witness alerts.
        self.witness_cooldowns.retain(|_, until| now_sec < *until);
        for w in &world.witnesses {
            if !w.line_of_sight
                || !w.distance_m.is_finite()
                || w.distance_m < 0.0
                || w.distance_m > 30.0
            {
                continue;
            }
            if w.witness == w.subject || active_actor_tags.iter().any(|(h, _)| *h == w.witness) {
                continue;
            }
            let Some(tag) = active_actor_tags
                .iter()
                .find(|(h, _)| *h == w.subject)
                .and_then(|(_, tag)| *tag)
            else {
                continue;
            };
            let witness_invalid = world
                .actors
                .iter()
                .find(|a| a.handle == w.witness)
                .is_none_or(|a| {
                    a.flags.intersects(
                        ActorStateFlags::DEAD
                            | ActorStateFlags::DOWNED
                            | ActorStateFlags::RAGDOLL
                            | ActorStateFlags::IS_PLAYER,
                    )
                });
            if witness_invalid {
                continue;
            }
            let cd_key = (w.witness, w.subject, tag);
            if self
                .witness_cooldowns
                .get(&cd_key)
                .is_some_and(|&until| now_sec < until)
            {
                continue;
            }
            self.witness_cooldowns
                .insert(cd_key, now_sec + WITNESS_COOLDOWN_SEC);

            out_cmds.push(SceneCommand::TriggerNativeWitnessAlert {
                witness: w.witness,
                subject: w.subject,
                tag,
            });
            proposals.push(SimProposal::WitnessReported {
                witness: w.witness,
                subject: w.subject,
                tag,
            });

            if let Some(subj) = world.actors.iter().find(|a| a.handle == w.subject) {
                let is_masked = subj.flags.contains(ActorStateFlags::MASKED)
                    || subj.wearables.contains(WearableFlags::MASK);
                let has_hat_or_glasses = subj
                    .wearables
                    .intersects(WearableFlags::HAT | WearableFlags::GLASSES);
                let heat = if is_masked {
                    0.35
                } else if has_hat_or_glasses {
                    0.45
                } else {
                    0.65
                };
                let region_key = if world.venue_tag == 0 {
                    "active_district".to_string()
                } else {
                    format!("region:{:016x}", world.venue_tag)
                };
                self.chronicle.record_witnessed_event(
                    &region_key,
                    subj.actor_seed,
                    is_masked,
                    "witness_alert",
                    heat,
                    now_sec,
                    300.0,
                );
            }
        }

        self.chronicle.propagate_and_decay(now_sec, dt_sec);
        proposals
    }
}

/// Read-only snapshot of `ActorSim` state published for lock-free main-tick `ActorContextView` queries.
#[derive(Debug, Clone, Default)]
pub struct CastReadView {
    last_tick: TickId,
    last_sim_time_sec: Option<f64>,
    registry: ProfileRegistry,
    handle_to_seed: BTreeMap<EntityHandle, u64>,
    plugin_data: BTreeMap<String, BTreeMap<String, String>>,
}

impl CastReadView {
    pub fn core_meters_for_handle(&self, actor: EntityHandle) -> Option<[f32; 3]> {
        let &seed = self.handle_to_seed.get(&actor)?;
        let prof = self.registry.get(seed)?;
        Some([prof.comfort, prof.stress, prof.engagement])
    }

    pub fn custom_meters_for_handle(&self, actor: EntityHandle) -> Vec<(InternedId, f32)> {
        let Some(&seed) = self.handle_to_seed.get(&actor) else {
            return Vec::new();
        };
        let Some(prof) = self.registry.get(seed) else {
            return Vec::new();
        };
        prof.custom_meters
            .iter()
            .map(|(k, m)| (hash_canonical_str(k), m.value))
            .collect()
    }

    pub fn plugin_data(&self) -> &BTreeMap<String, BTreeMap<String, String>> {
        &self.plugin_data
    }

    pub fn registry(&self) -> &ProfileRegistry {
        &self.registry
    }

    pub fn actor_seed_for_handle(&self, actor: EntityHandle) -> Option<u64> {
        self.handle_to_seed.get(&actor).copied()
    }

    pub fn bind_handle_seed(&mut self, actor: EntityHandle, actor_seed: u64) {
        if actor.is_valid() {
            self.handle_to_seed.insert(actor, actor_seed);
        }
    }

    pub fn apply_custom_meter(
        &mut self,
        actor_seed: u64,
        canonical_key: &str,
        state: CustomMeterState,
    ) -> InternedId {
        let prof = self.registry.get_or_create_mut(actor_seed, self.last_tick);
        prof.custom_meters
            .insert(canonical_key.to_string(), sanitize_meter_state(state));
        self.registry.register_key(canonical_key)
    }

    pub fn apply_add_status_tag(
        &mut self,
        actor_seed: u64,
        canonical_tag: &str,
        expires_at_sim_sec: Option<f64>,
    ) -> InternedId {
        let prof = self.registry.get_or_create_mut(actor_seed, self.last_tick);
        prof.status_tags
            .insert(canonical_tag.to_string(), expires_at_sim_sec);
        self.registry.register_key(canonical_tag)
    }

    pub fn apply_remove_status_tag(&mut self, actor_seed: u64, canonical_tag: &str) -> bool {
        self.registry
            .get_mut(actor_seed, self.last_tick)
            .is_some_and(|prof| prof.status_tags.remove(canonical_tag).is_some())
    }

    pub fn apply_set_plugin_data(&mut self, plugin_id: &str, key: &str, value: String) -> bool {
        write_plugin_data_entry(&mut self.plugin_data, plugin_id, key, value)
    }

    pub fn apply_promote_actor(
        &mut self,
        actor_seed: u64,
        tier: ActorTier,
        signature: Option<ActorSignature>,
    ) {
        self.registry
            .promote_actor(actor_seed, tier, signature, self.last_tick);
    }
}

fn query_core_meter(
    registry: &ProfileRegistry,
    handle_to_seed: &BTreeMap<EntityHandle, u64>,
    actor: EntityHandle,
    meter: CoreMeter,
) -> Option<f32> {
    let &seed = handle_to_seed.get(&actor)?;
    let prof = registry.get(seed)?;
    Some(match meter {
        CoreMeter::Stamina => prof.stamina,
        CoreMeter::Comfort => prof.comfort,
        CoreMeter::Stress => prof.stress,
        CoreMeter::Engagement => prof.engagement,
    })
}

fn query_custom_meter(
    registry: &ProfileRegistry,
    handle_to_seed: &BTreeMap<EntityHandle, u64>,
    actor: EntityHandle,
    key: InternedId,
) -> Option<f32> {
    let &seed = handle_to_seed.get(&actor)?;
    let prof = registry.get(seed)?;
    let canonical = registry.resolve_key(key)?;
    prof.custom_meters.get(canonical).map(|m| m.value)
}

fn query_has_status_tag(
    registry: &ProfileRegistry,
    handle_to_seed: &BTreeMap<EntityHandle, u64>,
    last_sim_time_sec: Option<f64>,
    actor: EntityHandle,
    tag: InternedId,
) -> bool {
    let Some(&seed) = handle_to_seed.get(&actor) else {
        return false;
    };
    let Some(prof) = registry.get(seed) else {
        return false;
    };
    let Some(canonical) = registry.resolve_key(tag) else {
        return false;
    };
    match prof.status_tags.get(canonical) {
        Some(Some(exp)) => last_sim_time_sec.is_none_or(|now| now < *exp),
        Some(None) => true,
        None => false,
    }
}

fn query_relationship(
    registry: &ProfileRegistry,
    handle_to_seed: &BTreeMap<EntityHandle, u64>,
    a: EntityHandle,
    b: EntityHandle,
    metric: RelMetric,
) -> f32 {
    let (Some(&seed_a), Some(&seed_b)) = (handle_to_seed.get(&a), handle_to_seed.get(&b)) else {
        return 0.0;
    };
    let Some(rel) = registry.get(seed_a).and_then(|p| p.relationships.get(&seed_b)) else {
        return 0.0;
    };
    match metric {
        RelMetric::Familiarity => rel.familiarity,
        RelMetric::Trust => rel.trust,
        RelMetric::Grudge => rel.grudge,
    }
}

fn query_willingness(
    registry: &ProfileRegistry,
    handle_to_seed: &BTreeMap<EntityHandle, u64>,
    actor: EntityHandle,
    partners: &[EntityHandle],
) -> WillingnessResult {
    let Some(&seed) = handle_to_seed.get(&actor) else {
        return WillingnessResult {
            accepted: false,
            score: 0.0,
            reason_tag: hash_canonical_str("reason:unknown_actor"),
        };
    };
    let Some(prof) = registry.get(seed) else {
        return WillingnessResult {
            accepted: false,
            score: 0.0,
            reason_tag: hash_canonical_str("reason:no_profile"),
        };
    };

    let avg_trust = if partners.is_empty() {
        0.0
    } else {
        let sum: f32 = partners
            .iter()
            .map(|&p| query_relationship(registry, handle_to_seed, actor, p, RelMetric::Trust))
            .sum();
        sum / (partners.len() as f32)
    };
    let max_grudge = partners
        .iter()
        .map(|&p| query_relationship(registry, handle_to_seed, actor, p, RelMetric::Grudge))
        .fold(0.0f32, f32::max);

    let score =
        (0.45 + prof.comfort * 0.3 + avg_trust * 0.35 - prof.stress * 0.3 - max_grudge * 0.6)
            .clamp(0.0, 1.0);
    let accepted = score >= 0.4 && max_grudge < 0.75;
    let reason_tag = if accepted {
        hash_canonical_str("reason:accepted")
    } else if max_grudge >= 0.75 {
        hash_canonical_str("reason:high_grudge")
    } else {
        hash_canonical_str("reason:low_willingness")
    };

    WillingnessResult {
        accepted,
        score,
        reason_tag,
    }
}

impl ActorContextView for CastReadView {
    fn tick(&self) -> TickId {
        self.last_tick
    }

    fn core_meter(&self, actor: EntityHandle, meter: CoreMeter) -> Option<f32> {
        query_core_meter(&self.registry, &self.handle_to_seed, actor, meter)
    }

    fn custom_meter(&self, actor: EntityHandle, key: InternedId) -> Option<f32> {
        query_custom_meter(&self.registry, &self.handle_to_seed, actor, key)
    }

    fn has_status_tag(&self, actor: EntityHandle, tag: InternedId) -> bool {
        query_has_status_tag(
            &self.registry,
            &self.handle_to_seed,
            self.last_sim_time_sec,
            actor,
            tag,
        )
    }

    fn relationship(&self, a: EntityHandle, b: EntityHandle, metric: RelMetric) -> f32 {
        query_relationship(&self.registry, &self.handle_to_seed, a, b, metric)
    }

    fn evaluate_willingness(
        &self,
        actor: EntityHandle,
        partners: &[EntityHandle],
        _scene_tags: &[InternedId],
    ) -> WillingnessResult {
        query_willingness(&self.registry, &self.handle_to_seed, actor, partners)
    }
}

impl ActorContextView for ActorSim {
    fn tick(&self) -> TickId {
        self.last_tick
    }

    fn core_meter(&self, actor: EntityHandle, meter: CoreMeter) -> Option<f32> {
        query_core_meter(&self.registry, &self.handle_to_seed, actor, meter)
    }

    fn custom_meter(&self, actor: EntityHandle, key: InternedId) -> Option<f32> {
        query_custom_meter(&self.registry, &self.handle_to_seed, actor, key)
    }

    fn has_status_tag(&self, actor: EntityHandle, tag: InternedId) -> bool {
        query_has_status_tag(
            &self.registry,
            &self.handle_to_seed,
            self.last_sim_time_sec,
            actor,
            tag,
        )
    }

    fn relationship(&self, a: EntityHandle, b: EntityHandle, metric: RelMetric) -> f32 {
        query_relationship(&self.registry, &self.handle_to_seed, a, b, metric)
    }

    fn evaluate_willingness(
        &self,
        actor: EntityHandle,
        partners: &[EntityHandle],
        _scene_tags: &[InternedId],
    ) -> WillingnessResult {
        query_willingness(&self.registry, &self.handle_to_seed, actor, partners)
    }
}
