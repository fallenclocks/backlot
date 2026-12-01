use std::collections::BTreeMap;

use backlot_bridge::hash_canonical_str;
use serde::{Deserialize, Serialize};

use crate::spatial::AudioBus;

fn default_one_f32() -> f32 {
    1.0
}

/// Declarative sound/voice replacement rule (`[[audio_overrides]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioOverrideSpec {
    pub id: String,
    #[serde(default)]
    pub target_sound_set: Option<String>,
    pub target_sound_name: String,
    pub replacement_paths: Vec<String>,
    #[serde(default = "default_one_f32")]
    pub chance: f32,
    #[serde(default = "default_one_f32")]
    pub volume_scale: f32,
    #[serde(default = "default_one_f32")]
    pub pitch_scale: f32,
    #[serde(default)]
    pub bus: AudioBus,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub enable_lipsync: bool,
}

/// Resolved audio override match for a sound trigger event.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedAudioOverride {
    pub owner_pack: String,
    pub rule_id: String,
    pub replacement_path: String,
    pub volume_scale: f32,
    pub pitch_scale: f32,
    pub bus: AudioBus,
    pub subtitle: Option<String>,
    pub enable_lipsync: bool,
}

#[derive(Debug, Clone)]
struct IndexedAudioOverride {
    owner_pack: String,
    order_index: usize,
    spec: AudioOverrideSpec,
}

/// Registry resolving native sound events against pack `[[audio_overrides]]` rules.
#[derive(Debug, Clone, Default)]
pub struct AudioOverrideRegistry {
    by_sound_hash: BTreeMap<u64, Vec<IndexedAudioOverride>>,
}

impl AudioOverrideRegistry {
    /// Index `[[audio_overrides]]` across loaded packs (later packs override earlier ones cleanly).
    pub fn from_pack_rules<'a>(
        pack_rules: impl IntoIterator<Item = (&'a str, &'a [AudioOverrideSpec])>,
    ) -> Self {
        let mut by_sound_hash: BTreeMap<u64, Vec<IndexedAudioOverride>> = BTreeMap::new();
        let mut seq = 0usize;
        for (pack_id, rules) in pack_rules {
            for rule in rules {
                let key = hash_canonical_str(&rule.target_sound_name);
                by_sound_hash
                    .entry(key)
                    .or_default()
                    .push(IndexedAudioOverride {
                        owner_pack: pack_id.to_string(),
                        order_index: seq,
                        spec: rule.clone(),
                    });
                seq += 1;
            }
        }
        Self { by_sound_hash }
    }

    pub fn rule_count(&self) -> usize {
        self.by_sound_hash.values().map(Vec::len).sum()
    }

    /// Deterministically resolve an audio replacement for `(sound_name, sound_set, seed)`.
    pub fn resolve(
        &self,
        sound_name: &str,
        sound_set: Option<&str>,
        seed: u64,
    ) -> Option<ResolvedAudioOverride> {
        let key = hash_canonical_str(sound_name);
        let candidates = self.by_sound_hash.get(&key)?;
        let matching = candidates
            .iter()
            .filter(|c| match (&c.spec.target_sound_set, sound_set) {
                (None, _) => true,
                (Some(expected), Some(actual)) => expected.eq_ignore_ascii_case(actual),
                (Some(_), None) => false,
            })
            .max_by_key(|c| c.order_index)?;

        if matching.spec.replacement_paths.is_empty() || matching.spec.chance <= 0.0 {
            return None;
        }
        // SplitMix64 style deterministic roll from (seed ^ rule id hash).
        let mixed = seed
            .wrapping_add(hash_canonical_str(&matching.spec.id))
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let roll = ((mixed >> 40) as f32) / 16_777_216.0;
        if matching.spec.chance < 1.0 && roll > matching.spec.chance {
            return None;
        }
        let path_idx = (mixed as usize) % matching.spec.replacement_paths.len();
        Some(ResolvedAudioOverride {
            owner_pack: matching.owner_pack.clone(),
            rule_id: matching.spec.id.clone(),
            replacement_path: matching.spec.replacement_paths[path_idx].clone(),
            volume_scale: matching.spec.volume_scale,
            pitch_scale: matching.spec.pitch_scale,
            bus: matching.spec.bus,
            subtitle: matching.spec.subtitle.clone(),
            enable_lipsync: matching.spec.enable_lipsync,
        })
    }
}
