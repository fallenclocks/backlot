use backlot_bridge::{EntityHandle, InternedId};

pub const MAX_PENDING_CONSEQUENCES: usize = 128;

/// A prioritized, weighted outcome proposal submitted by a plugin during `OnConsequenceResolve`
/// (Acheron / Simple Slavery++ extensible handoff pattern).
#[derive(Debug, Clone, PartialEq)]
pub struct ConsequenceProposal {
    pub plugin_id_hash: u64,
    pub target_actor: EntityHandle,
    pub category_hash: InternedId,
    pub consequence_hash: InternedId,
    pub priority: i32,
    pub weight: f32,
    pub handoff_scene_hash: InternedId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedConsequence {
    pub winner: ConsequenceProposal,
    pub candidate_count: usize,
}

/// Collects competing third-party consequence bids and resolves them deterministically by
/// highest `priority` tier, then weighted draw within that tier.
#[derive(Debug, Default)]
pub struct ConsequenceRegistry {
    pending: Vec<ConsequenceProposal>,
}

impl ConsequenceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    pub fn submit(&mut self, proposal: ConsequenceProposal) -> bool {
        if !proposal.target_actor.is_valid()
            || proposal.consequence_hash == 0
            || !proposal.weight.is_finite()
            || proposal.weight <= 0.0
            || self.pending.len() >= MAX_PENDING_CONSEQUENCES
        {
            return false;
        }
        self.pending.push(proposal);
        true
    }

    /// Drain all proposals matching `(target_actor, category_hash)` and select a winner.
    pub fn resolve_for(
        &mut self,
        target_actor: EntityHandle,
        category_hash: InternedId,
        seed: u64,
    ) -> Option<ResolvedConsequence> {
        let mut matching = Vec::new();
        let mut i = 0;
        while i < self.pending.len() {
            if self.pending[i].target_actor == target_actor
                && (category_hash == 0 || self.pending[i].category_hash == category_hash)
            {
                matching.push(self.pending.swap_remove(i));
            } else {
                i += 1;
            }
        }
        if matching.is_empty() {
            return None;
        }
        let candidate_count = matching.len();
        let max_prio = matching.iter().map(|p| p.priority).max().unwrap_or(0);
        let mut top_tier: Vec<ConsequenceProposal> = matching
            .into_iter()
            .filter(|p| p.priority == max_prio)
            .collect();
        top_tier.sort_by(|a, b| {
            a.plugin_id_hash
                .cmp(&b.plugin_id_hash)
                .then_with(|| a.consequence_hash.cmp(&b.consequence_hash))
        });

        let total_weight: f64 = top_tier.iter().map(|p| p.weight as f64).sum();
        if total_weight <= 0.0 || !total_weight.is_finite() {
            return Some(ResolvedConsequence {
                winner: top_tier.remove(0),
                candidate_count,
            });
        }

        let r = deterministic_unit_f64(seed) * total_weight;
        let mut acc = 0.0f64;
        let mut winner_idx = top_tier.len() - 1;
        for (idx, p) in top_tier.iter().enumerate() {
            acc += p.weight as f64;
            if r <= acc {
                winner_idx = idx;
                break;
            }
        }
        Some(ResolvedConsequence {
            winner: top_tier.remove(winner_idx),
            candidate_count,
        })
    }
}

fn deterministic_unit_f64(mut x: u64) -> f64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    ((x >> 11) as f64) / ((1u64 << 53) as f64)
}
