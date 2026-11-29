use backlot_bridge::{
    hash_canonical_str, joaat, ActorSnapshot, ActorStateFlags, EntityHandle, WearableFlags,
    WorldSnapshot,
};

use crate::{
    manifest::{DistributionRuleSpec, DistributionTargetKind},
    snapshot::ManifestSnapshot,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityTagProvenance {
    pub tag: String,
    pub pack_id: String,
    pub rule_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectiveEntityTags {
    pub actor: EntityHandle,
    pub tags: Vec<EntityTagProvenance>,
}

impl EffectiveEntityTags {
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.tag == tag)
    }

    fn push_unique(&mut self, tag: String, pack_id: String, rule_id: String) {
        if !self
            .tags
            .iter()
            .any(|t| t.tag == tag && t.pack_id == pack_id && t.rule_id == rule_id)
        {
            self.tags.push(EntityTagProvenance {
                tag,
                pack_id,
                rule_id,
            });
        }
    }
}

pub fn parse_actor_flag(name: &str) -> Option<ActorStateFlags> {
    match name.trim().to_ascii_lowercase().as_str() {
        "player" | "is_player" => Some(ActorStateFlags::IS_PLAYER),
        "in_combat" => Some(ActorStateFlags::IN_COMBAT),
        "ragdoll" => Some(ActorStateFlags::RAGDOLL),
        "in_vehicle" => Some(ActorStateFlags::IN_VEHICLE),
        "dead" => Some(ActorStateFlags::DEAD),
        "downed" => Some(ActorStateFlags::DOWNED),
        "masked" => Some(ActorStateFlags::MASKED),
        _ => None,
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn deterministic_roll(seed: u64, salt: u64) -> f32 {
    let h = splitmix64(seed ^ salt);
    ((h >> 40) as f32) / ((1u32 << 24) as f32)
}

fn matches_archetype(patterns: &[String], archetype_hash: u64) -> bool {
    if patterns.is_empty() {
        return true;
    }
    for pat in patterns {
        let p = pat.trim();
        if p == "*" {
            return true;
        }
        if let Some(hex) = p.strip_prefix("0x").or_else(|| p.strip_prefix("0X")) {
            if let Ok(v) = u64::from_str_radix(hex, 16) {
                if v == archetype_hash {
                    return true;
                }
            }
            continue;
        }
        if hash_canonical_str(p) == archetype_hash || (joaat(p) as u64) == archetype_hash {
            return true;
        }
    }
    false
}

fn matches_flag_predicates(preds: &[String], flags: ActorStateFlags) -> bool {
    for raw in preds {
        let s = raw.trim();
        let (negated, name) = match s.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let Some(bit) = parse_actor_flag(name) else {
            return false;
        };
        let is_set = flags.contains(bit);
        if negated == is_set {
            return false;
        }
    }
    true
}

fn matches_wearable_predicates(preds: &[String], wearables: WearableFlags) -> bool {
    for raw in preds {
        let s = raw.trim();
        let (negated, name) = match s.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let Some(bit) = WearableFlags::from_canonical_name(name) else {
            return false;
        };
        let is_set = wearables.contains(bit);
        if negated == is_set {
            return false;
        }
    }
    true
}

fn matches_regions(regions: &[String], venue_tag: u64) -> bool {
    if regions.is_empty() {
        return true;
    }
    if venue_tag == 0 {
        return false;
    }
    let hex_tag = format!("region:{venue_tag:016x}");
    regions
        .iter()
        .any(|r| r == &hex_tag || hash_canonical_str(r) == venue_tag || (joaat(r) as u64) == venue_tag)
}

fn rule_matches_actor(
    rule: &DistributionRuleSpec,
    pack_id: &str,
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
) -> bool {
    if rule.target_kind != DistributionTargetKind::Actor {
        return false;
    }
    if !matches_archetype(&rule.match_archetypes, actor.archetype_hash) {
        return false;
    }
    if !matches_flag_predicates(&rule.match_flags, actor.flags) {
        return false;
    }
    if !matches_wearable_predicates(&rule.match_wearables, actor.wearables) {
        return false;
    }
    if !matches_regions(&rule.match_regions, world.venue_tag) {
        return false;
    }
    if rule.chance <= 0.0 {
        return false;
    }
    if rule.chance < 1.0 {
        let salt = hash_canonical_str(&format!("{pack_id}:{}", rule.id));
        if deterministic_roll(actor.actor_seed, salt) > rule.chance {
            return false;
        }
    }
    true
}

/// Evaluate all built-in RAGE 9 semantic tags (`wearable:*`, `bolo:*`) and `[[distributions]]`
/// rules for `actor`, preserving exact `(pack_id, rule_id)` provenance for diagnostics.
pub fn evaluate_actor_distributions(
    snapshot: &ManifestSnapshot,
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
) -> EffectiveEntityTags {
    let mut out = EffectiveEntityTags {
        actor: actor.handle,
        tags: Vec::new(),
    };

    const WEARABLE_NAMES: &[(WearableFlags, &str)] = &[
        (WearableFlags::HAT, "wearable:hat"),
        (WearableFlags::GLASSES, "wearable:glasses"),
        (WearableFlags::MASK, "wearable:mask"),
        (WearableFlags::JACKET, "wearable:jacket"),
        (WearableFlags::GLOVES, "wearable:gloves"),
        (WearableFlags::BAG, "wearable:bag"),
        (WearableFlags::EXPOSED_TORSO, "wearable:exposed_torso"),
        (WearableFlags::EXPOSED_LOWER, "wearable:exposed_lower"),
        (WearableFlags::UNIFORM, "wearable:uniform"),
    ];
    for &(bit, tag) in WEARABLE_NAMES {
        if actor.wearables.contains(bit) {
            out.push_unique(
                tag.to_string(),
                "rage9.native".to_string(),
                "wearables".to_string(),
            );
        }
    }

    if world.police_bolo.active && actor.flags.contains(ActorStateFlags::IS_PLAYER) {
        let score = world
            .police_bolo
            .compute_recognition_match(actor.wearables, actor.outfit_hash);
        let bolo_tag = if score >= 0.6 {
            "bolo:recognized"
        } else {
            "bolo:disguise_reduced"
        };
        out.push_unique(
            bolo_tag.to_string(),
            "rage9.native".to_string(),
            "police_bolo".to_string(),
        );
    }

    for (pack_id, rule) in &snapshot.distributions {
        if rule_matches_actor(rule, pack_id, world, actor) {
            for tag in &rule.add_tags {
                out.push_unique(tag.clone(), pack_id.clone(), rule.id.clone());
            }
        }
    }

    out
}
