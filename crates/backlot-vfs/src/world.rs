use std::collections::BTreeMap;

use backlot_bridge::hash_canonical_str;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_one_f32() -> f32 {
    1.0
}

fn default_unit_scale() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

/// Declarative interior/MLO mount & `.occl` occlusion carve-out specification (`[[mlo_carve_outs]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MloCarveOutSpec {
    pub id: String,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    #[serde(default)]
    pub ymap_paths: Vec<String>,
    #[serde(default)]
    pub ytyp_paths: Vec<String>,
    #[serde(default)]
    pub ybn_paths: Vec<String>,
    #[serde(default = "default_true")]
    pub carve_occlusion_boxes: bool,
    #[serde(default)]
    pub interior_name: Option<String>,
}

/// Axis-aligned occlusion box parsed from a RAGE `.occl`/`.ymap` occlusion volume list.
#[derive(Debug, Clone, PartialEq)]
pub struct OcclusionBox {
    pub name: Option<String>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

fn aabb_overlaps(a_min: [f32; 3], a_max: [f32; 3], b_min: [f32; 3], b_max: [f32; 3]) -> bool {
    a_min[0] <= b_max[0]
        && a_max[0] >= b_min[0]
        && a_min[1] <= b_max[1]
        && a_max[1] >= b_min[1]
        && a_min[2] <= b_max[2]
        && a_max[2] >= b_min[2]
}

/// Strip vanilla occlusion volumes overlapping active `MloCarveOutSpec` bounds at load time.
/// Returns `(surviving_boxes, removed_count)`.
pub fn apply_mlo_occlusion_carve_outs(
    boxes: &[OcclusionBox],
    carve_outs: &[MloCarveOutSpec],
) -> (Vec<OcclusionBox>, usize) {
    let mut kept = Vec::with_capacity(boxes.len());
    let mut removed = 0usize;
    for b in boxes {
        let hits = carve_outs.iter().any(|c| {
            c.carve_occlusion_boxes
                && c.bounds_min[0] <= c.bounds_max[0]
                && c.bounds_min[1] <= c.bounds_max[1]
                && c.bounds_min[2] <= c.bounds_max[2]
                && aabb_overlaps(b.min, b.max, c.bounds_min, c.bounds_max)
        });
        if hits {
            removed += 1;
        } else {
            kept.push(b.clone());
        }
    }
    (kept, removed)
}

/// Base Object Swapper (BOS)-style deterministic prop/model/LOD swap rule (`[[world_swaps]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldSwapSpec {
    pub id: String,
    pub source_model: String,
    pub target_models: Vec<String>,
    #[serde(default = "default_one_f32")]
    pub chance: f32,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub bounds_min: Option<[f32; 3]>,
    #[serde(default)]
    pub bounds_max: Option<[f32; 3]>,
    #[serde(default)]
    pub offset_local: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "default_unit_scale")]
    pub scale: [f32; 3],
}

/// Deterministic swap outcome selected for a matched world prop/entity placement.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedWorldSwap {
    pub owner_pack: String,
    pub rule_id: String,
    pub target_model: String,
    pub target_model_hash: u64,
    pub offset_local: [f32; 3],
    pub rotation_deg: [f32; 3],
    pub scale: [f32; 3],
}

#[derive(Debug, Clone)]
struct IndexedSwapRule {
    owner_pack: String,
    order_index: usize,
    spec: WorldSwapSpec,
    target_hashes: Vec<u64>,
}

/// Position-seeded deterministic evaluator matching `[[world_swaps]]` by model name or hash.
#[derive(Debug, Clone, Default)]
pub struct WorldSwapEngine {
    by_hash: BTreeMap<u64, Vec<IndexedSwapRule>>,
}

fn quantize_pos_seed(pos: [f32; 3], rule_id: &str) -> u64 {
    let mut h = hash_canonical_str(rule_id);
    for coord in pos {
        let q = if coord.is_finite() {
            (coord * 100.0).round() as i64
        } else {
            0
        };
        h ^= q as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn point_in_optional_bounds(pos: [f32; 3], min: Option<[f32; 3]>, max: Option<[f32; 3]>) -> bool {
    match (min, max) {
        (Some(lo), Some(hi)) => {
            pos[0] >= lo[0]
                && pos[0] <= hi[0]
                && pos[1] >= lo[1]
                && pos[1] <= hi[1]
                && pos[2] >= lo[2]
                && pos[2] <= hi[2]
        }
        _ => true,
    }
}

impl WorldSwapEngine {
    /// Build an indexed swap table from ordered `(pack_id, rules)` pairs (later packs win priority).
    pub fn from_pack_rules<'a>(
        pack_rules: impl IntoIterator<Item = (&'a str, &'a [WorldSwapSpec])>,
    ) -> Self {
        let mut by_hash: BTreeMap<u64, Vec<IndexedSwapRule>> = BTreeMap::new();
        let mut order = 0usize;
        for (pack_id, rules) in pack_rules {
            for spec in rules {
                if spec.source_model.trim().is_empty() || spec.target_models.is_empty() {
                    continue;
                }
                let src_hash = hash_canonical_str(spec.source_model.trim());
                let target_hashes = spec
                    .target_models
                    .iter()
                    .map(|t| hash_canonical_str(t.trim()))
                    .collect();
                by_hash.entry(src_hash).or_default().push(IndexedSwapRule {
                    owner_pack: pack_id.to_string(),
                    order_index: order,
                    spec: spec.clone(),
                    target_hashes,
                });
                order += 1;
            }
        }
        Self { by_hash }
    }

    /// Resolve any matching swap rule by canonical source model name.
    pub fn resolve_by_name(
        &self,
        source_model: &str,
        world_pos: [f32; 3],
        region: Option<&str>,
    ) -> Option<ResolvedWorldSwap> {
        let src_hash = hash_canonical_str(source_model.trim());
        self.resolve_by_hash(src_hash, world_pos, region)
    }

    /// Resolve any matching swap rule by canonical source model hash (`hash_canonical_str`).
    pub fn resolve_by_hash(
        &self,
        source_model_hash: u64,
        world_pos: [f32; 3],
        region: Option<&str>,
    ) -> Option<ResolvedWorldSwap> {
        let rules = self.by_hash.get(&source_model_hash)?;
        // Evaluate latest-registered pack rules first (deterministic topological pack override order).
        for rule in rules.iter().rev() {
            let _ = rule.order_index;
            if let Some(req_region) = &rule.spec.region {
                let matches_region = region.is_some_and(|r| r.eq_ignore_ascii_case(req_region));
                if !matches_region {
                    continue;
                }
            }
            if !point_in_optional_bounds(world_pos, rule.spec.bounds_min, rule.spec.bounds_max) {
                continue;
            }
            let chance = rule.spec.chance.clamp(0.0, 1.0);
            if chance <= 0.0 {
                continue;
            }
            let seed = quantize_pos_seed(world_pos, &rule.spec.id);
            let roll = ((seed & 0xFFFF) as f32) / 65535.0;
            if chance < 1.0 && roll > chance {
                continue;
            }
            let idx = ((seed >> 16) as usize) % rule.spec.target_models.len();
            return Some(ResolvedWorldSwap {
                owner_pack: rule.owner_pack.clone(),
                rule_id: rule.spec.id.clone(),
                target_model: rule.spec.target_models[idx].clone(),
                target_model_hash: rule.target_hashes[idx],
                offset_local: rule.spec.offset_local,
                rotation_deg: rule.spec.rotation_deg,
                scale: rule.spec.scale,
            });
        }
        None
    }
}
