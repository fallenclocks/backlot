use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::delta::{MetaPatchDomain, MetaPatchOp, MetaPatchSpec};

/// RAGE memory/entity/archive pool identifier managed by [`AutoPoolAdjuster`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoolKind {
    CEntity,
    CPed,
    CVehicle,
    CObject,
    CDummyObject,
    CInteriorInst,
    CPortalInst,
    FwArchetype,
    FiPackfile,
    CStreamingArchives,
    DrawableStore,
    TxdStore,
    BoundsStore,
}

impl PoolKind {
    /// All RAGE pool kinds adjusted at boot.
    pub const ALL: [PoolKind; 13] = [
        PoolKind::CEntity,
        PoolKind::CPed,
        PoolKind::CVehicle,
        PoolKind::CObject,
        PoolKind::CDummyObject,
        PoolKind::CInteriorInst,
        PoolKind::CPortalInst,
        PoolKind::FwArchetype,
        PoolKind::FiPackfile,
        PoolKind::CStreamingArchives,
        PoolKind::DrawableStore,
        PoolKind::TxdStore,
        PoolKind::BoundsStore,
    ];

    /// Canonical RAGE pool name matching `gameconfig.xml` `<PoolName>`.
    pub const fn rage_pool_name(self) -> &'static str {
        match self {
            Self::CEntity => "CEntity",
            Self::CPed => "CPed",
            Self::CVehicle => "CVehicle",
            Self::CObject => "CObject",
            Self::CDummyObject => "CDummyObject",
            Self::CInteriorInst => "CInteriorInst",
            Self::CPortalInst => "CPortalInst",
            Self::FwArchetype => "fwArchetype",
            Self::FiPackfile => "fiPackfile",
            Self::CStreamingArchives => "CStreamingArchives",
            Self::DrawableStore => "DrawableStore",
            Self::TxdStore => "TxdStore",
            Self::BoundsStore => "BoundsStore",
        }
    }

    /// Conservative retail baseline pool capacity.
    pub const fn baseline_capacity(self) -> u32 {
        match self {
            Self::CEntity => 4096,
            Self::CPed => 256,
            Self::CVehicle => 300,
            Self::CObject => 2300,
            Self::CDummyObject => 8192,
            Self::CInteriorInst => 512,
            Self::CPortalInst => 1024,
            Self::FwArchetype => 24000,
            Self::FiPackfile => 1024,
            Self::CStreamingArchives => 1024,
            Self::DrawableStore => 16384,
            Self::TxdStore => 16384,
            Self::BoundsStore => 8192,
        }
    }

    /// Upper safety clamp preventing excessive boot allocation spikes.
    pub const fn max_safe_capacity(self) -> u32 {
        self.baseline_capacity().saturating_mul(8)
    }
}

/// Optional per-pack pool capacity hint (`[[pool_hints]]` in `manifest.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolHintSpec {
    pub pool: PoolKind,
    #[serde(default)]
    pub min_capacity: u32,
    #[serde(default)]
    pub add_entries: u32,
}

/// Boot-time pool scaling decision emitted by [`AutoPoolAdjuster`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolAdjustmentPlan {
    pub capacities: BTreeMap<PoolKind, u32>,
    pub clamped_pools: Vec<PoolKind>,
}

impl PoolAdjustmentPlan {
    /// Convert computed capacities into load-time [`MetaPatchSpec`] rules for `gameconfig.xml`.
    pub fn to_gameconfig_patches(&self) -> Vec<MetaPatchSpec> {
        self.capacities
            .iter()
            .filter(|(kind, &cap)| cap > kind.baseline_capacity())
            .map(|(kind, &cap)| {
                let mut fields = serde_json::Map::new();
                fields.insert(
                    "PoolName".to_string(),
                    serde_json::Value::String(kind.rage_pool_name().to_string()),
                );
                fields.insert("PoolSize".to_string(), serde_json::Value::Number(cap.into()));
                MetaPatchSpec {
                    id: format!("autopool:{}", kind.rage_pool_name()),
                    domain: MetaPatchDomain::GameConfig,
                    target_virtual_path: Some("common:/data/gameconfig.xml".to_string()),
                    record_key: kind.rage_pool_name().to_string(),
                    ops: vec![MetaPatchOp::InsertRecord { fields }],
                }
            })
            .collect()
    }
}

/// Computes safe RAGE pool expansions from loaded packs, mounted files, and MLO interiors.
#[derive(Debug, Default, Clone, Copy)]
pub struct AutoPoolAdjuster;

impl AutoPoolAdjuster {
    /// Compute a clamped [`PoolAdjustmentPlan`] applied once at boot via virtual `gameconfig.xml`
    /// or early pool-table hooks.
    pub fn compute_plan(
        pack_count: usize,
        mounted_file_count: usize,
        mlo_count: usize,
        hints: &[PoolHintSpec],
    ) -> PoolAdjustmentPlan {
        let mut plan = PoolAdjustmentPlan::default();
        let pack_u32 = pack_count.min(1024) as u32;
        let mount_u32 = mounted_file_count.min(32_768) as u32;
        let mlo_u32 = mlo_count.min(1024) as u32;

        for kind in PoolKind::ALL {
            let base = kind.baseline_capacity();
            let auto_headroom = match kind {
                PoolKind::CEntity => pack_u32 * 64 + mlo_u32 * 128,
                PoolKind::CPed => pack_u32 * 8,
                PoolKind::CVehicle => pack_u32 * 8,
                PoolKind::CObject => pack_u32 * 64 + mlo_u32 * 96,
                PoolKind::CDummyObject => mlo_u32 * 128,
                PoolKind::CInteriorInst => mlo_u32 * 16 + pack_u32 * 4,
                PoolKind::CPortalInst => mlo_u32 * 32 + pack_u32 * 8,
                PoolKind::FwArchetype => mount_u32 * 4 + pack_u32 * 128,
                PoolKind::FiPackfile | PoolKind::CStreamingArchives => pack_u32 * 4 + mount_u32 / 4,
                PoolKind::DrawableStore | PoolKind::TxdStore | PoolKind::BoundsStore => {
                    mount_u32 * 2 + pack_u32 * 64
                }
            };
            plan.capacities.insert(kind, base.saturating_add(auto_headroom));
        }

        for hint in hints {
            let entry = plan
                .capacities
                .entry(hint.pool)
                .or_insert_with(|| hint.pool.baseline_capacity());
            *entry = (*entry).saturating_add(hint.add_entries).max(hint.min_capacity);
        }

        for kind in PoolKind::ALL {
            let max_cap = kind.max_safe_capacity();
            if let Some(cap) = plan.capacities.get_mut(&kind) {
                if *cap > max_cap {
                    *cap = max_cap;
                    plan.clamped_pools.push(kind);
                }
            }
        }
        plan
    }
}
