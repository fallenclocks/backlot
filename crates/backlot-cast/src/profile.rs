use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{hash_canonical_str, InternedId, TickId};
use serde::{Deserialize, Serialize};

const KEY_INTERN_PRUNE_THRESHOLD: usize = 2048;

fn sanitize_unit(v: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        default
    }
}

fn sanitize_signed_unit(v: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-1.0, 1.0)
    } else {
        default
    }
}

fn sanitize_loaded_meter(mut state: CustomMeterState) -> CustomMeterState {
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

/// Deterministic SplitMix64 helper for seeding NPC personality traits from `actor_seed`.
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e3779b97f4a7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

fn seed_to_unit_f32(seed: u64, salt: u64) -> f32 {
    let bits = splitmix64(seed ^ salt) >> 40; // 24-bit mantissa precision
    (bits as f32) / ((1u32 << 24) as f32)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PersonalityTraits {
    pub boldness: f32,
    pub sociability: f32,
    pub volatility: f32,
}

impl PersonalityTraits {
    pub fn from_seed(actor_seed: u64) -> Self {
        Self {
            boldness: seed_to_unit_f32(actor_seed, 0xA11CE),
            sociability: seed_to_unit_f32(actor_seed, 0xB0B00),
            volatility: seed_to_unit_f32(actor_seed, 0xC0FFEE),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CustomMeterState {
    pub value: f32,
    #[serde(default)]
    pub decay_per_sec: f32,
    #[serde(default)]
    pub min: f32,
    #[serde(default = "default_max")]
    pub max: f32,
}

fn default_max() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct RelationshipMemory {
    pub familiarity: f32,
    pub trust: f32,
    pub grudge: f32,
}

/// 3-tier actor identity model:
/// - `Ephemeral`: transient crowd peds (never persisted to sidecars, evicted first).
/// - `Promoted`: remembered NPCs persisted to sidecars with an `ActorSignature`.
/// - `Vip`: pinned companions/story NPCs exempt from LRU eviction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorTier {
    Ephemeral,
    #[default]
    Promoted,
    Vip,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ActorSignature {
    pub archetype_hash: u64,
    pub skeleton_hash: u64,
    pub outfit_hash: u64,
    pub wearables_bits: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

/// Persistent in-game clock timer that survives save/load and advances across time-skips.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GameClockTimer {
    pub expires_at_game_sec: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_interval_sec: Option<f64>,
}

/// Persistent NPC profile stored in the bounded LRU registry and serialized to JSON sidecars.
/// Custom meters and status tags serialize by canonical UTF-8 key (never raw interned integers).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorProfile {
    pub actor_seed: u64,
    pub personality: PersonalityTraits,
    #[serde(default = "default_promoted_tier")]
    pub tier: ActorTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<ActorSignature>,
    /// Pre-override appearance signature preserved across outfit changes for DynamicAlias rebinding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_signature: Option<ActorSignature>,
    #[serde(default = "default_one")]
    pub stamina: f32,
    #[serde(default = "default_half")]
    pub comfort: f32,
    #[serde(default)]
    pub stress: f32,
    #[serde(default = "default_half")]
    pub engagement: f32,
    #[serde(default)]
    pub custom_meters: BTreeMap<String, CustomMeterState>,
    /// Canonical tag name -> optional expiry simulation timestamp (`None` = permanent).
    #[serde(default)]
    pub status_tags: BTreeMap<String, Option<f64>>,
    /// In-game clock timers keyed by canonical timer name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub game_timers: BTreeMap<String, GameClockTimer>,
    /// Partner `actor_seed` -> pairwise relationship memory.
    #[serde(default)]
    pub relationships: BTreeMap<u64, RelationshipMemory>,
    #[serde(skip)]
    pub last_touched_tick: TickId,
}

fn default_promoted_tier() -> ActorTier {
    ActorTier::Promoted
}
fn default_one() -> f32 {
    1.0
}
fn default_half() -> f32 {
    0.5
}

impl ActorProfile {
    pub fn new(actor_seed: u64, tick: TickId) -> Self {
        Self {
            actor_seed,
            personality: PersonalityTraits::from_seed(actor_seed),
            tier: ActorTier::Promoted,
            signature: None,
            base_signature: None,
            stamina: 1.0,
            comfort: 0.6,
            stress: 0.1,
            engagement: 0.5,
            custom_meters: BTreeMap::new(),
            status_tags: BTreeMap::new(),
            game_timers: BTreeMap::new(),
            relationships: BTreeMap::new(),
            last_touched_tick: tick,
        }
    }
}

/// Bounded deterministic LRU registry of NPC profiles.
#[derive(Debug, Clone)]
pub struct ProfileRegistry {
    max_profiles: usize,
    profiles: BTreeMap<u64, ActorProfile>,
    /// Host-side hash -> canonical key lookup so `ActorContextView` can query by `InternedId`.
    key_intern_table: BTreeMap<InternedId, String>,
}

impl Default for ProfileRegistry {
    fn default() -> Self {
        Self::new(1024)
    }
}

impl ProfileRegistry {
    pub fn new(max_profiles: usize) -> Self {
        Self {
            max_profiles: max_profiles.max(1),
            profiles: BTreeMap::new(),
            key_intern_table: BTreeMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.profiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }

    pub fn register_key(&mut self, canonical_key: &str) -> InternedId {
        let id = hash_canonical_str(canonical_key);
        self.key_intern_table
            .entry(id)
            .or_insert_with(|| canonical_key.to_string());
        id
    }

    pub fn resolve_key(&self, id: InternedId) -> Option<&str> {
        self.key_intern_table.get(&id).map(String::as_str)
    }

    pub fn get(&self, actor_seed: u64) -> Option<&ActorProfile> {
        self.profiles.get(&actor_seed)
    }

    pub fn get_mut(&mut self, actor_seed: u64, tick: TickId) -> Option<&mut ActorProfile> {
        let prof = self.profiles.get_mut(&actor_seed)?;
        prof.last_touched_tick = tick;
        Some(prof)
    }

    pub fn get_or_create_mut(&mut self, actor_seed: u64, tick: TickId) -> &mut ActorProfile {
        if !self.profiles.contains_key(&actor_seed) {
            self.evict_if_full();
            self.profiles
                .insert(actor_seed, ActorProfile::new(actor_seed, tick));
        }
        let prof = self.profiles.get_mut(&actor_seed).expect("just inserted");
        prof.last_touched_tick = tick;
        prof
    }

    pub fn get_or_create_ephemeral_mut(
        &mut self,
        actor_seed: u64,
        tick: TickId,
    ) -> &mut ActorProfile {
        if !self.profiles.contains_key(&actor_seed) {
            self.evict_if_full();
            let mut p = ActorProfile::new(actor_seed, tick);
            p.tier = ActorTier::Ephemeral;
            self.profiles.insert(actor_seed, p);
        }
        let prof = self.profiles.get_mut(&actor_seed).expect("just inserted");
        prof.last_touched_tick = tick;
        prof
    }

    pub fn promote_actor(
        &mut self,
        actor_seed: u64,
        tier: ActorTier,
        signature: Option<ActorSignature>,
        tick: TickId,
    ) {
        let prof = self.get_or_create_mut(actor_seed, tick);
        prof.tier = tier;
        if let Some(sig) = signature {
            if prof.base_signature.is_none() {
                prof.base_signature = Some(sig.clone());
            }
            prof.signature = Some(sig);
        }
    }

    pub fn find_by_signature(&self, sig: &ActorSignature) -> Option<u64> {
        let sig_matches = |s: &ActorSignature| {
            s.archetype_hash == sig.archetype_hash
                && s.skeleton_hash == sig.skeleton_hash
                && s.outfit_hash == sig.outfit_hash
        };
        if let Some(p) = self
            .profiles
            .values()
            .find(|p| p.signature.as_ref().is_some_and(sig_matches))
        {
            return Some(p.actor_seed);
        }
        self.profiles
            .values()
            .find(|p| p.base_signature.as_ref().is_some_and(sig_matches))
            .map(|p| p.actor_seed)
    }

    /// Match a signature against `base_signature` or current `signature` tolerating outfit changes
    /// (matching `archetype_hash` and `skeleton_hash`).
    pub fn find_by_base_archetype_and_skeleton(&self, sig: &ActorSignature) -> Option<u64> {
        let loose_matches = |s: &ActorSignature| {
            s.archetype_hash == sig.archetype_hash
                && (sig.skeleton_hash == 0 || s.skeleton_hash == sig.skeleton_hash)
        };
        self.profiles
            .values()
            .find(|p| {
                p.base_signature.as_ref().is_some_and(loose_matches)
                    || p.signature.as_ref().is_some_and(loose_matches)
            })
            .map(|p| p.actor_seed)
    }

    pub fn insert_loaded(&mut self, mut profile: ActorProfile, tick: TickId) {
        if !self.profiles.contains_key(&profile.actor_seed) {
            self.evict_if_full();
        }
        profile.personality.boldness = sanitize_unit(profile.personality.boldness, 0.5);
        profile.personality.sociability = sanitize_unit(profile.personality.sociability, 0.5);
        profile.personality.volatility = sanitize_unit(profile.personality.volatility, 0.5);
        profile.stamina = sanitize_unit(profile.stamina, 1.0);
        profile.comfort = sanitize_unit(profile.comfort, 0.5);
        profile.stress = sanitize_unit(profile.stress, 0.0);
        profile.engagement = sanitize_unit(profile.engagement, 0.5);
        for meter in profile.custom_meters.values_mut() {
            *meter = sanitize_loaded_meter(*meter);
        }
        profile
            .status_tags
            .retain(|_, exp| exp.is_none_or(|t| t.is_finite()));
        for rel in profile.relationships.values_mut() {
            rel.familiarity = sanitize_unit(rel.familiarity, 0.0);
            rel.trust = sanitize_signed_unit(rel.trust, 0.0);
            rel.grudge = sanitize_unit(rel.grudge, 0.0);
        }

        profile.last_touched_tick = tick;
        for k in profile.custom_meters.keys() {
            self.key_intern_table
                .entry(hash_canonical_str(k))
                .or_insert_with(|| k.clone());
        }
        for k in profile.status_tags.keys() {
            self.key_intern_table
                .entry(hash_canonical_str(k))
                .or_insert_with(|| k.clone());
        }
        self.profiles.insert(profile.actor_seed, profile);
    }

    pub fn values(&self) -> impl Iterator<Item = &ActorProfile> {
        self.profiles.values()
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut ActorProfile> {
        self.profiles.values_mut()
    }

    pub fn interned_key_count(&self) -> usize {
        self.key_intern_table.len()
    }

    /// Remove keys from `key_intern_table` that are no longer referenced by any stored profile.
    pub fn prune_unused_keys(&mut self) {
        let mut active_ids = BTreeSet::new();
        for profile in self.profiles.values() {
            for k in profile.custom_meters.keys() {
                active_ids.insert(hash_canonical_str(k));
            }
            for k in profile.status_tags.keys() {
                active_ids.insert(hash_canonical_str(k));
            }
        }
        self.key_intern_table
            .retain(|id, _| active_ids.contains(id));
    }

    fn evict_if_full(&mut self) {
        let mut evicted = false;
        while self.profiles.len() >= self.max_profiles {
            // Deterministic 3-tier LRU eviction: Ephemeral before Promoted, never evict Vip.
            if let Some((&oldest_seed, _)) = self
                .profiles
                .iter()
                .filter(|(_, p)| p.tier != ActorTier::Vip)
                .min_by_key(|(seed, p)| {
                    let tier_rank = match p.tier {
                        ActorTier::Ephemeral => 0u8,
                        ActorTier::Promoted => 1u8,
                        ActorTier::Vip => 2u8,
                    };
                    (tier_rank, p.last_touched_tick, **seed)
                })
            {
                self.profiles.remove(&oldest_seed);
                evicted = true;
            } else {
                break;
            }
        }
        if evicted && self.key_intern_table.len() > KEY_INTERN_PRUNE_THRESHOLD {
            self.prune_unused_keys();
        }
    }
}
