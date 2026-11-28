use std::collections::BTreeMap;

use backlot_bridge::{hash_canonical_str, InternedId, TickId};
use serde::{Deserialize, Serialize};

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

/// Persistent NPC profile stored in the bounded LRU registry and serialized to JSON sidecars.
/// Custom meters and status tags serialize by canonical UTF-8 key (never raw interned integers).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorProfile {
    pub actor_seed: u64,
    pub personality: PersonalityTraits,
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
    /// Partner `actor_seed` -> pairwise relationship memory.
    #[serde(default)]
    pub relationships: BTreeMap<u64, RelationshipMemory>,
    #[serde(skip)]
    pub last_touched_tick: TickId,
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
            stamina: 1.0,
            comfort: 0.6,
            stress: 0.1,
            engagement: 0.5,
            custom_meters: BTreeMap::new(),
            status_tags: BTreeMap::new(),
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

    pub fn insert_loaded(&mut self, mut profile: ActorProfile, tick: TickId) {
        if !self.profiles.contains_key(&profile.actor_seed) {
            self.evict_if_full();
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

    fn evict_if_full(&mut self) {
        while self.profiles.len() >= self.max_profiles {
            // Deterministic LRU eviction: oldest `last_touched_tick`, tie-broken by lowest `actor_seed`.
            if let Some((&oldest_seed, _)) = self
                .profiles
                .iter()
                .min_by_key(|(seed, p)| (p.last_touched_tick, **seed))
            {
                self.profiles.remove(&oldest_seed);
            } else {
                break;
            }
        }
    }
}
